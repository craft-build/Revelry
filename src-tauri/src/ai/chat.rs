use crate::domain::lorebook::LorebookActivationDetail;
use crate::domain::provider::ProviderConfig;
use crate::domain::regex_script::RegexScript;
use crate::domain::thinking::ThinkingLevel;
use tauri::ipc::Channel;
use tokio_util::sync::CancellationToken;

use super::message::PromptImage;
use super::providers::{response_text, stream_completion};
use super::util::classify_error;
use super::{
    AiService, BudgetInfo, GenerationParams, MessagePersistence, PromptMessage, StreamChunk,
    ThinkingInfo, ThinkingRequest,
};

/// Post-stream maintenance runs once on success, failure, or cancellation.
pub type PostStreamHook = Box<dyn FnOnce() + Send + Sync>;

impl AiService {
    /// `thinking` carries the resolved reasoning level and the model's reported
    /// capability. Reasoning text is streamed as `Thinking` chunks for an
    /// activity indicator and counted on completion, but never persisted.
    #[allow(clippy::too_many_arguments)]
    pub fn stream_chat(
        provider: &ProviderConfig,
        system_prompt: &str,
        chat_history: Vec<PromptMessage>,
        api_key: &str,
        mut params: GenerationParams,
        message_id: String,
        channel: Channel<StreamChunk>,
        cancel: CancellationToken,
        budget: BudgetInfo,
        regex_scripts: Vec<RegexScript>,
        lorebook_details: Vec<LorebookActivationDetail>,
        persistence: Option<MessagePersistence>,
        on_complete: Option<PostStreamHook>,
        thinking: ThinkingRequest,
    ) {
        let provider = provider.clone();
        let system = system_prompt.to_string();
        let key = api_key.to_string();
        params.thinking = thinking.level;
        let level = thinking.level;
        let capability = thinking.capability;
        let thinking_note = thinking.note;
        tokio::spawn(async move {
            let mut accumulated = String::new();
            let mut reasoning = String::new();
            // Attached images reach the wire as bytes. Reading them here keeps
            // file I/O off the prompt-assembly path and inside the task that
            // already owns the history, so cancellation drops pending reads too.
            let chat_history = match load_images(chat_history).await {
                Ok(history) => history,
                Err(error) => {
                    let _ = channel.send(StreamChunk::Error {
                        error_type: classify_error(&error),
                        error,
                    });
                    if let Some(hook) = on_complete {
                        hook();
                    }
                    return;
                }
            };
            let result = tokio::select! {
                biased;
                _ = cancel.cancelled() => None,
                response = stream_completion(
                    &provider.provider_type, provider.base_url.as_deref(),
                    &provider.model_name, capability.as_ref(), &system, chat_history, &key, &params,
                    |text| {
                        accumulated.push_str(&text);
                        // Persist each delta so closing the app retains partial output.
                        if let Some(p) = &persistence { p.flush(&accumulated); }
                        channel.send(StreamChunk::Token { content: text }).map_err(|e| e.to_string())
                    },
                    |text| {
                        reasoning.push_str(&text);
                        let _ = channel.send(StreamChunk::Thinking { content: text });
                    },
                ) => Some(response),
            };

            // Preserve partial text on cancellation and errors as well as success.
            if let Some(p) = &persistence {
                p.flush(&accumulated);
            }
            match result {
                None => {
                    let _ = channel.send(StreamChunk::Complete {
                        message_id,
                        content: accumulated,
                        stop_reason: "cancelled".into(),
                        tokens_used: budget.tokens_used,
                        tokens_limit: budget.tokens_limit,
                        truncated_count: budget.truncated_count,
                        lorebook_details: Vec::new(),
                        cancelled: true,
                        memory: budget.memory,
                        thinking: reasoning_info(level, &reasoning, &thinking_note),
                    });
                }
                Some(Err(error)) => {
                    let _ = channel.send(StreamChunk::Error {
                        error_type: classify_error(&error),
                        error,
                    });
                }
                Some(Ok(response)) => {
                    let raw = response_text(&response);
                    let raw = if raw.is_empty() { accumulated } else { raw };
                    let content = crate::service::regex::apply_regex_scripts(&raw, &regex_scripts);
                    let response_tokens = if response.usage.output > 0 {
                        response.usage.output as usize
                    } else {
                        crate::service::token_count::TokenCountService::new().count_tokens(&content)
                    };
                    let stop_reason = match response.stop_reason {
                        Some(animist::provider::StopReason::MaxTokens) => "length",
                        Some(animist::provider::StopReason::ContextWindowExceeded) => "error",
                        _ => "end",
                    }
                    .to_string();
                    if let Some(p) = &persistence {
                        p.flush(&content);
                    }
                    let _ = channel.send(StreamChunk::Complete {
                        message_id,
                        content,
                        stop_reason,
                        tokens_used: budget.tokens_used.saturating_add(response_tokens),
                        tokens_limit: budget.tokens_limit,
                        truncated_count: budget.truncated_count,
                        lorebook_details,
                        cancelled: false,
                        memory: budget.memory,
                        thinking: reasoning_info(level, &reasoning, &thinking_note),
                    });
                }
            }
            if let Some(hook) = on_complete {
                hook();
            }
        });
    }
}

