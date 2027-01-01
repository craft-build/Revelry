use super::message::PromptImage;
use super::{GenerationParams, PromptMessage};
use crate::domain::provider::ProviderType;
use crate::domain::thinking::{ModelThinking, ThinkingLevel};
use animist::catalog::Catalog;
use animist::history::{ContentBlock, ImageSource, Message, MessageKind, Role};
use animist::provider::{
    anthropic::{Anthropic, AnthropicConfig},
    llama_cpp::{LlamaCpp, LlamaCppConfig},
    ollama::{Ollama, OllamaConfig},
    omlx::{Omlx, OmlxConfig},
    openai::{OpenAi, OpenAiConfig, Protocol},
    synthetic::{Synthetic, SyntheticConfig},
    zai_coding_plan::{ZaiCodingPlan, ZaiCodingPlanConfig},
    Model, ModelInfo, Provider, ProviderEvent, RequestOptions, StreamResponse, Thinking,
    ThinkingConfig,
};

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

/// Builds an Animist provider. `catalog` is the models.dev slice handed to the
/// provider's model listing; it is the only source of reasoning capability for
/// OpenAI, Z.AI, and known compatible hosts (Anthropic and oMLX report their
/// own). Request-time behaviour does not read it.
pub(crate) fn build_provider(
    kind: &ProviderType,
    base_url: Option<&str>,
    api_key: &str,
    catalog: Option<&Catalog>,
) -> Result<Provider, String> {
    let error = |e: animist::provider::ProviderError| e.to_string();
    let slice = |c: &Catalog| super::catalog::provider_catalog(c, kind, base_url);
    let provider = match kind {
        ProviderType::OpenAI | ProviderType::CustomOpenAICompatible => {
            let mut config = OpenAiConfig {
                api_key: Some(api_key.to_string()),
                // Preserve Chat Completions support for presets and proxies.
                protocol: Protocol::ChatCompletions,
                catalog: catalog.and_then(slice),
                ..Default::default()
            };
            if let Some(url) = base_url { config.base_url = url.to_string(); }
            if matches!(kind, ProviderType::CustomOpenAICompatible) && base_url.is_none() {
                return Err("Base URL required for a custom OpenAI-compatible provider".into());
            }
            Provider::new(OpenAi::new(config).map_err(error)?)
        }
        ProviderType::Anthropic => {
            let mut config = AnthropicConfig {
                api_key: Some(api_key.into()),
                catalog: catalog.and_then(slice),
                ..Default::default()
            };
            if let Some(url) = base_url { config.base_url = url.into(); }
            Provider::new(Anthropic::new(config).map_err(error)?)
        }
        ProviderType::Ollama => {
            let config = OllamaConfig {
                base_url: ollama_url(base_url),
                catalog: catalog.and_then(slice),
            };
            Provider::new(Ollama::new(config))
        }
        ProviderType::Synthetic => {
            let mut config = SyntheticConfig { api_key: Some(api_key.into()), ..Default::default() };
            if let Some(url) = base_url { config.base_url = url.into(); }
            Provider::new(Synthetic::new(config).map_err(error)?)
        }
        ProviderType::LlamaCpp => {
            let mut config = LlamaCppConfig {
                api_key: (!api_key.is_empty()).then(|| api_key.into()),
                catalog: catalog.and_then(slice),
                ..Default::default()
            };
            if let Some(url) = base_url { config.base_url = url.into(); }
            Provider::new(LlamaCpp::new(config).map_err(error)?)
        }
        ProviderType::Omlx => {
            let mut config = OmlxConfig {
                api_key: (!api_key.is_empty()).then(|| api_key.into()),
                catalog: catalog.and_then(slice),
                ..Default::default()
            };
            if let Some(url) = base_url { config.base_url = url.into(); }
            Provider::new(Omlx::new(config).map_err(error)?)
        }
        ProviderType::ZaiCodingPlan => {
            let mut config = ZaiCodingPlanConfig {
                api_key: Some(api_key.into()),
                catalog: catalog.and_then(slice),
                ..Default::default()
            };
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
        thinking: thinking_config(params.thinking),
        ..Default::default()
    })
}

/// Maps the domain level onto Animist's request enum. The level has already
/// been resolved against the model's capability by the caller.
pub(crate) fn thinking_config(level: ThinkingLevel) -> ThinkingConfig {
    match level {
        ThinkingLevel::Off => ThinkingConfig::Off,
        ThinkingLevel::Adaptive => ThinkingConfig::Adaptive,
        effort => ThinkingConfig::Effort(effort_to_animist(effort)),
    }
}

