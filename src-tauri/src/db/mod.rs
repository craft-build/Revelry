pub mod app_settings;
pub mod characters;
pub mod conversations;
pub mod embeddings;
pub mod generation;
pub mod lorebook;
pub mod migrations;
pub mod models;
pub mod personas;
pub mod providers;
pub mod regex_scripts;

use crate::db::embeddings::EmbeddingRow;
use crate::domain::character::CharacterCardV2;
use crate::domain::conversation::{Conversation, Message, MessageBranch, SearchResult};
use crate::domain::generation::GenerationPreset;
use crate::domain::lorebook::{Lorebook, LorebookEntry};
use crate::domain::persona::Persona;
use crate::domain::provider::ProviderConfig;
use crate::domain::regex_script::RegexScript;
use crate::domain::thinking::ThinkingLevel;
use rusqlite::Connection;
use std::path::PathBuf;
use std::sync::mpsc;
use tokio::sync::oneshot;

/// Commands sent to the DbWorker background thread.
/// Each variant carries a `reply` oneshot channel so callers can await results.
///
/// # reply.send() Error Handling
///
/// The `reply` field is a `tokio::sync::oneshot::Sender`. If the receiver
/// has already been dropped (e.g., the caller's future was cancelled), `reply.send()`
/// returns `Err(_)`. This is a benign "broken pipe" — not a bug — and is safely
/// ignored with `let _ = reply.send(result);` throughout `handle_command`.
/// The result is simply discarded since no one is waiting for it.
///
/// # Enum Size
///
/// This enum has many variants, some carrying large payloads (e.g., `CharacterCardV2`).
/// The enum's size is dominated by its largest variant. If this becomes a memory
/// concern, large payloads can be `Box`ed (e.g., `character: Box<CharacterCardV2>`).
/// Currently the overhead is acceptable since commands are short-lived and sent
/// one at a time through the channel.
#[derive(Debug)]
pub enum DbCommand {
    // Character operations
    LoadCharacters {
        reply: oneshot::Sender<anyhow::Result<Vec<CharacterCardV2>>>,
    },
    SaveCharacter {
        character: Box<CharacterCardV2>,
        reply: oneshot::Sender<anyhow::Result<Box<CharacterCardV2>>>,
    },
    DeleteCharacter {
        id: String,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
    SearchCharacters {
        query: String,
        reply: oneshot::Sender<anyhow::Result<Vec<CharacterCardV2>>>,
    },

    // Persona operations
    LoadPersonas {
        reply: oneshot::Sender<anyhow::Result<Vec<Persona>>>,
    },
    SavePersona {
        persona: Persona,
        reply: oneshot::Sender<anyhow::Result<Persona>>,
    },
    DeletePersona {
        id: String,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
    SearchPersonas {
        query: String,
        reply: oneshot::Sender<anyhow::Result<Vec<Persona>>>,
    },

    // Conversation operations
    LoadConversations {
        reply: oneshot::Sender<anyhow::Result<Vec<Conversation>>>,
    },
    StartConversation {
        character_id: String,
        reply: oneshot::Sender<anyhow::Result<Conversation>>,
    },
    DeleteConversation {
        id: String,
        /// Attachment file paths the deleted messages referenced.
        reply: oneshot::Sender<anyhow::Result<Vec<String>>>,
    },
    SearchConversations {
        query: String,
        reply: oneshot::Sender<anyhow::Result<Vec<Conversation>>>,
    },
    UpdateConversationPersona {
        conversation_id: String,
        persona_id: Option<String>,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
    UpdateConversationProvider {
        conversation_id: String,
        provider_id: Option<String>,
        model_name: Option<String>,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
    RenameConversation {
        id: String,
        title: String,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },

    // Message operations
    LoadMessages {
        conversation_id: String,
        branch_id: Option<String>,
        reply: oneshot::Sender<anyhow::Result<Vec<Message>>>,
    },
    SaveMessage {
        message: Message,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
    DeleteMessage {
        id: String,
        /// Attachment file paths the deleted message referenced.
        reply: oneshot::Sender<anyhow::Result<Vec<String>>>,
    },
    DeleteMessagesAfterSortOrder {
        conversation_id: String,
        sort_order: i32,
        branch_id: Option<String>,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
    UpdateMessageContent {
        id: String,
        content: String,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },

    // Branch operations
    CreateBranch {
        branch: MessageBranch,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
    LoadBranchesForMessage {
        parent_message_id: String,
        reply: oneshot::Sender<anyhow::Result<Vec<MessageBranch>>>,
    },
    LoadAllBranches {
        conversation_id: String,
        reply: oneshot::Sender<anyhow::Result<Vec<MessageBranch>>>,
    },
    DeleteBranch {
        branch_id: String,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
    CountBranches {
        conversation_id: String,
        reply: oneshot::Sender<anyhow::Result<i64>>,
    },
    SearchMessages {
        query: String,
        reply: oneshot::Sender<anyhow::Result<Vec<SearchResult>>>,
    },

    // Preset operations
    LoadPresets {
        reply: oneshot::Sender<anyhow::Result<Vec<GenerationPreset>>>,
    },
    SavePreset {
        preset: GenerationPreset,
        reply: oneshot::Sender<anyhow::Result<GenerationPreset>>,
    },
    DeletePreset {
        id: String,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },

    // Conversation generation settings update
    UpdateConversationGeneration {
        conversation_id: String,
        generation_preset_id: Option<String>,
        override_max_tokens: Option<i64>,
        thinking_level: Option<ThinkingLevel>,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },

    // Lorebook operations
    LoadLorebooks {
        reply: oneshot::Sender<anyhow::Result<Vec<Lorebook>>>,
    },
    SaveLorebook {
        lorebook: Lorebook,
        reply: oneshot::Sender<anyhow::Result<Lorebook>>,
    },
    DeleteLorebook {
        id: String,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },

    // Lorebook entry operations
    LoadLorebookEntries {
        lorebook_id: String,
        reply: oneshot::Sender<anyhow::Result<Vec<LorebookEntry>>>,
    },
    SaveLorebookEntry {
        entry: LorebookEntry,
        reply: oneshot::Sender<anyhow::Result<LorebookEntry>>,
    },
    DeleteLorebookEntry {
        id: String,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },

    // Character-lorebook junction
    AssignLorebookToCharacter {
        character_id: String,
        lorebook_id: String,
        sort_order: i32,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
    RemoveLorebookFromCharacter {
        character_id: String,
        lorebook_id: String,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
    LoadCharacterLorebooks {
        character_id: String,
        reply: oneshot::Sender<anyhow::Result<Vec<Lorebook>>>,
    },

    // Conversation-lorebook junction
    AssignLorebookToConversation {
        conversation_id: String,
        lorebook_id: String,
        sort_order: i32,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
    RemoveLorebookFromConversation {
        conversation_id: String,
        lorebook_id: String,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
    LoadConversationLorebooks {
        conversation_id: String,
        reply: oneshot::Sender<anyhow::Result<Vec<Lorebook>>>,
    },

    // Bulk entry loading for multiple lorebooks (used by ChatContext)
    LoadLorebookEntriesForLorebooks {
        lorebook_ids: Vec<String>,
        reply: oneshot::Sender<anyhow::Result<Vec<LorebookEntry>>>,
    },

    // Regex script operations
    LoadRegexScripts {
        character_id: String,
        reply: oneshot::Sender<anyhow::Result<Vec<RegexScript>>>,
    },
    SaveRegexScript {
        script: RegexScript,
        reply: oneshot::Sender<anyhow::Result<RegexScript>>,
    },
    DeleteRegexScript {
        id: String,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },

    // Provider operations
    LoadProviders {
        reply: oneshot::Sender<anyhow::Result<Vec<ProviderConfig>>>,
    },
    SaveProvider {
        provider: ProviderConfig,
        reply: oneshot::Sender<anyhow::Result<ProviderConfig>>,
    },
    DeleteProvider {
        id: String,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },

    // App settings operations
    LoadAppSetting {
        key: String,
        reply: oneshot::Sender<anyhow::Result<Option<String>>>,
    },
    SaveAppSetting {
        key: String,
        value: String,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
    LoadAppSettingsByPrefix {
        prefix: String,
        reply: oneshot::Sender<anyhow::Result<Vec<(String, String)>>>,
    },

    // Embedding index operations
    UpsertEmbedding {
        row: Box<EmbeddingRow>,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
    DeleteEmbeddingByRef {
        ref_id: String,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
    DeleteEmbeddingsByNamespace {
        namespace: String,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
    DeleteEmbeddingsByModel {
        model_key: String,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
    LoadEmbeddings {
        namespace: String,
        model_key: Option<String>,
        reply: oneshot::Sender<anyhow::Result<Vec<crate::db::embeddings::EmbeddingRecord>>>,
    },
    GetEmbedding {
        namespace: String,
        ref_id: String,
        reply: oneshot::Sender<anyhow::Result<Option<crate::db::embeddings::EmbeddingRecord>>>,
    },
    LoadEmbeddingsForNamespaces {
        namespaces: Vec<String>,
        model_key: Option<String>,
        reply: oneshot::Sender<
            anyhow::Result<
                std::collections::HashMap<String, Vec<crate::db::embeddings::EmbeddingRecord>>,
            >,
        >,
    },
    LoadEmbeddingsByPrefix {
        prefix: String,
        model_key: String,
        reply:
            oneshot::Sender<anyhow::Result<Vec<(String, crate::db::embeddings::EmbeddingRecord)>>>,
    },
    LoadMessagesWithConversation {
        ids: Vec<String>,
        reply: oneshot::Sender<anyhow::Result<Vec<(Message, String, String)>>>,
    },
    CountEmbeddings {
        reply: oneshot::Sender<anyhow::Result<Vec<(String, String, i64)>>>,
    },

    // Conversation summary (memory layer)
    UpdateConversationSummary {
        conversation_id: String,
        summary: String,
        summary_upto: i64,
        reply: oneshot::Sender<anyhow::Result<()>>,
    },
}

/// Database worker running on a dedicated background thread.
/// Owns the SQLite connection and processes all DB operations serially.
/// This prevents main-thread blocking per PITFALLS.md Pitfall 3.
///
/// A worker is [`Clone`]; every clone shares one command channel. The
/// channel may be attached late: on Android the database path is only known
/// once the Kotlin path plugin answers (see [`crate::platform`]), so the
/// app manages a [`pending`](Self::pending) worker and callers block in
/// [`send`](Self::send) until [`bind`](Self::bind) delivers the database.
#[derive(Clone)]
pub struct DbWorker {
    shared: std::sync::Arc<DbShared>,
}

struct DbShared {
    state: std::sync::Mutex<DbState>,
    ready: std::sync::Condvar,
}

enum DbState {
    Pending,
    Ready(mpsc::Sender<DbCommand>),
    Failed(String),
}

/// How long a caller waits for the database to come up before giving up.
const STARTUP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

impl DbWorker {
    /// A worker whose database has not been started yet.
    pub fn pending() -> Self {
        Self::from_state(DbState::Pending)
    }

    fn from_state(state: DbState) -> Self {
        Self {
            shared: std::sync::Arc::new(DbShared {
                state: std::sync::Mutex::new(state),
                ready: std::sync::Condvar::new(),
            }),
        }
    }

    /// Starts the DbWorker background thread.
    /// Creates the database directory if it doesn't exist, opens the connection,
    /// runs migrations, and seeds built-in presets.
    pub fn start(db_path: PathBuf) -> Result<Self, String> {
        let (sender, receiver) = mpsc::channel::<DbCommand>();

        std::thread::spawn(move || {
            // Create parent directory if needed
            if let Some(parent) = db_path.parent() {
                if !parent.exists() {
                    if let Err(e) = std::fs::create_dir_all(parent) {
                        tracing::error!("Failed to create database directory {:?}: {}", parent, e);
                        return;
                    }
                }
            }

            // Open database connection
            let mut conn = match Connection::open(&db_path) {
                Ok(c) => c,
                Err(e) => {
                    tracing::error!("Failed to open database at {:?}: {}", db_path, e);
                    return;
                }
            };

            // Run migrations
            if let Err(e) = migrations::run_migrations(&mut conn) {
                tracing::error!("Failed to run migrations: {}", e);
                return;
            }

            // Seed built-in presets (idempotent)
            if let Err(e) = generation::seed_builtin_presets(&conn) {
                tracing::error!("Failed to seed built-in presets: {}", e);
                return;
            }

            tracing::info!("Database initialized at {:?}", db_path);

            // Process commands serially on the background thread
            while let Ok(cmd) = receiver.recv() {
                DbWorker::handle_command(&conn, cmd);
            }

            tracing::info!("DbWorker thread shutting down");
        });

        Ok(Self::from_state(DbState::Ready(sender)))
    }

    /// Attaches this worker to the database described by `result`: either a
    /// running [`DbWorker`] (which becomes inert) or the reason it could not
    /// start. Waiting callers are released either way.
    pub fn bind(&self, result: Result<Self, String>) {
        let state = match result {
            Ok(other) => {
                let mut other_state = other.shared.state.lock().unwrap_or_else(|e| e.into_inner());
                match std::mem::replace(&mut *other_state, DbState::Pending) {
                    DbState::Ready(sender) => DbState::Ready(sender),
                    DbState::Failed(error) => DbState::Failed(error),
                    DbState::Pending => {
                        DbState::Failed("the database was never started".to_string())
                    }
                }
            }
            Err(error) => DbState::Failed(error),
        };

        let mut guard = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        *guard = state;
        drop(guard);
        self.shared.ready.notify_all();
    }

    fn wait_for_sender(&self) -> Result<mpsc::Sender<DbCommand>, String> {
        let deadline = std::time::Instant::now() + STARTUP_TIMEOUT;
        let mut guard = self.shared.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            match &*guard {
                DbState::Ready(sender) => return Ok(sender.clone()),
                DbState::Failed(error) => {
                    return Err(format!("The database is unavailable: {error}"))
                }
                DbState::Pending => {}
            }
            let (updated, timeout) = self
                .shared
                .ready
                .wait_timeout(
                    guard,
                    deadline.saturating_duration_since(std::time::Instant::now()),
                )
                .unwrap_or_else(|e| e.into_inner());
            guard = updated;
            if timeout.timed_out() {
                return Err("The database did not start in time".to_string());
            }
        }
    }

    /// Sends a command to the background thread.
    pub fn send(&self, cmd: DbCommand) -> Result<(), String> {
        self.wait_for_sender()?
            .send(cmd)
            .map_err(|e| format!("Failed to send DB command: {}", e))
    }

    /// Returns a clone of the command sender for fire-and-forget DB writes
    /// from outside the Tauri command layer (e.g. incremental persistence of
    /// streamed AI messages). The std mpsc channel is unbounded, so `send`
    /// never blocks.
    pub fn sender(&self) -> Result<mpsc::Sender<DbCommand>, String> {
        self.wait_for_sender()
    }

    /// Handles a single DbCommand on the background thread.
    /// Calls real CRUD functions from the db sub-modules and sends
    /// the result back through the oneshot reply channel.
    fn handle_command(conn: &Connection, cmd: DbCommand) {
        match cmd {
            DbCommand::LoadCharacters { reply } => {
                let result = characters::load_characters(conn);
                let _ = reply.send(result);
            }
            DbCommand::SaveCharacter { character, reply } => {
                let result = if characters::load_character(conn, &character.id)
                    .unwrap_or(None)
                    .is_some()
                {
                    characters::update_character(conn, &character).map(|_| character.clone())
                } else {
                    characters::insert_character(conn, &character).map(|_| character.clone())
                };
                let _ = reply.send(result);
            }
            DbCommand::DeleteCharacter { id, reply } => {
                let result = characters::delete_character(conn, &id);
                let _ = reply.send(result);
            }
            DbCommand::SearchCharacters { query, reply } => {
                let result = characters::search_characters(conn, &query);
                let _ = reply.send(result);
            }
            DbCommand::LoadPersonas { reply } => {
                let result = personas::load_personas(conn);
                let _ = reply.send(result);
            }
            DbCommand::SavePersona { persona, reply } => {
                let result = if personas::load_persona(conn, &persona.id)
                    .unwrap_or(None)
                    .is_some()
                {
                    personas::update_persona(conn, &persona).map(|_| persona.clone())
                } else {
                    personas::insert_persona(conn, &persona).map(|_| persona.clone())
                };
                let _ = reply.send(result);
            }
            DbCommand::DeletePersona { id, reply } => {
                let result = personas::delete_persona(conn, &id);
                let _ = reply.send(result);
            }
            DbCommand::SearchPersonas { query, reply } => {
                let result = personas::search_personas(conn, &query);
                let _ = reply.send(result);
            }
            DbCommand::LoadConversations { reply } => {
                let result = conversations::load_conversations(conn);
                let _ = reply.send(result);
            }
            DbCommand::StartConversation {
                character_id,
                reply,
            } => {
                let result = conversations::start_conversation(conn, &character_id);
                let _ = reply.send(result);
            }
            DbCommand::DeleteConversation { id, reply } => {
                let result = conversations::delete_conversation(conn, &id);
                let _ = reply.send(result);
            }
            DbCommand::SearchConversations { query, reply } => {
                let result = conversations::search_conversations(conn, &query);
                let _ = reply.send(result);
            }
            DbCommand::UpdateConversationPersona {
                conversation_id,
                persona_id,
                reply,
            } => {
                let result = conversations::update_conversation_persona(
                    conn,
                    &conversation_id,
                    persona_id.as_deref(),
                );
                let _ = reply.send(result);
            }
            DbCommand::UpdateConversationProvider {
                conversation_id,
                provider_id,
                model_name,
                reply,
            } => {
                let result = conversations::update_conversation_provider(
                    conn,
                    &conversation_id,
                    provider_id.as_deref(),
                    model_name.as_deref(),
                );
                let _ = reply.send(result);
            }
            DbCommand::RenameConversation { id, title, reply } => {
                let result = conversations::rename_conversation(conn, &id, &title);
                let _ = reply.send(result);
            }
            DbCommand::LoadMessages {
                conversation_id,
                branch_id,
                reply,
            } => {
                let result =
                    conversations::load_messages(conn, &conversation_id, branch_id.as_deref());
                let _ = reply.send(result);
            }
            DbCommand::SaveMessage { message, reply } => {
                let result = conversations::save_message(conn, &message);
                let _ = reply.send(result);
            }
            DbCommand::DeleteMessage { id, reply } => {
                let result = conversations::delete_message(conn, &id);
                let _ = reply.send(result);
            }
            DbCommand::DeleteMessagesAfterSortOrder {
                conversation_id,
                sort_order,
                branch_id,
                reply,
            } => {
                let result = conversations::delete_messages_after_sort_order_branch(
                    conn,
                    &conversation_id,
                    sort_order,
                    branch_id.as_deref(),
                );
                let _ = reply.send(result);
            }
            DbCommand::UpdateMessageContent { id, content, reply } => {
                let result = conversations::update_message_content(conn, &id, &content);
                let _ = reply.send(result);
            }
            DbCommand::LoadPresets { reply } => {
                let result = generation::load_presets(conn);
                let _ = reply.send(result);
            }
            DbCommand::SavePreset { preset, reply } => {
                let result = if generation::load_presets(conn)
                    .unwrap_or_default()
                    .iter()
                    .any(|p| p.id == preset.id)
                {
                    generation::update_preset(conn, &preset).map(|_| preset.clone())
                } else {
                    generation::insert_preset(conn, &preset).map(|_| preset.clone())
                };
                let _ = reply.send(result);
            }
            DbCommand::DeletePreset { id, reply } => {
                let result = generation::delete_preset(conn, &id);
                let _ = reply.send(result);
            }
            DbCommand::UpdateConversationGeneration {
                conversation_id,
                generation_preset_id,
                override_max_tokens,
                thinking_level,
                reply,
            } => {
                let result = conversations::update_conversation_generation(
                    conn,
                    &conversation_id,
                    generation_preset_id.as_deref(),
                    override_max_tokens,
                    thinking_level,
                );
                let _ = reply.send(result);
            }

            // Lorebook operations
            DbCommand::LoadLorebooks { reply } => {
                let result = lorebook::load_lorebooks(conn);
                let _ = reply.send(result);
            }
            DbCommand::SaveLorebook { lorebook, reply } => {
                let result = if lorebook::load_lorebook(conn, &lorebook.id)
                    .unwrap_or(None)
                    .is_some()
                {
                    lorebook::update_lorebook(conn, &lorebook).map(|_| lorebook.clone())
                } else {
                    lorebook::insert_lorebook(conn, &lorebook).map(|_| lorebook.clone())
                };
                let _ = reply.send(result);
            }
            DbCommand::DeleteLorebook { id, reply } => {
                let result = lorebook::delete_lorebook(conn, &id);
                let _ = reply.send(result);
            }

            // Lorebook entry operations
            DbCommand::LoadLorebookEntries { lorebook_id, reply } => {
                let result = lorebook::load_lorebook_entries(conn, &lorebook_id);
                let _ = reply.send(result);
            }
            DbCommand::SaveLorebookEntry { entry, reply } => {
                let result = if lorebook::load_lorebook_entries(conn, &entry.lorebook_id)
                    .unwrap_or_default()
                    .iter()
                    .any(|e| e.id == entry.id)
                {
                    lorebook::update_lorebook_entry(conn, &entry).map(|_| entry.clone())
                } else {
                    lorebook::insert_lorebook_entry(conn, &entry).map(|_| entry.clone())
                };
                let _ = reply.send(result);
            }
            DbCommand::DeleteLorebookEntry { id, reply } => {
                let result = lorebook::delete_lorebook_entry(conn, &id);
                let _ = reply.send(result);
            }

            // Character-lorebook junction
            DbCommand::AssignLorebookToCharacter {
                character_id,
                lorebook_id,
                sort_order,
                reply,
            } => {
                let result = lorebook::assign_lorebook_to_character(
                    conn,
                    &character_id,
                    &lorebook_id,
                    sort_order,
                );
                let _ = reply.send(result);
            }
            DbCommand::RemoveLorebookFromCharacter {
                character_id,
                lorebook_id,
                reply,
            } => {
                let result =
                    lorebook::remove_lorebook_from_character(conn, &character_id, &lorebook_id);
                let _ = reply.send(result);
            }
            DbCommand::LoadCharacterLorebooks {
                character_id,
                reply,
            } => {
                let result = lorebook::load_lorebooks_for_character(conn, &character_id);
                let _ = reply.send(result);
            }

            // Conversation-lorebook junction
            DbCommand::AssignLorebookToConversation {
                conversation_id,
                lorebook_id,
                sort_order,
                reply,
            } => {
                let result = lorebook::assign_lorebook_to_conversation(
                    conn,
                    &conversation_id,
                    &lorebook_id,
                    sort_order,
                );
                let _ = reply.send(result);
            }
            DbCommand::RemoveLorebookFromConversation {
                conversation_id,
                lorebook_id,
                reply,
            } => {
                let result = lorebook::remove_lorebook_from_conversation(
                    conn,
                    &conversation_id,
                    &lorebook_id,
                );
                let _ = reply.send(result);
            }
            DbCommand::LoadConversationLorebooks {
                conversation_id,
                reply,
            } => {
                let result = lorebook::load_lorebooks_for_conversation(conn, &conversation_id);
                let _ = reply.send(result);
            }

            // Bulk entry loading for multiple lorebooks
            DbCommand::LoadLorebookEntriesForLorebooks {
                lorebook_ids,
                reply,
            } => {
                let result = lorebook::load_entries_for_lorebooks(conn, &lorebook_ids);
                let _ = reply.send(result);
            }

            // Regex script operations
            DbCommand::LoadRegexScripts {
                character_id,
                reply,
            } => {
                let result = regex_scripts::load_regex_scripts(conn, &character_id);
                let _ = reply.send(result);
            }
            DbCommand::SaveRegexScript { script, reply } => {
                let result = if regex_scripts::load_regex_scripts(conn, &script.character_id)
                    .unwrap_or_default()
                    .iter()
                    .any(|s| s.id == script.id)
                {
                    regex_scripts::update_regex_script(conn, &script).map(|_| script.clone())
                } else {
                    regex_scripts::insert_regex_script(conn, &script).map(|_| script.clone())
                };
                let _ = reply.send(result);
            }
            DbCommand::DeleteRegexScript { id, reply } => {
                let result = regex_scripts::delete_regex_script(conn, &id);
                let _ = reply.send(result);
            }

            // Provider operations
            DbCommand::LoadProviders { reply } => {
                let result = providers::load_providers(conn);
                let _ = reply.send(result);
            }
            DbCommand::SaveProvider { provider, reply } => {
                let result = if providers::load_provider(conn, &provider.id)
                    .unwrap_or(None)
                    .is_some()
                {
                    providers::update_provider(conn, &provider).map(|_| provider.clone())
                } else {
                    providers::insert_provider(conn, &provider).map(|_| provider.clone())
                };
                let _ = reply.send(result);
            }
            DbCommand::DeleteProvider { id, reply } => {
                let result = providers::delete_provider(conn, &id);
                let _ = reply.send(result);
            }

            // Branch operations
            DbCommand::CreateBranch { branch, reply } => {
                let result = conversations::create_branch(conn, &branch);
                let _ = reply.send(result);
            }
            DbCommand::LoadBranchesForMessage {
                parent_message_id,
                reply,
            } => {
                let result = conversations::load_branches_for_message(conn, &parent_message_id);
                let _ = reply.send(result);
            }
            DbCommand::LoadAllBranches {
                conversation_id,
                reply,
            } => {
                let result =
                    conversations::load_all_branches_for_conversation(conn, &conversation_id);
                let _ = reply.send(result);
            }
            DbCommand::DeleteBranch { branch_id, reply } => {
                let result = conversations::delete_branch_by_id(conn, &branch_id);
                let _ = reply.send(result);
            }
            DbCommand::CountBranches {
                conversation_id,
                reply,
            } => {
                let result = conversations::count_branches_for_conversation(conn, &conversation_id);
                let _ = reply.send(result);
            }
            DbCommand::SearchMessages { query, reply } => {
                let result = conversations::search_messages(conn, &query);
                let _ = reply.send(result);
            }

            DbCommand::LoadAppSetting { key, reply } => {
                let result = app_settings::load_app_setting(conn, &key);
                let _ = reply.send(result);
            }
            DbCommand::SaveAppSetting { key, value, reply } => {
                let result = app_settings::save_app_setting(conn, &key, &value);
                let _ = reply.send(result);
            }
            DbCommand::LoadAppSettingsByPrefix { prefix, reply } => {
                let result = app_settings::load_app_settings_by_prefix(conn, &prefix);
                let _ = reply.send(result);
            }

            // Embedding index operations
            DbCommand::UpsertEmbedding { row, reply } => {
                let result = embeddings::upsert_embedding(conn, &row);
                let _ = reply.send(result);
            }
            DbCommand::DeleteEmbeddingByRef { ref_id, reply } => {
                let result = embeddings::delete_embedding_by_ref(conn, &ref_id);
                let _ = reply.send(result);
            }
            DbCommand::DeleteEmbeddingsByNamespace { namespace, reply } => {
                let result = embeddings::delete_embeddings_by_namespace(conn, &namespace);
                let _ = reply.send(result);
            }
            DbCommand::DeleteEmbeddingsByModel { model_key, reply } => {
                let result = embeddings::delete_embeddings_by_model(conn, &model_key);
                let _ = reply.send(result);
            }
            DbCommand::LoadEmbeddings {
                namespace,
                model_key,
                reply,
            } => {
                let result = embeddings::load_embeddings(conn, &namespace, model_key.as_deref());
                let _ = reply.send(result);
            }
            DbCommand::GetEmbedding {
                namespace,
                ref_id,
                reply,
            } => {
                let result = embeddings::get_embedding(conn, &namespace, &ref_id);
                let _ = reply.send(result);
            }
            DbCommand::LoadEmbeddingsForNamespaces {
                namespaces,
                model_key,
                reply,
            } => {
                let result = embeddings::load_embeddings_for_namespaces(
                    conn,
                    &namespaces,
                    model_key.as_deref(),
                );
                let _ = reply.send(result);
            }
            DbCommand::LoadEmbeddingsByPrefix {
                prefix,
                model_key,
                reply,
            } => {
                let result = embeddings::load_embeddings_by_prefix(conn, &prefix, &model_key);
                let _ = reply.send(result);
            }
            DbCommand::LoadMessagesWithConversation { ids, reply } => {
                let result = conversations::load_messages_with_conversation(conn, &ids);
                let _ = reply.send(result);
            }
            DbCommand::CountEmbeddings { reply } => {
                let result = embeddings::count_embeddings(conn);
                let _ = reply.send(result);
            }

            // Conversation summary (memory layer)
            DbCommand::UpdateConversationSummary {
                conversation_id,
                summary,
                summary_upto,
                reply,
            } => {
                let result = conversations::update_conversation_summary(
                    conn,
                    &conversation_id,
                    &summary,
                    summary_upto,
                );
                let _ = reply.send(result);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Helper: create oneshot pair, send command, block until reply arrives.
    /// Uses `blocking_recv()` which works outside a tokio runtime.
    fn send_and_recv<F, R>(worker: &DbWorker, f: F) -> anyhow::Result<R>
    where
        F: FnOnce(oneshot::Sender<anyhow::Result<R>>) -> DbCommand,
        R: Send + 'static,
    {
        let (reply_tx, reply_rx) = oneshot::channel();
        worker.send(f(reply_tx)).expect("Send should succeed");
        reply_rx
            .blocking_recv()
            .expect("Reply channel should not be dropped")
    }

    #[test]
    fn test_db_worker_starts_and_handles_send() {
        let tmp_dir = std::env::temp_dir().join("revelry_test_db_worker");
        let db_path = tmp_dir.join("test.db");

        // Clean up from previous test runs
        let _ = std::fs::remove_dir_all(&tmp_dir);

        let worker = DbWorker::start(db_path.clone()).expect("DbWorker should start");

        // Send a LoadCharacters command and get the reply
        let characters = send_and_recv(&worker, |reply| DbCommand::LoadCharacters { reply })
            .expect("LoadCharacters should succeed");
        assert!(characters.is_empty(), "Should have no characters initially");

        // Send a LoadPresets command and get the reply
        let presets = send_and_recv(&worker, |reply| DbCommand::LoadPresets { reply })
            .expect("LoadPresets should succeed");
        assert!(
            presets.len() >= 3,
            "Should have at least 3 built-in presets"
        );

        drop(worker);

        // Clean up
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_db_worker_creates_directory() {
        let tmp_dir = std::env::temp_dir().join("revelry_test_db_dir_creation");
        let nested = tmp_dir.join("nested").join("deep");
        let db_path = nested.join("test.db");

        // Clean up from previous test runs
        let _ = std::fs::remove_dir_all(&tmp_dir);

        let worker = DbWorker::start(db_path.clone()).expect("DbWorker should start");
        drop(worker);

        // Give the thread a moment to create the directory
        std::thread::sleep(Duration::from_millis(100));

        assert!(nested.exists(), "DbWorker should create parent directories");

        // Clean up
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_db_worker_crud_cycle() {
        let tmp_dir = std::env::temp_dir().join("revelry_test_db_worker_crud");
        let db_path = tmp_dir.join("test.db");

        // Clean up from previous test runs
        let _ = std::fs::remove_dir_all(&tmp_dir);

        let worker = DbWorker::start(db_path.clone()).expect("DbWorker should start");

        // Create a character and save it
        let character =
            crate::domain::character::CharacterCardV2::new("Integration Test".to_string());
        let saved = send_and_recv(&worker, |reply| DbCommand::SaveCharacter {
            character: Box::new(character.clone()),
            reply,
        })
        .expect("SaveCharacter should succeed");
        assert_eq!(saved.id, character.id);

        // Load characters
        let characters = send_and_recv(&worker, |reply| DbCommand::LoadCharacters { reply })
            .expect("LoadCharacters should succeed");
        assert_eq!(characters.len(), 1, "Should have 1 character");

        // Search characters
        let results = send_and_recv(&worker, |reply| DbCommand::SearchCharacters {
            query: "Integration".to_string(),
            reply,
        })
        .expect("SearchCharacters should succeed");
        assert_eq!(results.len(), 1, "Should find 1 character");

        // Delete the character
        send_and_recv(&worker, |reply| DbCommand::DeleteCharacter {
            id: character.id.clone(),
            reply,
        })
        .expect("DeleteCharacter should succeed");

        // Verify deletion
        let characters = send_and_recv(&worker, |reply| DbCommand::LoadCharacters { reply })
            .expect("LoadCharacters should succeed");
        assert!(characters.is_empty(), "Character should be deleted");

        // Test persona CRUD
        let persona =
            crate::domain::persona::Persona::new("Test Persona".to_string(), "Brave".to_string());
        let saved_persona = send_and_recv(&worker, |reply| DbCommand::SavePersona {
            persona: persona.clone(),
            reply,
        })
        .expect("SavePersona should succeed");
        assert_eq!(saved_persona.id, persona.id);

        let search_results = send_and_recv(&worker, |reply| DbCommand::SearchPersonas {
            query: "Brave".to_string(),
            reply,
        })
        .expect("SearchPersonas should succeed");
        assert_eq!(search_results.len(), 1, "Should find 1 persona");

        send_and_recv(&worker, |reply| DbCommand::DeletePersona {
            id: persona.id.clone(),
            reply,
        })
        .expect("DeletePersona should succeed");

        drop(worker);

        // Clean up
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
