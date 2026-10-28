use animist::history::{ContentBlock, Message, MessageKind, Role};
use animist::provider::{
    anthropic::{Anthropic, AnthropicConfig},
    llama_cpp::{LlamaCpp, LlamaCppConfig},
    ollama::{Ollama, OllamaConfig},
    omlx::{Omlx, OmlxConfig},
    openai::{OpenAi, OpenAiConfig, Protocol},
    synthetic::{Synthetic, SyntheticConfig},
    zai_coding_plan::{ZaiCodingPlan, ZaiCodingPlanConfig},
    Model, Provider, ProviderEvent, RequestOptions, StreamResponse,
};

use super::{GenerationParams, PromptMessage};
use crate::domain::provider::ProviderType;

/// Accept saved native Ollama roots and already-versioned compatibility URLs.
pub(crate) fn ollama_url(base_url: Option<&str>) -> String {
    let root = base_url
        .unwrap_or("http://localhost:11434")
        .trim_end_matches('/');
    if root.ends_with("/v1") {
        root.to_string()
    } else {
        format!("{root}/v1")
    }
}

pub(crate) fn build_provider(
    kind: &ProviderType,
    base_url: Option<&str>,
    api_key: &str,
) -> Result<Provider, String> {
    let error = |e: animist::provider::ProviderError| e.to_string();
    let provider = match kind {
        ProviderType::OpenAI | ProviderType::CustomOpenAICompatible => {
            let mut config = OpenAiConfig {
                api_key: Some(api_key.to_string()),
                // Preserve Chat Completions support for presets and proxies.
                protocol: Protocol::ChatCompletions,
                ..Default::default()
            };
            if let Some(url) = base_url { config.base_url = url.to_string(); }
            if matches!(kind, ProviderType::CustomOpenAICompatible) && base_url.is_none() {
                return Err("Base URL required for a custom OpenAI-compatible provider".into());
            }
            Provider::new(OpenAi::new(config).map_err(error)?)
        }
        ProviderType::Anthropic => {
            let mut config = AnthropicConfig { api_key: Some(api_key.into()), ..Default::default() };
            if let Some(url) = base_url { config.base_url = url.into(); }
            Provider::new(Anthropic::new(config).map_err(error)?)
        }
        ProviderType::Ollama => Provider::new(Ollama::new(OllamaConfig {
            base_url: ollama_url(base_url), ..Default::default()
        })),
        ProviderType::Synthetic => {
            let mut config = SyntheticConfig { api_key: Some(api_key.into()), ..Default::default() };
            if let Some(url) = base_url { config.base_url = url.into(); }
            Provider::new(Synthetic::new(config).map_err(error)?)
        }
        ProviderType::LlamaCpp => {
            let mut config = LlamaCppConfig {
                api_key: (!api_key.is_empty()).then(|| api_key.into()), ..Default::default()
            };
            if let Some(url) = base_url { config.base_url = url.into(); }
            Provider::new(LlamaCpp::new(config).map_err(error)?)
        }
        ProviderType::Omlx => {
            let mut config = OmlxConfig {
                api_key: (!api_key.is_empty()).then(|| api_key.into()), ..Default::default()
            };
            if let Some(url) = base_url { config.base_url = url.into(); }
            Provider::new(Omlx::new(config).map_err(error)?)
        }
        ProviderType::ZaiCodingPlan => {
            let mut config = ZaiCodingPlanConfig { api_key: Some(api_key.into()), ..Default::default() };
            if let Some(url) = base_url { config.base_url = url.into(); }
            Provider::new(ZaiCodingPlan::new(config).map_err(error)?)
        }
        _ => return Err(
            "This legacy provider is no longer supported for inference. Configure an Animist provider or a custom OpenAI-compatible endpoint in Settings. Your saved provider and API key have not been removed.".into()
        ),
    };
    Ok(provider)
}

pub(crate) fn request_options(params: &GenerationParams) -> Result<RequestOptions, String> {
    Ok(RequestOptions {
        max_output_tokens: params
            .max_tokens
            .map(u32::try_from)
            .transpose()
            .map_err(|_| "Maximum output tokens exceeds the supported range".to_string())?,
        temperature: params.temperature,
        top_p: params.top_p,
        frequency_penalty: params.frequency_penalty,
        presence_penalty: params.presence_penalty,
        stop_sequences: params.stop_sequences.clone(),
        ..Default::default()
    })
}

