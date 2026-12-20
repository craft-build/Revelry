//! Per-character consolidated memory (the "dream"): one long-term note that
//! merges the rolling summaries of a character's conversations, maintained
//! in the background with the conversation's own chat provider. Works
//! without embeddings; gated by the cross-conversation memory toggle.

use crate::domain::conversation::Conversation;
use crate::domain::provider::ProviderConfig;
use crate::domain::thinking::ThinkingLevel;

use super::providers::{response_text, stream_completion};
use super::{GenerationParams, PromptMessage};
use crate::ai::embeddings::{
    character_memory_dreamed_at_key, character_memory_key, db_call, read_app_setting,
    write_app_setting, CROSS_MEMORY_SETTING_KEY,
};
use crate::db::DbCommand;

/// Timeout for the background memory completion call.
const DREAM_TIMEOUT_SECS: u64 = 120;

/// Conversations whose summaries feed one dream (newest first).
const DREAM_MAX_CONVERSATIONS: usize = 8;

/// Minimum eligible conversations before an automatic dream runs at all.
/// Below this the manual "Reflect now" still works.
pub const AUTO_DREAM_MIN_CONVERSATIONS: usize = 2;

/// Minimum pause between automatic dreams for one character.
pub const AUTO_DREAM_INTERVAL_SECS: i64 = 600;

const DREAM_PREAMBLE: &str = "You maintain a fictional character's long-term memory across many \
separate conversations with the same user. Merge the new material into the existing memory: \
keep durable facts (relationships, promises, revealed secrets, places and objects, the user's \
preferences and circumstances), drop duplicates and transient detail, and resolve contradictions \
in favour of the newest material. Keep every name exactly as written. Write in third person, at \
most 400 words, and output only the memory itself — no preamble, no headings, no commentary.";

/// One conversation's contribution to a dream.
#[derive(Debug, Clone)]
pub struct DreamMaterial {
    pub title: String,
    pub summary: String,
}

/// Everything a dream pass needs besides the provider.
#[derive(Debug, Clone)]
pub struct DreamInput {
    pub character_name: String,
    /// The existing note (empty = first dream).
    pub previous: String,
    /// Newest-updated first.
    pub materials: Vec<DreamMaterial>,
}

/// Generates the consolidated memory for one character. `materials` are
/// per-conversation summaries, newest first. Rejects empty output.
pub async fn generate_character_memory(
    provider: &ProviderConfig,
    model_name: &str,
    api_key: &str,
    character_name: &str,
    previous: Option<&str>,
    materials: &[(String, String)],
) -> Result<String, String> {
    if materials.is_empty() {
        return Err("no conversations to reflect on".to_string());
    }

    let mut material = String::new();
    for (title, summary) in materials {
        material.push_str(&format!("## {title}\n{}\n\n", summary.trim()));
    }
    let prompt = match previous {
        Some(prev) if !prev.trim().is_empty() => format!(
            "Character: {character_name}\n\nExisting memory of {character_name}:\n{prev}\n\n\
             Material from conversations with the user (newest first):\n{material}\
             Produce {character_name}'s updated memory."
        ),
        _ => format!(
            "Character: {character_name}\n\n\
             Material from conversations with the user (newest first):\n{material}\
             Produce {character_name}'s memory."
        ),
    };

    // Memory consolidation is a maintenance call: never ask for reasoning and
    // never inherit a conversation's level.
    let params = GenerationParams {
        temperature: Some(0.3),
        max_tokens: Some(1024),
        thinking: ThinkingLevel::Off,
        ..Default::default()
    };
    let provider_type = provider.provider_type.clone();
    let base_url = provider.base_url.clone();

    tokio::time::timeout(std::time::Duration::from_secs(DREAM_TIMEOUT_SECS), async {
        let response = stream_completion(
            &provider_type,
            base_url.as_deref(),
            model_name,
            None,
            DREAM_PREAMBLE,
            vec![PromptMessage::user(prompt)],
            api_key,
            &params,
            |_| Ok(()),
            |_| {},
        )
        .await?;
        let output = response_text(&response);
        if output.trim().is_empty() {
            Err("memory came back empty".to_string())
        } else {
            Ok(output.trim().to_string())
        }
    })
    .await
    .map_err(|_| "memory generation timed out".to_string())?
}

