use crate::domain::lorebook::LorebookActivationDetail;
use crate::domain::provider::ProviderConfig;
use crate::domain::regex_script::RegexScript;
use tauri::ipc::Channel;
use tokio_util::sync::CancellationToken;

use super::providers::{response_text, stream_completion};
use super::util::classify_error;
use super::{
    AiService, BudgetInfo, GenerationParams, MessagePersistence, PromptMessage, StreamChunk,
};

/// Post-stream maintenance runs once on success, failure, or cancellation.
pub type PostStreamHook = Box<dyn FnOnce() + Send + Sync>;

impl AiService {
    #[allow(clippy::too_many_arguments)]
    pub fn stream_chat(
        provider: &ProviderConfig,
        system_prompt: &str,
        chat_history: Vec<PromptMessage>,
        api_key: &str,
        params: GenerationParams,
        message_id: String,
        channel: Channel<StreamChunk>,
        cancel: CancellationToken,
        budget: BudgetInfo,
        regex_scripts: Vec<RegexScript>,
        lorebook_details: Vec<LorebookActivationDetail>,
        persistence: Option<MessagePersistence>,
        on_complete: Option<PostStreamHook>,
    ) {
        let provider = provider.clone();
        let system = system_prompt.to_string();
        let key = api_key.to_string();
        tokio::spawn(async move {
            let mut accumulated = String::new();
            let result = tokio::select! {
                biased;
                _ = cancel.cancelled() => None,
                response = stream_completion(
                    &provider.provider_type, provider.base_url.as_deref(),
                    &provider.model_name, &system, chat_history, &key, &params,
                    |text| {
                        accumulated.push_str(&text);
                        // Persist each delta so closing the app retains partial output.
                        if let Some(p) = &persistence { p.flush(&accumulated); }
                        channel.send(StreamChunk::Token { content: text }).map_err(|e| e.to_string())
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
                    });
                }
            }
            if let Some(hook) = on_complete {
                hook();
            }
        });
    }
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
}