/// Preserve every message's role and position; the separate system preamble is
/// passed through unchanged. Protocol-specific fallback is explicit below.
pub(crate) fn prepare_messages(history: Vec<PromptMessage>) -> Vec<Message> {
    history
        .into_iter()
        .map(|message| {
            let (role, content) = match message {
                PromptMessage::System { content } => (Role::System, content),
                PromptMessage::User { content } => (Role::User, content),
                PromptMessage::Assistant { content } => (Role::Assistant, content),
            };
            Message::builder()
                .role(role)
                .kind(MessageKind::Turn)
                .content(vec![ContentBlock::Text { text: content }])
                .build()
        })
        .collect()
}

pub(crate) fn response_text(response: &StreamResponse) -> String {
    response
        .message
        .content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

/// Drain the bounded event channel concurrently with the HTTP exchange. Joining
/// both futures drains queued deltas before returning the assembled response.
/// Dropping this future (cancellation or a closed frontend) drops the exchange.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn stream_completion(
    kind: &ProviderType,
    base_url: Option<&str>,
    model_name: &str,
    system: &str,
    history: Vec<PromptMessage>,
    api_key: &str,
    params: &GenerationParams,
    mut on_text: impl FnMut(String) -> Result<(), String> + Send,
) -> Result<StreamResponse, String> {
    let provider = build_provider(kind, base_url, api_key)?;
    let mut model = Model::builder()
        .id(model_name)
        .provider(provider.clone())
        .info(animist::provider::ModelInfo::default())
        .build();
    provider
        .adjust_model(&mut model)
        .await
        .map_err(|e| e.to_string())?;
    let messages = prepare_messages(history);
    let mut options = request_options(params)?;
    // Retain Revelry's omission policy for Anthropic's unsupported penalties.
    if matches!(kind, ProviderType::Anthropic) {
        options.frequency_penalty = None;
        options.presence_penalty = None;
        // Anthropic cannot place system instructions in dialogue. Preserve the
        // previous privileged-preamble behavior only for this provider.
        options.system_message_policy = animist::provider::SystemMessagePolicy::MoveToPreamble;
    }
    let (tx, rx) = animist::flume::bounded(64);
    let request = async {
        let result = provider
            .stream_message(&model, &messages, system, &[], &tx, options)
            .await
            .map_err(|e| e.to_string());
        drop(tx);
        // Even a failed request may have queued useful partial text. Drain it
        // before returning the error; callback failures still abort immediately.
        Ok::<_, String>(result)
    };
    let output = async {
        while let Ok(event) = rx.recv_async().await {
            if let ProviderEvent::TextDelta { text } = event {
                on_text(text)?;
            }
        }
        Ok::<_, String>(())
    };
    let (response, ()) = tokio::try_join!(request, output)?;
    let response = response?;
    // Revelry is a text-only, single-attempt client. Do not silently present
    // paused/refused turns or unhandled tool requests as normal completions.
    match &response.stop_reason {
        Some(animist::provider::StopReason::Refusal) => {
            return Err("The provider refused this request.".into())
        }
        Some(animist::provider::StopReason::PauseTurn) => {
            return Err("The provider paused the turn; continuation is not supported.".into())
        }
        Some(animist::provider::StopReason::ToolUse) => {
            return Err(
                "The provider requested a tool, but this chat does not support tools.".into(),
            )
        }
        Some(animist::provider::StopReason::ContextWindowExceeded) => {
            return Err("The provider's context window was exceeded.".into())
        }
        Some(animist::provider::StopReason::EndTurn | animist::provider::StopReason::MaxTokens)
        | None => {}
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ollama_accepts_saved_and_versioned_roots() {
        assert_eq!(ollama_url(None), "http://localhost:11434/v1");
        assert_eq!(
            ollama_url(Some("http://localhost:11434/")),
            "http://localhost:11434/v1"
        );
        assert_eq!(
            ollama_url(Some("http://localhost:11434/v1/")),
            "http://localhost:11434/v1"
        );
    }

    #[test]
    fn system_instructions_keep_their_roles_content_and_positions() {
        let history = prepare_messages(vec![
            PromptMessage::system("Leading"),
            PromptMessage::user("Hello"),
            PromptMessage::system("Lore"),
            PromptMessage::assistant("Hi"),
            PromptMessage::system("Steering"),
        ]);
        assert_eq!(
            history.iter().map(|m| m.role.clone()).collect::<Vec<_>>(),
            [
                Role::System,
                Role::User,
                Role::System,
                Role::Assistant,
                Role::System
            ]
        );
        for (message, expected) in history
            .iter()
            .zip(["Leading", "Hello", "Lore", "Hi", "Steering"])
        {
            assert_eq!(
                message.content,
                vec![ContentBlock::Text {
                    text: expected.into()
                }]
            );
        }
        assert!(prepare_messages(vec![]).is_empty());
    }

    #[test]
    fn request_controls_preserve_values_and_reject_overflow() {
        let mut params = GenerationParams {
            temperature: Some(0.7),
            top_p: Some(0.9),
            max_tokens: Some(2048),
            frequency_penalty: Some(0.5),
            presence_penalty: Some(0.2),
            stop_sequences: Some(vec!["END".into()]),
        };
        let options = request_options(&params).unwrap();
        assert_eq!(options.max_output_tokens, Some(2048));
        assert_eq!(options.stop_sequences, params.stop_sequences);
        assert_eq!(options.frequency_penalty, Some(0.5));
        params.max_tokens = Some(u64::MAX);
        assert!(request_options(&params).is_err());
    }

    #[test]
    fn legacy_providers_return_actionable_errors() {
        assert!(build_provider(&ProviderType::Gemini, None, "")
            .err()
            .unwrap()
            .contains("legacy"));
    }

    #[tokio::test]
    async fn streams_chat_completions_with_history_controls_and_usage() {
        let (url, server) =
            crate::ai::test_http::server(200, crate::ai::test_http::chat_body("Héllo", true)).await;
        let params = GenerationParams {
            temperature: Some(0.6),
            top_p: Some(0.9),
            max_tokens: Some(512),
            frequency_penalty: Some(0.3),
            presence_penalty: Some(0.2),
            stop_sequences: Some(vec!["END".into()]),
        };
        let mut tokens = String::new();
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            stream_completion(
                &ProviderType::CustomOpenAICompatible,
                Some(&url),
                "fixture",
                "Character",
                vec![
                    PromptMessage::user("Earlier"),
                    PromptMessage::assistant("Reply"),
                    PromptMessage::system("Steering"),
                    PromptMessage::user("Continue"),
                ],
                "fixture-key",
                &params,
                |text| {
                    tokens.push_str(&text);
                    Ok(())
                },
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(tokens, "Héllo");
        assert_eq!(response_text(&response), tokens);
        assert_eq!(response.usage.output, 7);
        let (headers, request) = server.await.unwrap();
        assert!(headers.starts_with("POST /v1/chat/completions "));
        assert!(headers
            .to_lowercase()
            .contains("authorization: bearer fixture-key"));
        assert_eq!(request["messages"][0]["role"], "system");
        assert_eq!(request["messages"][0]["content"], "Character");
        assert_eq!(request["messages"][2]["role"], "assistant");
        assert_eq!(request["messages"][3]["role"], "system");
        assert_eq!(
            request["messages"][3]["content"],
            serde_json::json!([{"type":"text","text":"Steering"}])
        );
        assert_eq!(request["messages"][4]["content"][0]["text"], "Continue");
        assert_eq!(request["temperature"], 0.6);
        assert_eq!(request["top_p"], 0.9);
        assert_eq!(request["frequency_penalty"], 0.3);
        assert_eq!(request["presence_penalty"], 0.2);
        assert_eq!(request["stop"], serde_json::json!(["END"]));
        assert_eq!(request["max_completion_tokens"], 512);
    }

    #[tokio::test]
    async fn at_depth_lore_and_trailing_steering_reach_chat_providers_in_place() {
        use crate::domain::lorebook::{LorebookEntry, LorebookPosition};
        use crate::service::lorebook::{inject_lorebook_entries, ActivatedEntry};

        for kind in [
            ProviderType::OpenAI,
            ProviderType::CustomOpenAICompatible,
            ProviderType::Ollama,
            ProviderType::Synthetic,
            ProviderType::LlamaCpp,
            ProviderType::Omlx,
            ProviderType::ZaiCodingPlan,
        ] {
            let mut history = vec![
                PromptMessage::user("Earlier"),
                PromptMessage::assistant("Reply"),
                PromptMessage::user("Continue"),
            ];
            let mut entry = LorebookEntry::new("fixture-lorebook".into());
            entry.position = LorebookPosition::AtDepth;
            entry.depth = 2;
            let activated = ActivatedEntry {
                entry,
                injected_content: "Lore at depth two".into(),
                effective_depth: 2,
                activation_reason: None,
                similarity: None,
            };
            let (before, after) =
                inject_lorebook_entries("Character", "", &[activated], &mut history);
            assert_eq!(before, "Character");
            assert!(after.is_empty());
            history.push(PromptMessage::system("Trailing steering"));

            let (url, server) =
                crate::ai::test_http::server(200, crate::ai::test_http::chat_body("Hi", true))
                    .await;
            let response = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                stream_completion(
                    &kind,
                    Some(&url),
                    "fixture",
                    &before,
                    history,
                    "fixture-key",
                    &GenerationParams::default(),
                    |_| Ok(()),
                ),
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(response_text(&response), "Hi");
            let (_, request) = server.await.unwrap();
            let messages = request["messages"].as_array().unwrap();
            let roles: Vec<_> = messages
                .iter()
                .map(|m| m["role"].as_str().unwrap())
                .collect();
            assert_eq!(
                roles,
                ["system", "user", "system", "assistant", "user", "system"],
                "{kind:?}"
            );
            assert_eq!(messages[0]["content"], "Character");
            assert_eq!(
                messages[2]["content"],
                serde_json::json!([{"type":"text","text":"Lore at depth two"}])
            );
            assert_eq!(
                messages[5]["content"],
                serde_json::json!([{"type":"text","text":"Trailing steering"}])
            );
        }
    }

    #[tokio::test]
    async fn anthropic_explicitly_keeps_the_privileged_preamble_fallback() {
        use serde_json::json;
        let events = [
            json!({"type":"message_start","message":{"id":"fixture","type":"message",
                "role":"assistant","content":[],"usage":{"input_tokens":10,"output_tokens":0}}}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hi"}}),
            json!({"type":"content_block_stop","index":0}),
            json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":1}}),
            json!({"type":"message_stop"}),
        ];
        let body = events
            .iter()
            .map(|event| {
                format!(
                    "event: {}\ndata: {event}\n\n",
                    event["type"].as_str().unwrap()
                )
            })
            .collect::<String>();
        let (url, server) = crate::ai::test_http::server(200, body).await;
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            stream_completion(
                &ProviderType::Anthropic,
                Some(&url),
                "fixture",
                "Character",
                vec![
                    PromptMessage::user("Earlier"),
                    PromptMessage::system("Lore"),
                    PromptMessage::assistant("Reply"),
                    PromptMessage::user("Continue"),
                    PromptMessage::system("Steering"),
                ],
                "fixture-key",
                &GenerationParams::default(),
                |_| Ok(()),
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(response_text(&response), "Hi");
        let (headers, request) = server.await.unwrap();
        assert!(headers.starts_with("POST /v1/messages "));
        assert_eq!(request["system"], "Character\n\nLore\n\nSteering");
        let roles: Vec<_> = request["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["role"].as_str().unwrap())
            .collect();
        assert_eq!(roles, ["user", "assistant", "user"]);
    }

    #[tokio::test]
    async fn truncated_stream_is_an_error_not_a_successful_completion() {
        let (url, server) =
            crate::ai::test_http::server(200, crate::ai::test_http::chat_body("Partial", false))
                .await;
        let mut tokens = String::new();
        let result = stream_completion(
            &ProviderType::OpenAI,
            Some(&url),
            "fixture",
            "",
            vec![PromptMessage::user("Hello")],
            "fixture-key",
            &GenerationParams::default(),
            |text| {
                tokens.push_str(&text);
                Ok(())
            },
        )
        .await;
        assert!(result.is_err());
        // Deltas are delivered before an interrupted request returns its error.
        assert_eq!(tokens, "Partial");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn auth_errors_are_propagated() {
        let (url, server) = crate::ai::test_http::server(401, "{}".into()).await;
        let error = stream_completion(
            &ProviderType::OpenAI,
            Some(&url),
            "fixture",
            "",
            vec![],
            "fixture-key",
            &GenerationParams::default(),
            |_| Ok(()),
        )
        .await
        .unwrap_err();
        assert_eq!(
            crate::ai::util::classify_error(&error),
            "authentication_failed"
        );
        server.await.unwrap();
    }

    #[tokio::test]
    async fn bounded_channel_drains_more_events_than_its_capacity() {
        let mut body = String::new();
        for _ in 0..150 {
            body.push_str(&crate::ai::test_http::chat_body("x", false));
        }
        body.push_str(&crate::ai::test_http::chat_body("", true));
        let (url, server) = crate::ai::test_http::server(200, body).await;
        let mut tokens = String::new();
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            stream_completion(
                &ProviderType::OpenAI,
                Some(&url),
                "fixture",
                "",
                vec![PromptMessage::user("Hello")],
                "fixture-key",
                &GenerationParams::default(),
                |text| {
                    tokens.push_str(&text);
                    Ok(())
                },
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(tokens, "x".repeat(150));
        assert_eq!(response_text(&response), tokens);
        server.await.unwrap();
    }
}