/// Eligible dream input for a character: requires the cross-conversation
/// toggle, then collects conversations with the character that are not
/// "start fresh", postdate the forgotten cutoff when one exists (summaries
/// carry no per-fact timestamps, so forgotten conversations are excluded
/// whole), and have a non-empty summary. `Ok(None)` = nothing to do.
pub async fn build_dream_input(
    db: &std::sync::mpsc::Sender<DbCommand>,
    character_id: &str,
) -> Result<Option<DreamInput>, String> {
    let enabled = read_app_setting(db, CROSS_MEMORY_SETTING_KEY).await?;
    if enabled.as_deref() != Some("true") {
        return Ok(None);
    }

    let forgotten_at: Option<jiff::Timestamp> = match read_app_setting(
        db,
        &crate::ai::embeddings::memory_forgotten_key(character_id),
    )
    .await
    {
        Ok(Some(raw)) => raw.parse::<jiff::Timestamp>().ok(),
        _ => None,
    };

    let (characters, conversations) = tokio::try_join!(
        db_call(db, |reply| DbCommand::LoadCharacters { reply }),
        db_call(db, |reply| DbCommand::LoadConversations { reply }),
    )
    .map_err(|e| e.to_string())?;
    let Some(character) = characters.iter().find(|c| c.id == character_id) else {
        return Ok(None);
    };

    let mut eligible: Vec<&Conversation> = conversations
        .iter()
        .filter(|c| c.character_id == character_id && !c.summary.trim().is_empty())
        .collect();
    // Forgotten conversations are excluded whole (summaries carry no
    // per-fact timestamps); per-conversation "start fresh" opt-outs skip
    // their conversation too.
    let mut kept = Vec::new();
    for conversation in eligible.drain(..) {
        if forgotten_at.is_some_and(|cutoff| conversation.created_at < cutoff) {
            continue;
        }
        let disabled = read_app_setting(
            db,
            &crate::ai::embeddings::memory_disabled_key(&conversation.id),
        )
        .await
        .ok()
        .flatten();
        if disabled.as_deref() == Some("true") {
            continue;
        }
        kept.push(conversation);
    }
    if kept.is_empty() {
        return Ok(None);
    }
    kept.sort_by_key(|c| std::cmp::Reverse(c.updated_at));
    kept.truncate(DREAM_MAX_CONVERSATIONS);

    let previous = read_app_setting(db, &character_memory_key(character_id))
        .await?
        .unwrap_or_default();

    Ok(Some(DreamInput {
        character_name: character.name.clone(),
        previous,
        materials: kept
            .into_iter()
            .map(|c| DreamMaterial {
                title: c.title.clone(),
                summary: c.summary.clone(),
            })
            .collect(),
    }))
}

/// Runs one dream pass and persists the note (plus the timestamp of this
/// automatic-or-manual success). Returns the new memory.
pub async fn run_character_dream(
    db: &std::sync::mpsc::Sender<DbCommand>,
    provider: &ProviderConfig,
    model_name: &str,
    api_key: &str,
    character_id: &str,
) -> Result<String, String> {
    let input = build_dream_input(db, character_id)
        .await?
        .ok_or_else(|| "No conversations with summaries to reflect on yet".to_string())?;
    let materials: Vec<(String, String)> = input
        .materials
        .iter()
        .map(|m| (m.title.clone(), m.summary.clone()))
        .collect();
    let memory = generate_character_memory(
        provider,
        model_name,
        api_key,
        &input.character_name,
        (!input.previous.trim().is_empty()).then_some(input.previous.as_str()),
        &materials,
    )
    .await?;
    persist_memory(db, character_id, &memory).await?;
    Ok(memory)
}

async fn persist_memory(
    db: &std::sync::mpsc::Sender<DbCommand>,
    character_id: &str,
    memory: &str,
) -> Result<(), String> {
    write_app_setting(db, &character_memory_key(character_id), memory).await?;
    write_app_setting(
        db,
        &character_memory_dreamed_at_key(character_id),
        &jiff::Timestamp::now().to_string(),
    )
    .await
}