pub(crate) fn effort_to_animist(level: ThinkingLevel) -> animist::provider::Effort {
    use animist::provider::Effort;
    match level {
        ThinkingLevel::Low => Effort::Low,
        ThinkingLevel::Medium => Effort::Medium,
        ThinkingLevel::High => Effort::High,
        ThinkingLevel::XHigh => Effort::XHigh,
        ThinkingLevel::Max => Effort::Max,
        // Not efforts; only reachable for an already-rejected level.
        ThinkingLevel::Off | ThinkingLevel::Adaptive => Effort::Adaptive,
    }
}

/// Inverse mapping for model listings. `minimal` and Animist's `adaptive`
/// effort have no domain counterpart and are dropped.
pub(crate) fn effort_to_level(effort: &animist::provider::Effort) -> Option<ThinkingLevel> {
    use animist::provider::Effort;
    match effort {
        Effort::Low => Some(ThinkingLevel::Low),
        Effort::Medium => Some(ThinkingLevel::Medium),
        Effort::High => Some(ThinkingLevel::High),
        Effort::XHigh => Some(ThinkingLevel::XHigh),
        Effort::Max => Some(ThinkingLevel::Max),
        Effort::Adaptive | Effort::Minimal => None,
    }
}

/// Builds the capability slice Animist validates reasoning against. With the
/// plain default every model reads as "no reasoning" and any effort request
/// is rejected as unsupported.
pub(crate) fn model_info(capability: Option<&ModelThinking>) -> ModelInfo {
    let mut info = ModelInfo::default();
    if let Some(cap) = capability {
        info.features.thinking = Thinking::builder()
            .supported(cap.supported)
            .required(cap.required)
            .efforts(
                cap.efforts
                    .iter()
                    .map(|l| effort_to_animist(*l))
                    .collect::<Vec<animist::provider::Effort>>(),
            )
            .build();
    }
    info
}