/// Resolves every [`PromptImage::File`] in the history to bytes. A missing or
/// unreadable file is reported the same way a provider error is, so the user
/// sees a bubble they can act on instead of a silently dropped image.
async fn load_images(history: Vec<PromptMessage>) -> Result<Vec<PromptMessage>, String> {
    let mut resolved = Vec::with_capacity(history.len());
    for message in history {
        resolved.push(match message {
            PromptMessage::User { content, images } => {
                let mut bytes = Vec::with_capacity(images.len());
                for image in images {
                    match image {
                        PromptImage::Bytes { .. } => bytes.push(image),
                        PromptImage::File { path, media_type } => {
                            let data = tokio::fs::read(&path).await.map_err(|e| {
                                format!(
                                    "Could not read an attached image ({}): {e}",
                                    path.display()
                                )
                            })?;
                            bytes.push(PromptImage::Bytes { media_type, data });
                        }
                    }
                }
                PromptMessage::user_with_images(content, bytes)
            }
            other => other,
        });
    }
    Ok(resolved)
}

/// Reasoning summary for the Complete chunk: always present so the frontend
/// learns which level was actually sent, with a token count when reasoning
/// text was streamed.
fn reasoning_info(
    level: ThinkingLevel,
    reasoning: &str,
    note: &Option<String>,
) -> Option<ThinkingInfo> {
    let tokens = if reasoning.is_empty() {
        0
    } else {
        crate::service::token_count::TokenCountService::new().count_tokens(reasoning)
    };
    Some(ThinkingInfo {
        level,
        reasoning_tokens: tokens,
        note: note.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai::test_http::{channel, chat_body, hanging_server, next_event, server};
    use crate::domain::provider::ProviderType;

    #[tokio::test]
    async fn completion_applies_regex_persists_final_text_and_reports_usage() {
        let (url, server) = server(200, chat_body("Hello", true)).await;
        let mut provider = ProviderConfig::new("Fixture".into(), ProviderType::OpenAI);
        provider.base_url = Some(url);
        let (channel, mut events) = channel();
        let (db, writes) = std::sync::mpsc::channel();
        let message = crate::domain::conversation::Message::new(
            "conversation".into(),
            crate::domain::conversation::MessageRole::Assistant,
            "".into(),
        );
        let mut regex = RegexScript::new("character".into(), "Replacement".into());
        regex.find_pattern = "Hello".into();
        regex.replace_pattern = "Goodbye".into();
        let (hook_tx, hook_rx) = tokio::sync::oneshot::channel();
        AiService::stream_chat(
            &provider,
            "",
            vec![PromptMessage::user("Hello")],
            "fixture-key",
            GenerationParams::default(),
            "message".into(),
            channel,
            CancellationToken::new(),
            BudgetInfo {
                tokens_used: 10,
                tokens_limit: 100,
                ..Default::default()
            },
            vec![regex],
            vec![],
            Some(MessagePersistence::new(db, message)),
            Some(Box::new(move || {
                let _ = hook_tx.send(());
            })),
            ThinkingRequest::default(),
        );
        let token = next_event(&mut events).await;
        assert_eq!(token["event"], "token");
        assert_eq!(token["data"]["content"], "Hello");
        let complete = next_event(&mut events).await;
        assert_eq!(complete["event"], "complete");
        assert_eq!(complete["data"]["content"], "Goodbye");
        assert_eq!(complete["data"]["tokensUsed"], 17);
        assert_eq!(complete["data"]["stopReason"], "end");
        hook_rx.await.unwrap();
        let contents: Vec<_> = writes
            .try_iter()
            .filter_map(|command| match command {
                crate::db::DbCommand::UpdateMessageContent { content, .. } => Some(content),
                _ => None,
            })
            .collect();
        assert_eq!(contents.last().unwrap(), "Goodbye");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn cancellation_keeps_partial_text_calls_hook_and_closes_exchange() {
        let (url, server) = hanging_server().await;
        let mut provider = ProviderConfig::new("Fixture".into(), ProviderType::OpenAI);
        provider.base_url = Some(url);
        let (channel, mut events) = channel();
        let cancel = CancellationToken::new();
        let (hook_tx, hook_rx) = tokio::sync::oneshot::channel();
        AiService::stream_chat(
            &provider,
            "",
            vec![PromptMessage::user("Hello")],
            "fixture-key",
            GenerationParams::default(),
            "message".into(),
            channel,
            cancel.clone(),
            BudgetInfo::default(),
            vec![],
            vec![],
            None,
            Some(Box::new(move || {
                let _ = hook_tx.send(());
            })),
            ThinkingRequest::default(),
        );
        assert_eq!(next_event(&mut events).await["data"]["content"], "Partial");
        cancel.cancel();
        let complete = next_event(&mut events).await;
        assert_eq!(complete["event"], "complete");
        assert_eq!(complete["data"]["content"], "Partial");
        assert_eq!(complete["data"]["cancelled"], true);
        hook_rx.await.unwrap();
        server.await.unwrap();
        assert!(events.try_recv().is_err());
    }

    #[tokio::test]
    async fn attached_images_reach_the_provider_as_data_urls() {
        let dir = std::env::temp_dir().join(format!("revelry-vision-{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir_all(&dir).await.unwrap();
        let path = dir.join("dot.png");
        tokio::fs::write(&path, [0x89, b'P', b'N', b'G', 1, 2, 3])
            .await
            .unwrap();

        let (url, server) = server(200, chat_body("A dot", true)).await;
        let mut provider = ProviderConfig::new("Fixture".into(), ProviderType::OpenAI);
        provider.base_url = Some(url);
        let (channel, mut events) = channel();
        AiService::stream_chat(
            &provider,
            "",
            vec![PromptMessage::user_with_images(
                "",
                vec![PromptImage::File {
                    path: path.clone(),
                    media_type: "image/png".into(),
                }],
            )],
            "fixture-key",
            GenerationParams::default(),
            "message".into(),
            channel,
            CancellationToken::new(),
            BudgetInfo::default(),
            vec![],
            vec![],
            None,
            None,
            ThinkingRequest::default(),
        );
        // The fixture streams a token before the completion event.
        let token = next_event(&mut events).await;
        assert_eq!(token["event"], "token", "{token}");
        let complete = next_event(&mut events).await;
        assert_eq!(complete["event"], "complete", "{complete}");
        let (_path, body) = server.await.unwrap();
        let image_url = body["messages"][0]["content"][0]["image_url"]["url"]
            .as_str()
            .expect("image block is sent as a data URL");
        assert!(
            image_url.starts_with("data:image/png;base64,"),
            "unexpected image url: {image_url}"
        );
        assert!(body["messages"][0]["content"]
            .as_array()
            .unwrap()
            .iter()
            .all(|part| part.get("text").is_none() || !part["text"].as_str().unwrap().is_empty()));
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }

    #[tokio::test]
    async fn an_unreadable_attachment_becomes_an_error_chunk() {
        let (channel, mut events) = channel();
        let provider = ProviderConfig::new("Fixture".into(), ProviderType::OpenAI);
        let (hook_tx, hook_rx) = tokio::sync::oneshot::channel();
        AiService::stream_chat(
            &provider,
            "",
            vec![PromptMessage::user_with_images(
                "look",
                vec![PromptImage::File {
                    path: std::path::PathBuf::from("/nonexistent/revelry/missing.png"),
                    media_type: "image/png".into(),
                }],
            )],
            "fixture-key",
            GenerationParams::default(),
            "message".into(),
            channel,
            CancellationToken::new(),
            BudgetInfo::default(),
            vec![],
            vec![],
            None,
            Some(Box::new(move || {
                let _ = hook_tx.send(());
            })),
            ThinkingRequest::default(),
        );
        let error = next_event(&mut events).await;
        assert_eq!(error["event"], "error", "{error}");
        assert!(
            error["data"]["error"]
                .as_str()
                .unwrap()
                .contains("Could not read an attached image"),
            "{}",
            error["data"]["error"]
        );
        hook_rx.await.unwrap();
        assert!(
            events.try_recv().is_err(),
            "nothing is sent after the error"
        );
    }

    #[tokio::test]
    async fn thinking_deltas_stream_as_thinking_chunks_and_are_counted() {
        let body = concat!(
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"Let me think\"}}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hello\"}}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        )
        .to_string();
        let (url, server) = server(200, body).await;
        let mut provider = ProviderConfig::new("Fixture".into(), ProviderType::OpenAI);
        provider.base_url = Some(url);
        let (channel, mut events) = channel();
        AiService::stream_chat(
            &provider,
            "",
            vec![PromptMessage::user("Hello")],
            "fixture-key",
            GenerationParams::default(),
            "message".into(),
            channel,
            CancellationToken::new(),
            BudgetInfo::default(),
            vec![],
            vec![],
            None,
            None,
            ThinkingRequest {
                capability: Some(crate::domain::thinking::ModelThinking::manual(
                    crate::domain::thinking::ThinkingLevel::High,
                )),
                level: crate::domain::thinking::ThinkingLevel::High,
                note: Some("clamped".into()),
            },
        );
        let thinking = next_event(&mut events).await;
        assert_eq!(thinking["event"], "thinking");
        assert_eq!(thinking["data"]["content"], "Let me think");
        assert_eq!(next_event(&mut events).await["data"]["content"], "Hello");
        let complete = next_event(&mut events).await;
        assert_eq!(complete["event"], "complete");
        assert_eq!(complete["data"]["content"], "Hello");
        assert_eq!(complete["data"]["thinking"]["level"], "high");
        assert!(
            complete["data"]["thinking"]["reasoningTokens"]
                .as_u64()
                .unwrap()
                > 0
        );
        assert_eq!(complete["data"]["thinking"]["note"], "clamped");
        // Reasoning text never reaches the persisted message content.
        assert!(!complete["data"]["content"]
            .as_str()
            .unwrap()
            .contains("think"));
        let (_, request) = server.await.unwrap();
        assert_eq!(request["reasoning_effort"], "high");
    }
}