/// Sets or clears a character's cross-conversation memory cutoff.
/// Forgetting also empties the consolidated note so nothing from before the
/// cutoff lingers; the next dream (or manual reflect) rebuilds it. Restoring
/// does nothing — recall simply resumes from the surviving material.
pub async fn apply_memory_forgotten(
    db: &std::sync::mpsc::Sender<DbCommand>,
    character_id: &str,
    forgotten: bool,
) -> Result<(), String> {
    let cutoff_key = crate::ai::embeddings::memory_forgotten_key(character_id);
    if forgotten {
        write_app_setting(db, &cutoff_key, &jiff::Timestamp::now().to_string()).await?;
        write_app_setting(db, &character_memory_key(character_id), "").await
    } else {
        write_app_setting(db, &cutoff_key, "").await
    }
}

/// Provider + model for a character's dream: the most recently updated
/// conversation with that character that pins both.
pub async fn resolve_character_provider(
    db: &std::sync::mpsc::Sender<DbCommand>,
    character_id: &str,
) -> Result<Option<(ProviderConfig, String)>, String> {
    let (providers, conversations) = tokio::try_join!(
        db_call(db, |reply| DbCommand::LoadProviders { reply }),
        db_call(db, |reply| DbCommand::LoadConversations { reply }),
    )
    .map_err(|e| e.to_string())?;
    let newest = conversations
        .iter()
        .filter(|c| c.character_id == character_id)
        .filter_map(|c| c.provider_id.as_ref().map(|p| (p, c)))
        .max_by_key(|(_, c)| c.updated_at);
    let Some((provider_id, conversation)) = newest else {
        return Ok(None);
    };
    let Some(model_name) = conversation
        .model_name
        .as_ref()
        .filter(|m| !m.trim().is_empty())
    else {
        return Ok(None);
    };
    Ok(providers
        .into_iter()
        .find(|p| p.id == *provider_id)
        .map(|provider| (provider, model_name.clone())))
}