/// Preserve every message's role and position; the separate system preamble is
/// passed through unchanged. Protocol-specific fallback is explicit below.
/// User messages carry their images after the text; the text block is only
/// emitted when non-empty because Anthropic rejects empty text blocks.
pub(crate) fn prepare_messages(history: Vec<PromptMessage>) -> Vec<Message> {
    history
        .into_iter()
        .map(|message| {
            let (role, content, images) = match message {
                PromptMessage::System { content } => (Role::System, content, Vec::new()),
                PromptMessage::User { content, images } => (Role::User, content, images),
                PromptMessage::Assistant { content } => (Role::Assistant, content, Vec::new()),
            };
            let mut blocks = Vec::with_capacity(1 + images.len());
            if !content.is_empty() || images.is_empty() {
                blocks.push(ContentBlock::Text { text: content });
            }
            for image in images {
                match image {
                    PromptImage::Bytes { media_type, data } => {
                        blocks.push(ContentBlock::Image {
                            source: ImageSource::from_bytes(media_type, &data),
                        });
                    }
                    // Unresolved files must never reach the wire; the chat path
                    // resolves them before `prepare_messages` runs.
                    PromptImage::File { .. } => {}
                }
            }
            Message::builder()
                .role(role)
                .kind(MessageKind::Turn)
                .content(blocks)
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
/// `capability` is the model's reported reasoning capability, used to build the
/// Animist `ModelInfo`; `on_thinking` receives reasoning deltas (never persisted).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn stream_completion(
    kind: &ProviderType,
    base_url: Option<&str>,
    model_name: &str,
    capability: Option<&ModelThinking>,
    system: &str,
    history: Vec<PromptMessage>,
    api_key: &str,
    params: &GenerationParams,
    mut on_text: impl FnMut(String) -> Result<(), String> + Send,
    mut on_thinking: impl FnMut(String) + Send,
) -> Result<StreamResponse, String> {
    // The catalog only shapes listings; request-time capability comes from the
    // saved entry, so never wait on a fetch here.
    let catalog = super::catalog::loaded();
    let provider = build_provider(kind, base_url, api_key, catalog.as_deref())?;
    let mut model = Model::builder()
        .id(model_name)
        .provider(provider.clone())
        .info(model_info(capability))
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
            match event {
                ProviderEvent::TextDelta { text } => on_text(text)?,
                ProviderEvent::ThinkingDelta { text } => on_thinking(text),
                _ => {}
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
    fn user_images_follow_text_and_empty_text_is_omitted() {
        use animist::history::ImageSource;
        let image = |media_type: &str, byte: u8| PromptImage::Bytes {
            media_type: media_type.into(),
            data: vec![byte],
        };
        let messages = prepare_messages(vec![
            PromptMessage::user_with_images(
                "What is this?",
                vec![image("image/png", 1), image("image/jpeg", 2)],
            ),
            PromptMessage::user_with_images(String::new(), vec![image("image/gif", 3)]),
            // A text-only message with no images still gets its text block.
            PromptMessage::user("plain"),
            // Unresolved files never reach the wire.
            PromptMessage::user_with_images(
                "unresolved",
                vec![PromptImage::File {
                    path: "/data/attachments/missing.png".into(),
                    media_type: "image/png".into(),
                }],
            ),
            PromptMessage::assistant("reply"),
        ]);

        let shape = |m: &Message| -> Vec<String> {
            m.content
                .iter()
                .map(|b| match b {
                    ContentBlock::Text { .. } => "text".into(),
                    ContentBlock::Image { source } => match source {
                        ImageSource::Base64 { media_type, data } => {
                            format!("image:{media_type}:{data}")
                        }
                        ImageSource::Url { .. } => "image:url".into(),
                    },
                    _ => "other".into(),
                })
                .collect()
        };
        assert_eq!(
            shape(&messages[0]),
            vec!["text", "image:image/png:AQ==", "image:image/jpeg:Ag=="]
        );
        // Image-only user turn: no empty text block, which Anthropic rejects.
        assert_eq!(shape(&messages[1]), vec!["image:image/gif:Aw=="]);
        assert_eq!(shape(&messages[2]), vec!["text"]);
        // The file variant was dropped and its text kept.
        assert_eq!(shape(&messages[3]), vec!["text"]);
        assert_eq!(messages[4].role, Role::Assistant);
        assert_eq!(shape(&messages[4]), vec!["text"]);
        assert!(messages[..4].iter().all(|m| m.role == Role::User));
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
            thinking: ThinkingLevel::Off,
        };
        let options = request_options(&params).unwrap();
        assert_eq!(options.max_output_tokens, Some(2048));
        assert_eq!(options.stop_sequences, params.stop_sequences);
        assert_eq!(options.frequency_penalty, Some(0.5));
        assert_eq!(options.thinking, ThinkingConfig::Off);
        params.max_tokens = Some(u64::MAX);
        assert!(request_options(&params).is_err());
    }

    #[test]
    fn thinking_levels_map_onto_animist_requests_and_model_info() {
        params_to_config(ThinkingLevel::Off, ThinkingConfig::Off);
        params_to_config(ThinkingLevel::Adaptive, ThinkingConfig::Adaptive);
        params_to_config(
            ThinkingLevel::XHigh,
            ThinkingConfig::Effort(animist::provider::Effort::XHigh),
        );

        // No capability → Animist's default "no reasoning" info.
        let unknown = model_info(None);
        assert!(!unknown.features.thinking.supported);
        assert!(unknown.features.thinking.efforts.is_empty());

        let cap = ModelThinking::manual(ThinkingLevel::High);
        let info = model_info(Some(&cap));
        assert!(info.features.thinking.supported);
        assert!(!info.features.thinking.required);
        assert_eq!(
            info.features.thinking.efforts,
            vec![
                animist::provider::Effort::Low,
                animist::provider::Effort::Medium,
                animist::provider::Effort::High
            ]
        );
    }

    fn params_to_config(level: ThinkingLevel, expected: ThinkingConfig) {
        let params = GenerationParams {
            thinking: level,
            ..Default::default()
        };
        assert_eq!(request_options(&params).unwrap().thinking, expected);
    }

    #[test]
    fn legacy_providers_return_actionable_errors() {
        assert!(build_provider(&ProviderType::Gemini, None, "", None)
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
            thinking: ThinkingLevel::Off,
        };
        let mut tokens = String::new();
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            stream_completion(
                &ProviderType::CustomOpenAICompatible,
                Some(&url),
                "fixture",
                None,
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
                |_| {},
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
                    None,
                    &before,
                    history,
                    "fixture-key",
                    &GenerationParams::default(),
                    |_| Ok(()),
                    |_| {},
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
                None,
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
                |_| {},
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
            None,
            "",
            vec![PromptMessage::user("Hello")],
            "fixture-key",
            &GenerationParams::default(),
            |text| {
                tokens.push_str(&text);
                Ok(())
            },
            |_| {},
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
            None,
            "",
            vec![],
            "fixture-key",
            &GenerationParams::default(),
            |_| Ok(()),
            |_| {},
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
                None,
                "",
                vec![PromptMessage::user("Hello")],
                "fixture-key",
                &GenerationParams::default(),
                |text| {
                    tokens.push_str(&text);
                    Ok(())
                },
                |_| {},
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