/// Fire-and-forget automatic dream after a summary refresh. Skips silently
/// unless at least two conversations are eligible and the last automatic
/// dream for this character is at least [`AUTO_DREAM_INTERVAL_SECS`] old.
pub fn spawn_character_dream(
    db: std::sync::mpsc::Sender<DbCommand>,
    provider: ProviderConfig,
    model_name: String,
    api_key: String,
    character_id: String,
) {
    tokio::spawn(async move {
        let dreamed_at = read_app_setting(&db, &character_memory_dreamed_at_key(&character_id))
            .await
            .ok()
            .flatten()
            .and_then(|raw| raw.parse::<jiff::Timestamp>().ok());
        if let Some(last) = dreamed_at {
            let elapsed = jiff::Timestamp::now().as_second() - last.as_second();
            if elapsed < AUTO_DREAM_INTERVAL_SECS {
                tracing::debug!("automatic dream skipped: last ran {elapsed}s ago");
                return;
            }
        }

        let Some(input) = build_dream_input(&db, &character_id).await.unwrap_or(None) else {
            return;
        };
        if input.materials.len() < AUTO_DREAM_MIN_CONVERSATIONS {
            return;
        }

        match run_character_dream(&db, &provider, &model_name, &api_key, &character_id).await {
            Ok(memory) => {
                tracing::debug!(
                    "character memory refreshed ({} conversations, {} chars)",
                    input.materials.len(),
                    memory.chars().count()
                );
            }
            Err(e) => tracing::debug!("character dream skipped: {e}"),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn character_memory_merges_previous_note_and_summaries() {
        let (url, server) = crate::ai::test_http::server(
            200,
            crate::ai::test_http::chat_body("Mira distrusts the harbour guild.", true),
        )
        .await;
        let mut provider = ProviderConfig::new(
            "Fixture".into(),
            crate::domain::provider::ProviderType::OpenAI,
        );
        provider.base_url = Some(url);
        let memory = generate_character_memory(
            &provider,
            "fixture",
            "fixture-key",
            "Mira",
            Some("Mira owes the user a favour."),
            &[
                ("The smugglers".into(), "Mira met the guild".into()),
                ("Storm".into(), "The guild betrayed her".into()),
            ],
        )
        .await
        .unwrap();
        assert_eq!(memory, "Mira distrusts the harbour guild.");

        let (_, request) = server.await.unwrap();
        assert_eq!(request["temperature"], 0.3);
        assert_eq!(request["max_completion_tokens"], 1024);
        let system = content_text(&request["messages"][0]["content"]);
        assert!(system.contains("long-term memory") && system.contains("400 words"));
        let prompt = content_text(&request["messages"][1]["content"]);
        assert!(prompt.contains("Character: Mira"));
        assert!(prompt.contains("Mira owes the user a favour."));
        assert!(prompt.contains("## The smugglers\nMira met the guild"));
        assert!(prompt.contains("The guild betrayed her"));
        assert!(prompt.contains("Produce Mira's updated memory."));
    }

    #[tokio::test]
    async fn character_memory_without_previous_note_is_a_first_dream() {
        let (url, server) = crate::ai::test_http::server(
            200,
            crate::ai::test_http::chat_body("First memory", true),
        )
        .await;
        let mut provider = ProviderConfig::new(
            "Fixture".into(),
            crate::domain::provider::ProviderType::OpenAI,
        );
        provider.base_url = Some(url);
        generate_character_memory(
            &provider,
            "fixture",
            "fixture-key",
            "Mira",
            Some("   "),
            &[("Only chat".into(), "Mira arrived".into())],
        )
        .await
        .unwrap();
        let (_, request) = server.await.unwrap();
        let prompt = content_text(&request["messages"][1]["content"]);
        assert!(!prompt.contains("Existing memory"));
        assert!(prompt.contains("Produce Mira's memory."));
    }

    #[tokio::test]
    async fn character_memory_rejects_empty_output_and_no_material() {
        let (url, server) =
            crate::ai::test_http::server(200, crate::ai::test_http::chat_body("   ", true)).await;
        let mut provider = ProviderConfig::new(
            "Fixture".into(),
            crate::domain::provider::ProviderType::OpenAI,
        );
        provider.base_url = Some(url);
        let error = generate_character_memory(
            &provider,
            "fixture",
            "fixture-key",
            "Mira",
            None,
            &[("Chat".into(), "Something".into())],
        )
        .await
        .expect_err("blank output must error");
        assert_eq!(error, "memory came back empty");
        server.await.unwrap();

        let no_material =
            generate_character_memory(&provider, "fixture", "fixture-key", "Mira", None, &[])
                .await
                .expect_err("no material must error");
        assert_eq!(no_material, "no conversations to reflect on");
    }

    /// Chat message content as text, whether the wire form is a plain string
    /// (system) or an array of text parts (user).
    fn content_text(content: &serde_json::Value) -> String {
        match content {
            serde_json::Value::String(text) => text.clone(),
            serde_json::Value::Array(parts) => parts
                .iter()
                .filter_map(|part| part["text"].as_str())
                .collect(),
            _ => String::new(),
        }
    }

    // ── Input selection against a real DbWorker ──

    fn test_db() -> (crate::db::DbWorker, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "revelry-dream-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        let worker = crate::db::DbWorker::start(dir.join("test.db")).expect("worker starts");
        (worker, dir)
    }

    async fn seed(
        db: &std::sync::mpsc::Sender<DbCommand>,
        name: &str,
        summaries: &[(&str, bool)],
    ) -> (String, Vec<String>) {
        let mut character = crate::domain::character::CharacterCardV2::new(name.to_string());
        let saved = db_call(db, {
            let character = Box::new(character.clone());
            |reply| DbCommand::SaveCharacter { character, reply }
        })
        .await
        .unwrap();
        character = *saved;
        let mut ids = Vec::new();
        for (summary, with_summary) in summaries {
            let conversation = db_call(db, {
                let character_id = character.id.clone();
                |reply| DbCommand::StartConversation {
                    character_id,
                    reply,
                }
            })
            .await
            .unwrap();
            if *with_summary {
                db_call(db, {
                    let conversation_id = conversation.id.clone();
                    let summary = summary.to_string();
                    |reply| DbCommand::UpdateConversationSummary {
                        conversation_id,
                        summary,
                        summary_upto: 40,
                        reply,
                    }
                })
                .await
                .unwrap();
            }
            ids.push(conversation.id);
        }
        (character.id, ids)
    }

    #[tokio::test]
    async fn dream_input_requires_the_toggle_and_only_summarized_included_chats() {
        let (worker, dir) = test_db();
        let db = worker.sender().expect("db sender");
        let (character_id, conversation_ids) = seed(
            &db,
            "Mira",
            &[
                ("First chat summary", true),
                ("", false),
                ("Second chat", true),
            ],
        )
        .await;

        // Toggle off (default): nothing to do even with summaries present.
        assert!(build_dream_input(&db, &character_id)
            .await
            .unwrap()
            .is_none());

        write_app_setting(&db, CROSS_MEMORY_SETTING_KEY, "true")
            .await
            .unwrap();
        let input = build_dream_input(&db, &character_id)
            .await
            .unwrap()
            .expect("eligible");
        assert_eq!(input.character_name, "Mira");
        assert!(input.previous.is_empty());
        assert_eq!(input.materials.len(), 2, "only chats with summaries");
        assert!(input.materials.iter().all(|m| !m.summary.trim().is_empty()));

        // A "start fresh" conversation is excluded whole.
        write_app_setting(
            &db,
            &crate::ai::embeddings::memory_disabled_key(&conversation_ids[0]),
            "true",
        )
        .await
        .unwrap();
        let input = build_dream_input(&db, &character_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(input.materials.len(), 1);
        assert_eq!(input.materials[0].summary, "Second chat");

        // An existing note is carried in as `previous`.
        write_app_setting(&db, &character_memory_key(&character_id), "Earlier note")
            .await
            .unwrap();
        let input = build_dream_input(&db, &character_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(input.previous, "Earlier note");

        // A cutoff in the future excludes everything (every chat predates it).
        let future = (jiff::Timestamp::now() + jiff::Span::new().hours(1)).to_string();
        write_app_setting(
            &db,
            &crate::ai::embeddings::memory_forgotten_key(&character_id),
            &future,
        )
        .await
        .unwrap();
        assert!(build_dream_input(&db, &character_id)
            .await
            .unwrap()
            .is_none());

        drop(worker);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn forgetting_a_character_clears_its_memory_note_and_restoring_keeps_the_cutoff_off() {
        let (worker, dir) = test_db();
        let db = worker.sender().expect("db sender");
        let (character_id, _) = seed(&db, "Mira", &[("Chat", true)]).await;
        write_app_setting(&db, &character_memory_key(&character_id), "Stale note")
            .await
            .unwrap();

        apply_memory_forgotten(&db, &character_id, true)
            .await
            .unwrap();
        assert_eq!(
            read_app_setting(&db, &character_memory_key(&character_id))
                .await
                .unwrap()
                .as_deref(),
            Some("")
        );
        let cutoff = read_app_setting(
            &db,
            &crate::ai::embeddings::memory_forgotten_key(&character_id),
        )
        .await
        .unwrap()
        .unwrap_or_default();
        assert!(!cutoff.is_empty(), "cutoff recorded");

        apply_memory_forgotten(&db, &character_id, false)
            .await
            .unwrap();
        assert_eq!(
            read_app_setting(
                &db,
                &crate::ai::embeddings::memory_forgotten_key(&character_id)
            )
            .await
            .unwrap()
            .as_deref(),
            Some("")
        );
        // The note is not resurrected on restore.
        assert_eq!(
            read_app_setting(&db, &character_memory_key(&character_id))
                .await
                .unwrap()
                .as_deref(),
            Some("")
        );

        drop(worker);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn character_provider_resolves_from_the_newest_pinned_conversation() {
        let (worker, dir) = test_db();
        let db = worker.sender().expect("db sender");
        let (character_id, _) = seed(&db, "Mira", &[("Chat", true)]).await;
        assert!(
            resolve_character_provider(&db, &character_id)
                .await
                .unwrap()
                .is_none(),
            "no provider pinned yet"
        );

        drop(worker);
        let _ = std::fs::remove_dir_all(dir);
    }
}
