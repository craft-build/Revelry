import type {
  CharacterCard,
  Conversation,
  Message,
  MessageAttachment,
  MessageBranch,
  SearchResult,
  UserPersona,
  Provider,
  GenerationPreset,
  Lorebook,
  LorebookActivationDetail,
  RegexScript,
  RegexTestResult,
  StreamChunk,
  ContextBudget,
  GenerateCharacterChunk,
  GeneratedCharacterData,
  EmbeddingConfig,
  EmbeddingStatus,
  EmbeddingTestResult,
  ModelThinking,
  ProviderModelEntry,
  ThinkingLevel,
} from "$lib/types";
import { Channel } from "@tauri-apps/api/core";
import { providerCanInfer } from "$lib/types";
import {
  resolveThinkingLevel,
  type ThinkingResolution,
} from "$lib/utils/thinking";
import { SvelteMap } from "svelte/reactivity";

const VALID_STOP_REASONS = ["end", "cancelled", "length", "error"] as const;
type StopReason = (typeof VALID_STOP_REASONS)[number];
import {
  getCharacters as apiGetCharacters,
  getEmbeddingConfig as apiGetEmbeddingConfig,
  setEmbeddingConfig as apiSetEmbeddingConfig,
  setConversationMemoryEnabled as apiSetConversationMemoryEnabled,
  setCharacterMemoryForgotten as apiSetCharacterMemoryForgotten,
  getConversationMemoryEnabled as apiGetConversationMemoryEnabled,
  listCharacterMemoryForgotten as apiListCharacterMemoryForgotten,
  getCharacterMemory as apiGetCharacterMemory,
  setCharacterMemory as apiSetCharacterMemory,
  dreamCharacterMemory as apiDreamCharacterMemory,
  getEmbeddingStatus as apiGetEmbeddingStatus,
  testEmbedding as apiTestEmbedding,
  rebuildEmbeddingIndex as apiRebuildEmbeddingIndex,
  saveCharacter as apiSaveCharacter,
  deleteCharacter as apiDeleteCharacter,
  getPersonas as apiGetPersonas,
  savePersona as apiSavePersona,
  deletePersona as apiDeletePersona,
  getConversations as apiGetConversations,
  startConversation as apiStartConversation,
  deleteConversation as apiDeleteConversation,
  getPresets as apiGetPresets,
  savePreset as apiSavePreset,
  deletePreset as apiDeletePreset,
  updateConversationGeneration as apiUpdateConversationGeneration,
  updateConversationPersona as apiUpdateConversationPersona,
  updateConversationProvider as apiUpdateConversationProvider,
  getLorebooks as apiGetLorebooks,
  saveLorebook as apiSaveLorebook,
  deleteLorebook as apiDeleteLorebook,
  importLorebook as apiImportLorebook,
  uploadAvatar as apiUploadAvatar,
  deleteAvatar as apiDeleteAvatar,
  getProviders as apiGetProviders,
  saveProvider as apiSaveProvider,
  deleteProvider as apiDeleteProvider,
  saveApiKey as apiSaveApiKey,
  deleteApiKey as apiDeleteApiKey,
  checkKeyringAvailable as apiCheckKeyringAvailable,
  assignLorebookToCharacter as apiAssignLorebookToCharacter,
  removeLorebookFromCharacter as apiRemoveLorebookFromCharacter,
  getCharacterLorebooks as apiGetCharacterLorebooks,
  getConversationLorebooks as apiGetConversationLorebooks,
  assignLorebookToConversation as apiAssignLorebookToConversation,
  removeLorebookFromConversation as apiRemoveLorebookFromConversation,
  getRegexScripts as apiGetRegexScripts,
  saveRegexScript as apiSaveRegexScript,
  deleteRegexScript as apiDeleteRegexScript,
  applySingleRegex as apiApplySingleRegex,
  startChat as apiStartChat,
  deleteAttachment as apiDeleteAttachment,
  stopGeneration as apiStopGeneration,
  regenerate as apiRegenerate,
  editAndResend as apiEditAndResend,
  deleteMessage as apiDeleteMessage,
  getMessages as apiGetMessages,
  forkConversation as apiForkConversation,
  getBranchesForConversation as apiGetBranchesForConversation,
  deleteBranch as apiDeleteBranch,
  searchMessages as apiSearchMessages,
  searchConversations as apiSearchConversations,
  renameConversation as apiRenameConversation,
  importCard as apiImportCard,
  exportCard as apiExportCard,
  generateCharacter as apiGenerateCharacter,
  stopCharacterGeneration as apiStopCharacterGeneration,
  getAppSetting as apiGetAppSetting,
  setAppSetting as apiSetAppSetting,
} from "$lib/data/api";
import { parseSteering } from "$lib/utils";
import {
  loadShikiTheme,
  getThemeColors,
  type ThemeColors,
} from "$lib/shiki.svelte";
import { open, save } from "@tauri-apps/plugin-dialog";

/** Default context window fallback when no model/provider limit is available. */
const DEFAULT_CONTEXT_LIMIT = 8192;

/** Max characters kept in conversation sidebar previews. */
const PREVIEW_LENGTH = 100;

/**
 * Root application state. Mirrors the AppModel/ChatModel/CharacterModel/SettingsModel
 * split from §6.2 of the design spec, but unified into a single Svelte 5 rune-store
 * that components reactively subscribe to.
 *
 * Hydrated from the Rust backend over Tauri IPC using typed invoke() wrappers.
 */
class AppState {
  // ── Library ────────────────────────────────────────────────────────────
  characters = $state<CharacterCard[]>([]);
  personas = $state<UserPersona[]>([]);
  lorebooks = $state<Lorebook[]>([]);
  conversations = $state<Conversation[]>([]);
  providers = $state<Provider[]>([]);
  presets = $state<GenerationPreset[]>([]);

  // ── Loading / error state ──────────────────────────────────────────────
  is_loading = $state<boolean>(true);
  init_error = $state<string | null>(null);

  // ── Active conversation ────────────────────────────────────────────────
  active_conversation_id = $state<string | null>(null);
  messages = $state<Message[]>([]);
  is_generating = $state<boolean>(false);

  // ── Context budget ─────────────────────────────────────────────────────
  context_budget = $state<ContextBudget | null>(null);

  // ── UI state ───────────────────────────────────────────────────────────
  // Below lg the sidebar is a drawer, so it starts closed there (tablets in
  // portrait, phones); desktop windows keep it open.
  sidebar_open = $state<boolean>(
    typeof window === "undefined" ||
      window.matchMedia("(width >= 64rem)").matches,
  );
  character_search_query = $state<string>("");
  keyring_available = $state<boolean>(true);
  focus_provider_selector = $state<boolean>(false);

  // ── Theme state ──────────────────────────────────────────────────────────
  theme = $state<"system" | "light" | "dark">("system");

  // ── Code theme state ──────────────────────────────────────────────────────
  code_theme_dark = $state<string>("vitesse-dark");
  code_theme_light = $state<string>("vitesse-light");
  /** Resolved colors of the active code theme. Drives chat bubble
   *  backgrounds and markdown prose colors so both always share the
   *  theme's palette (and its designed contrast). Null until resolved —
   *  consumers fall back to app tokens. */
  code_theme_colors = $state<ThemeColors | null>(null);

  // ── Branch state ───────────────────────────────────────────────────────
  active_branch_id = $state<string | null>(null);
  branches = $state<MessageBranch[]>([]);
  search_results = $state<SearchResult[]>([]);
  /** Semantic (embedding) message search toggle — only effective when
   *  embeddings are configured (app.embeddings_enabled). */
  search_semantic = $state(false);
  /** Conversations whose titles match the active search (alongside FTS message
   *  results). Populated by searchMessagesAction so the sidebar can surface
   *  title matches even when no message body matches. */
  searched_conversations = $state<Conversation[]>([]);
  is_searching = $state<boolean>(false);

  // ── Regex & lorebook state ───────────────────────────────────────────────
  regex_scripts = $state<Map<string, RegexScript[]>>(new Map());
  conversation_lorebooks = $state<Lorebook[]>([]);
  character_lorebooks = $state<Lorebook[]>([]);
  lorebook_detail_open = $state<boolean>(false);
  lorebook_details = $state<LorebookActivationDetail[]>([]);

  // ── Generation panel state ────────────────────────────────────────────────
  generation_panel_open = $state<boolean>(false);

  // ── Embedding state (semantic retrieval) ────────────────────────────────
  embedding_config = $state<EmbeddingConfig>({ source: "none" });
  embedding_status = $state<EmbeddingStatus | null>(null);
  /** Cross-conversation character memory toggle (off by default). */
  cross_conversation_memory = $state<boolean>(false);
  /** Pending new-chat memory prompt: character the user is about to chat
   *  with plus how many other conversations exist with them. Non-null while
   *  the MemoryPromptDialog is open. */
  memory_prompt = $state<{
    character: CharacterCard;
    other_count: number;
  } | null>(null);
  /** character_id → cutoff timestamp for characters whose cross-chat
   *  memories were forgotten (Library indicator + restore affordance).
   *  SvelteMap so in-place mutations stay reactive (plain Maps held in
   *  $state are not deeply proxied). */
  forgotten_memories = $state<SvelteMap<string, string>>(new SvelteMap());
  /** Cross-conversation memory participation for the active conversation
   *  (null = unknown/not loaded yet). */
  active_memory_enabled = $state<boolean | null>(null);
  /** The consolidated long-term memory note ("dream") last loaded, and
   *  the character it belongs to. Loaded when a conversation opens or the
   *  memory dialog opens; edited in CharacterMemoryDialog. */
  character_memory = $state("");
  character_memory_for = $state<string | null>(null);
  /** Character whose memory dialog is open (null = closed). */
  memory_dialog_character_id = $state<string | null>(null);

  // ── Character generation state ──────────────────────────────────────────
  is_generating_character = $state<boolean>(false);
  generated_character_preview = $state<string>("");
  generated_character_data = $state<GeneratedCharacterData | null>(null);
  generation_error = $state<string>("");

  // ── Derived ────────────────────────────────────────────────────────────
  get active_conversation(): Conversation | undefined {
    return this.conversations.find((c) => c.id === this.active_conversation_id);
  }

  get active_character(): CharacterCard | undefined {
    const conv = this.active_conversation;
    if (!conv) return undefined;
    return this.characters.find((c) => c.id === conv.character_id);
  }

  get active_persona(): UserPersona | undefined {
    const conv = this.active_conversation;
    const persona_id = conv?.creator_persona_id;
    if (!persona_id) return undefined;
    return this.personas.find((p) => p.id === persona_id);
  }

  get active_provider(): Provider | undefined {
    const conv = this.active_conversation;
    if (!conv?.provider_id) return undefined;
    return this.providers.find((p) => p.id === conv.provider_id);
  }

  get active_branch(): MessageBranch | undefined {
    if (!this.active_branch_id) return undefined;
    return this.branches.find((b) => b.id === this.active_branch_id);
  }

  /** Effective context window size for the active conversation.
   *  1. Use backend-reported budget limit if available
   *  2. Fall back to the model entry's context_window_size
   *  3. Fall back to the provider-level context_window_size
   *  4. Default to DEFAULT_CONTEXT_LIMIT */
  get effective_context_limit(): number {
    if (this.context_budget) return this.context_budget.tokensLimit;
    const provider = this.active_provider;
    if (!provider) return DEFAULT_CONTEXT_LIMIT;
    const conv = this.active_conversation;
    const modelName = conv?.model_name ?? provider.model_name;
    const modelEntry = provider.models.find((m) => m.name === modelName);
    if (modelEntry?.context_window_size) return modelEntry.context_window_size;
    if (provider.context_window_size) return provider.context_window_size;
    return DEFAULT_CONTEXT_LIMIT;
  }

  get active_preset(): GenerationPreset | undefined {
    const conv = this.active_conversation;
    if (!conv?.generation_preset_id) return undefined;
    return this.presets.find((p) => p.id === conv.generation_preset_id);
  }

  /** Effective target response length for the active conversation (in tokens).
   *  This is a soft instruction, NOT an API hard cap.
   *  Resolution order: override_max_tokens → active_preset.max_tokens → 0 (no instruction) */
  get effective_max_tokens(): number {
    const conv = this.active_conversation;
    if (conv?.override_max_tokens && conv.override_max_tokens > 0)
      return conv.override_max_tokens;
    const preset = this.active_preset;
    if (preset && preset.max_tokens > 0) return preset.max_tokens;
    return 0;
  }

  /** Model entry for the active conversation's model (falls back to the provider default). */
  get active_model_entry(): ProviderModelEntry | undefined {
    const provider = this.active_provider;
    if (!provider) return undefined;
    const modelName =
      this.active_conversation?.model_name ?? provider.model_name;
    return provider.models.find((m) => m.name === modelName);
  }

  /** Reasoning capability of the active model, when reported or set manually. */
  get active_thinking_capability(): ModelThinking | undefined {
    return this.active_model_entry?.thinking;
  }

  /** Whether the active model accepts image inputs; unknown reads as no. */
  get active_vision_capability(): boolean {
    return this.active_model_entry?.vision ?? false;
  }

  /** Reasoning level requested for the active conversation:
   *  override → model default → off. */
  get requested_thinking(): ThinkingLevel {
    return (
      this.active_conversation?.thinking_level ??
      this.active_thinking_capability?.default ??
      "off"
    );
  }

  /** Level that will actually be sent, clamped to the model's reported capability. */
  get effective_thinking(): ThinkingResolution {
    return resolveThinkingLevel(
      this.requested_thinking,
      this.active_thinking_capability,
    );
  }

  get resolved_theme(): "light" | "dark" {
    if (this.theme === "system") {
      if (typeof window === "undefined") return "dark";
      return window.matchMedia("(prefers-color-scheme: light)").matches
        ? "light"
        : "dark";
    }
    return this.theme;
  }

  get code_theme(): string {
    return this.resolved_theme === "light"
      ? this.code_theme_light
      : this.code_theme_dark;
  }

  get available_generation_providers(): Provider[] {
    return this.providers.filter(providerCanInfer);
  }

  get filtered_characters(): CharacterCard[] {
    const q = this.character_search_query.trim().toLowerCase();
    if (!q) return this.characters;
    return this.characters.filter(
      (c) =>
        c.name.toLowerCase().includes(q) ||
        c.description.toLowerCase().includes(q) ||
        c.tags?.some((t) => t.toLowerCase().includes(q)),
    );
  }

  get filtered_lorebooks(): Lorebook[] {
    const q = this.character_search_query.trim().toLowerCase();
    if (!q) return this.lorebooks;
    return this.lorebooks.filter(
      (l) =>
        l.name.toLowerCase().includes(q) ||
        l.description.toLowerCase().includes(q),
    );
  }

  get filtered_personas(): UserPersona[] {
    const q = this.character_search_query.trim().toLowerCase();
    if (!q) return this.personas;
    return this.personas.filter(
      (p) =>
        p.name.toLowerCase().includes(q) ||
        p.personality.toLowerCase().includes(q) ||
        p.tags?.some((t) => t.toLowerCase().includes(q)),
    );
  }

  // ── Character generation ──────────────────────────────────────────────────

  generateCharacter(idea: string, providerId: string, modelName: string): void {
    const provider = this.providers.find(
      (p) => p.id === providerId && providerCanInfer(p),
    );
    if (!provider) {
      this.generation_error =
        "No valid provider selected. Choose an enabled, supported provider and configure its API key if required.";
      return;
    }

    this.is_generating_character = true;
    this.generated_character_preview = "";
    this.generated_character_data = null;
    this.generation_error = "";

    const onEvent = new Channel<GenerateCharacterChunk>();

    onEvent.onmessage = (chunk: GenerateCharacterChunk) => {
      switch (chunk.event) {
        case "token":
          this.generated_character_preview += chunk.data.content;
          break;
        case "complete":
          this.generated_character_data = chunk.data.character;
          this.is_generating_character = false;
          break;
        case "error":
          this.generation_error = chunk.data.error;
          this.is_generating_character = false;
          break;
      }
    };

    apiGenerateCharacter(idea, providerId, modelName, onEvent).catch((err) => {
      this.generation_error = err instanceof Error ? err.message : String(err);
      this.is_generating_character = false;
    });
  }

  clearGeneration(): void {
    if (this.is_generating_character) {
      apiStopCharacterGeneration().catch(() => {});
    }
    this.generated_character_preview = "";
    this.generated_character_data = null;
    this.generation_error = "";
    this.is_generating_character = false;
  }

  // ── Actions ────────────────────────────────────────────────────────────
  async hydrate() {
    this.is_loading = true;
    this.init_error = null;

    try {
      const results = await Promise.allSettled([
        apiGetCharacters(),
        apiGetPersonas(),
        apiGetLorebooks(),
        apiGetConversations(),
        apiGetPresets(),
        apiGetProviders(),
        apiGetEmbeddingConfig().catch(
          () => ({ source: "none" }) as EmbeddingConfig,
        ),
      ]);

      const [
        characters,
        personas,
        lorebooks,
        conversations,
        presets,
        providers,
        embeddingConfig,
      ] = results;

      if (characters.status === "fulfilled") {
        this.characters = characters.value;
      } else {
        console.error("Failed to load characters:", characters.reason);
      }

      if (personas.status === "fulfilled") {
        this.personas = personas.value;
      } else {
        console.error("Failed to load personas:", personas.reason);
      }

      if (lorebooks.status === "fulfilled") {
        this.lorebooks = lorebooks.value;
      } else {
        console.error("Failed to load lorebooks:", lorebooks.reason);
      }

      if (conversations.status === "fulfilled") {
        this.conversations = conversations.value;
      } else {
        console.error("Failed to load conversations:", conversations.reason);
      }

      if (presets.status === "fulfilled") {
        this.presets = presets.value;
      } else {
        console.error("Failed to load presets:", presets.reason);
      }

      if (providers.status === "fulfilled") {
        this.providers = providers.value;
      } else {
        console.error("Failed to load providers:", providers.reason);
      }

      if (embeddingConfig.status === "fulfilled") {
        this.embedding_config = embeddingConfig.value;
      } else {
        console.error(
          "Failed to load embedding config:",
          embeddingConfig.reason,
        );
      }
      // Non-critical: best-effort status refresh after hydration.
      this.refreshEmbeddingStatus();
      apiGetAppSetting("memory_cross_conversation")
        .then((value) => {
          this.cross_conversation_memory = value === "true";
        })
        .catch(() => {});
      this.loadForgottenMemories();

      // If any critical data failed, set error state
      const criticalFailures = results
        .slice(0, 4) // characters, personas, lorebooks, conversations are critical
        .filter((r) => r.status === "rejected");

      if (criticalFailures.length > 0) {
        const firstError = criticalFailures[0] as PromiseRejectedResult;
        this.init_error =
          typeof firstError.reason === "string"
            ? firstError.reason
            : (firstError.reason?.message ?? "Failed to load application data");
      }

      // Load theme preference from backend
      try {
        const savedTheme = await apiGetAppSetting("theme");
        if (
          savedTheme === "system" ||
          savedTheme === "light" ||
          savedTheme === "dark"
        ) {
          this.theme = savedTheme;
        }
      } catch (err) {
        // Theme loading is non-critical, localStorage already handled by flash-prevention script
        console.warn("Failed to load theme from backend:", err);
      }

      // Load code theme preferences from backend
      try {
        const savedCodeThemeDark = await apiGetAppSetting("code_theme_dark");
        if (typeof savedCodeThemeDark === "string" && savedCodeThemeDark) {
          this.code_theme_dark = savedCodeThemeDark;
        }
        const savedCodeThemeLight = await apiGetAppSetting("code_theme_light");
        if (typeof savedCodeThemeLight === "string" && savedCodeThemeLight) {
          this.code_theme_light = savedCodeThemeLight;
        }
      } catch (err) {
        console.warn("Failed to load code theme settings from backend:", err);
      }
      // Sync <html> class with resolved theme
      document.documentElement.className = this.resolved_theme;
      // Resolve the active code theme's palette for bubbles + markdown
      void this.refreshCodeThemeColors();
    } catch (err) {
      this.init_error =
        err instanceof Error
          ? err.message
          : "Unknown error during initialization";
    } finally {
      this.is_loading = false;
    }
  }

  /** Re-reads providers from the backend. Hydration usually runs before the
   *  models.dev catalog finishes loading, so panels that depend on reported
   *  reasoning capability refresh once on mount. */
  async refreshProviders(): Promise<void> {
    try {
      this.providers = await apiGetProviders(true);
    } catch (err) {
      console.error("Failed to refresh providers:", err);
    }
  }

  openConversation(id: string, messages: Message[], branchId?: string | null) {
    this.active_conversation_id = id;
    this.messages = messages;
    this.active_branch_id = branchId ?? null;
    // Load branches for this conversation
    this.loadBranchesForConversation(id);
    this.loadConversationLorebooks(id);
    // Cross-conversation memory participation (best-effort, off-context safe).
    this.active_memory_enabled = null;
    apiGetConversationMemoryEnabled(id)
      .then((enabled) => {
        if (this.active_conversation_id === id) {
          this.active_memory_enabled = enabled;
        }
      })
      .catch(() => {});
    // The character's consolidated memory note (works without embeddings).
    if (this.active_character)
      this.loadCharacterMemory(this.active_character.id);
    // Load character lorebooks and regex scripts when opening conversation
    if (this.active_character) {
      this.loadCharacterLorebooks(this.active_character.id);
      this.loadRegexScripts(this.active_character.id);
    }
  }

  closeConversation() {
    this.active_conversation_id = null;
    this.messages = [];
    this.context_budget = null;
    this.active_branch_id = null;
    this.branches = [];
    this.conversation_lorebooks = [];
    this.character_lorebooks = [];
    this.lorebook_details = [];
    this.lorebook_detail_open = false;
    this.character_memory = "";
    this.character_memory_for = null;
  }

  appendMessage(message: Message) {
    this.messages = [...this.messages, message];
  }

  async deleteMessage(id: string): Promise<void> {
    const prev = this.messages;
    this.messages = this.messages.filter((m) => m.id !== id);
    try {
      await apiDeleteMessage(id);
    } catch (err) {
      console.error("Failed to delete message:", err);
      this.messages = prev;
      throw err;
    }
  }

  updateStreamingMessage(
    id: string,
    content: string,
    done = false,
    patch: Partial<Message> = {},
  ) {
    const idx = this.messages.findIndex((m) => m.id === id);
    if (idx !== -1) {
      this.messages[idx] = {
        ...this.messages[idx],
        ...patch,
        content,
        is_streaming: !done,
      };
    }
    if (done) this.is_generating = false;
  }

  /** Patch UI-only state on a streaming message (e.g. the reasoning indicator). */
  private patchStreamingMessage(id: string, patch: Partial<Message>) {
    const idx = this.messages.findIndex((m) => m.id === id);
    if (idx !== -1) this.messages[idx] = { ...this.messages[idx], ...patch };
  }

  /** Update a conversation's last_message_preview and updated_at in the sidebar list. */
  updateConversationPreview(conversationId: string, content: string) {
    const preview = content.slice(0, PREVIEW_LENGTH);
    const now = new Date().toISOString();
    this.conversations = this.conversations.map((c) =>
      c.id === conversationId
        ? { ...c, last_message_preview: preview, updated_at: now }
        : c,
    );
  }

  /** Update context budget from backend response. */
  updateContextBudget(budget: ContextBudget) {
    this.context_budget = budget;
  }

  toggleSidebar() {
    this.sidebar_open = !this.sidebar_open;
  }

  async savePreset(preset: GenerationPreset): Promise<GenerationPreset> {
    const saved = await apiSavePreset(preset);
    const idx = this.presets.findIndex((p) => p.id === saved.id);
    if (idx >= 0) {
      this.presets[idx] = saved;
    } else {
      this.presets.push(saved);
    }
    return saved;
  }

  async deletePreset(id: string): Promise<void> {
    await apiDeletePreset(id);
    this.presets = this.presets.filter((p) => p.id !== id);
  }

  /** Update a conversation's generation settings. `thinkingLevel` defaults to the
   *  current value so callers that only change preset/length don't reset it. */
  async updateConversationGeneration(
    presetId: string | null,
    overrideMaxTokens: number | null,
    thinkingLevel: ThinkingLevel | null = this.active_conversation
      ?.thinking_level ?? null,
  ): Promise<void> {
    const conv = this.active_conversation;
    if (!conv) return;
    await apiUpdateConversationGeneration(
      conv.id,
      presetId,
      overrideMaxTokens,
      thinkingLevel,
    );
    const idx = this.conversations.findIndex((c) => c.id === conv.id);
    if (idx >= 0) {
      this.conversations[idx] = {
        ...this.conversations[idx],
        generation_preset_id: presetId ?? undefined,
        override_max_tokens: overrideMaxTokens,
        thinking_level: thinkingLevel,
      };
    }
  }

  async setTheme(theme: "system" | "light" | "dark") {
    this.theme = theme;
    localStorage.setItem("revelry-theme", theme);
    document.documentElement.className = this.resolved_theme;
    void this.refreshCodeThemeColors();
    // Async backend persist — non-blocking, localStorage is the primary store
    try {
      await apiSetAppSetting("theme", theme);
    } catch (err) {
      console.error("Theme persist failed:", err);
    }
  }

  // ── Embeddings (semantic retrieval) ──────────────────────────────────────

  /** Saves the embedding config and refreshes status (a rebuild starts in
   *  the background when the model key changes). */
  async saveEmbeddingConfig(config: EmbeddingConfig): Promise<void> {
    await apiSetEmbeddingConfig(config);
    this.embedding_config = config;
    await this.refreshEmbeddingStatus();
  }

  async refreshEmbeddingStatus(): Promise<void> {
    try {
      this.embedding_status = await apiGetEmbeddingStatus();
    } catch {
      this.embedding_status = null;
    }
  }

  async testEmbeddingConnection(text?: string): Promise<EmbeddingTestResult> {
    return apiTestEmbedding(text);
  }

  async rebuildEmbeddingIndexAction(): Promise<void> {
    await apiRebuildEmbeddingIndex();
    await this.refreshEmbeddingStatus();
  }

  /** Toggles cross-conversation character memory (persisted app setting). */
  async toggleCrossConversationMemory(): Promise<void> {
    this.cross_conversation_memory = !this.cross_conversation_memory;
    try {
      await apiSetAppSetting(
        "memory_cross_conversation",
        this.cross_conversation_memory ? "true" : "false",
      );
    } catch (err) {
      console.error("Cross-conversation memory persist failed:", err);
    }
  }

  get embeddings_enabled(): boolean {
    return this.embedding_config.source !== "none";
  }

  async setCodeThemeDark(theme: string) {
    this.code_theme_dark = theme;
    localStorage.setItem("revelry-code-theme-dark", theme);
    void this.refreshCodeThemeColors();
    try {
      await apiSetAppSetting("code_theme_dark", theme);
    } catch (err) {
      console.error("Code theme dark persist failed:", err);
    }
  }

  async setCodeThemeLight(theme: string) {
    this.code_theme_light = theme;
    localStorage.setItem("revelry-code-theme-light", theme);
    void this.refreshCodeThemeColors();
    try {
      await apiSetAppSetting("code_theme_light", theme);
    } catch (err) {
      console.error("Code theme light persist failed:", err);
    }
  }

  /** Resolves the active code theme's colors (loading the Shiki theme on
   *  demand). Non-fatal on failure — bubble/prose styling keeps falling back
   *  to app tokens. */
  async refreshCodeThemeColors(): Promise<void> {
    const themeId = this.code_theme;
    try {
      await loadShikiTheme(themeId);
      const colors = await getThemeColors(themeId);
      // Discard stale resolutions if the theme changed while loading
      if (this.code_theme === themeId) {
        this.code_theme_colors = colors;
      }
    } catch (err) {
      console.warn("Failed to resolve code theme colors:", err);
    }
  }

  async switchPersona(persona_id: string) {
    if (!this.active_conversation_id) return;
    // Save previous value for rollback
    const prevPersonaId = this.active_conversation?.creator_persona_id;
    // Optimistically update local state
    this.conversations = this.conversations.map((c) =>
      c.id === this.active_conversation_id
        ? { ...c, creator_persona_id: persona_id }
        : c,
    );
    // Persist to backend
    try {
      await apiUpdateConversationPersona(
        this.active_conversation_id,
        persona_id,
      );
    } catch (err) {
      console.error("Failed to persist persona switch:", err);
      // Revert to previous value on failure
      this.conversations = this.conversations.map((c) =>
        c.id === this.active_conversation_id
          ? { ...c, creator_persona_id: prevPersonaId }
          : c,
      );
    }
  }

  // ── Conversation actions ────────────────────────────────────────────────

  /** Load all branches for a conversation. */
  async loadBranchesForConversation(conversationId: string): Promise<void> {
    try {
      this.branches = await apiGetBranchesForConversation(conversationId);
    } catch (err) {
      console.error("Failed to load branches:", err);
      this.branches = [];
    }
  }

  /** Switch to a different branch. Reloads messages for that branch. */
  async switchBranch(branchId: string | null): Promise<void> {
    if (!this.active_conversation_id) return;
    this.active_branch_id = branchId;
    try {
      const messages = await apiGetMessages(
        this.active_conversation_id,
        branchId,
      );
      this.messages = messages;
    } catch (err) {
      console.error("Failed to switch branch:", err);
      throw err;
    }
  }

  /** Fork from a specific message, creating a new branch. */
  async forkFromMessage(
    messageId: string,
    isAiMessage: boolean,
  ): Promise<void> {
    if (!this.active_conversation_id) return;
    try {
      const branch = await apiForkConversation(
        this.active_conversation_id,
        messageId,
      );
      this.branches = [...this.branches, branch];
      this.active_branch_id = branch.id;
      // Load messages for the new branch
      const messages = await apiGetMessages(
        this.active_conversation_id,
        branch.id,
      );
      this.messages = messages;

      // If forking from an AI message, auto-regenerate on the new branch
      if (isAiMessage) {
        await this.regenerate();
      }
    } catch (err) {
      console.error("Failed to create branch:", err);
      throw err;
    }
  }

  /** Delete a branch. If it's the active branch, switch to Main. */
  async deleteBranchAction(branchId: string): Promise<void> {
    try {
      await apiDeleteBranch(branchId);
      this.branches = this.branches.filter((b) => b.id !== branchId);
      if (this.active_branch_id === branchId) {
        this.active_branch_id = null;
        // Reload root messages
        if (this.active_conversation_id) {
          const messages = await apiGetMessages(
            this.active_conversation_id,
            null,
          );
          this.messages = messages;
        }
      }
    } catch (err) {
      console.error("Failed to delete branch:", err);
      throw err;
    }
  }

  /** Cycle to the previous or next branch at a given fork point.
   *  The ordered list is [Main (null), branch1, branch2, ...].
   *  Wraps around at both ends. */
  async cycleBranchAtForkPoint(
    parentMessageId: string,
    direction: "prev" | "next",
  ): Promise<void> {
    const siblingBranches = this.branches.filter(
      (b) => b.parent_message_id === parentMessageId,
    );
    if (siblingBranches.length === 0) return;

    // Build ordered list of branch IDs: null = Main, then each branch
    const ordered: (string | null)[] = [
      null,
      ...siblingBranches.map((b) => b.id),
    ];
    const currentIdx = ordered.indexOf(this.active_branch_id);
    if (currentIdx === -1) return;

    const len = ordered.length;
    const nextIdx =
      direction === "next"
        ? (currentIdx + 1) % len
        : (currentIdx - 1 + len) % len;

    await this.switchBranch(ordered[nextIdx]);
  }

  /** Search across all conversations and messages via backend FTS5, and also
   *  fetch title-matched conversations via search_conversations so the sidebar
   *  can surface conversations whose names match even without a message hit.
   *  When semantic search is toggled on (and embeddings are configured), the
   *  message search additionally merges embedding-similarity hits. */
  async searchMessagesAction(query: string): Promise<void> {
    if (!query.trim()) {
      this.search_results = [];
      this.searched_conversations = [];
      return;
    }
    this.is_searching = true;
    try {
      const [messageResults, conversationResults] = await Promise.all([
        apiSearchMessages(query.trim(), this.search_semantic),
        apiSearchConversations(query.trim()),
      ]);
      this.search_results = messageResults;
      this.searched_conversations = conversationResults;
    } catch (err) {
      console.error("Search failed:", err);
      this.search_results = [];
      this.searched_conversations = [];
    } finally {
      this.is_searching = false;
    }
  }

  /** Toggle semantic (embedding) message search on/off. */
  toggleSearchSemantic(): void {
    this.search_semantic = !this.search_semantic;
  }

  /** Navigate to a search result's conversation and optionally switch branch. */
  async navigateToSearchResult(result: SearchResult): Promise<void> {
    const messages = await apiGetMessages(
      result.conversation_id,
      result.branch_id ?? null,
    );
    this.openConversation(
      result.conversation_id,
      messages,
      result.branch_id ?? null,
    );
  }

  async startConversation(characterId: string): Promise<Conversation> {
    const conversation = await apiStartConversation(characterId);
    this.conversations = [conversation, ...this.conversations];
    return conversation;
  }

  /** Starts a new chat, showing the cross-conversation memory prompt when
   *  it's relevant (memory enabled + the character has history). Returns the
   *  created conversation, or null when the prompt took over — the dialog's
   *  choice path completes the navigation instead. */
  async beginConversation(characterId: string): Promise<Conversation | null> {
    const character = this.characters.find((c) => c.id === characterId);
    const other_count = this.conversations.filter(
      (c) => c.character_id === characterId,
    ).length;

    if (
      character &&
      this.embeddings_enabled &&
      this.cross_conversation_memory &&
      other_count > 0
    ) {
      this.memory_prompt = { character, other_count };
      return null;
    }
    return this.startConversation(characterId);
  }

  /** Applies the "start fresh" choice to an already-created conversation. */
  async setConversationMemoryEnabled(
    conversationId: string,
    enabled: boolean,
  ): Promise<void> {
    await apiSetConversationMemoryEnabled(conversationId, enabled);
  }

  /** Marks (or unmarks) a character's cross-conversation memories as
   *  forgotten. Forgotten = nothing before now is ever recalled again;
   *  vectors are untouched, the consolidated note is emptied. */
  async setCharacterMemoryForgotten(
    characterId: string,
    forgotten: boolean,
  ): Promise<void> {
    await apiSetCharacterMemoryForgotten(characterId, forgotten);
    if (forgotten) {
      this.forgotten_memories.set(characterId, new Date().toISOString());
      if (this.character_memory_for === characterId) {
        this.character_memory = "";
      }
    } else {
      this.forgotten_memories.delete(characterId);
    }
  }

  /** Loads the consolidated memory note for a character (best-effort).
   *  Only applied while the UI is still showing that character. */
  async loadCharacterMemory(characterId: string): Promise<void> {
    try {
      const note = await apiGetCharacterMemory(characterId);
      if (this.showsCharacterMemory(characterId)) {
        this.character_memory = note;
        this.character_memory_for = characterId;
      }
    } catch (err) {
      console.error("Failed to load character memory:", err);
    }
  }

  /** The open memory dialog's character, else the active chat's. */
  private showsCharacterMemory(characterId: string): boolean {
    return (
      this.memory_dialog_character_id === characterId ||
      this.active_conversation?.character_id === characterId
    );
  }

  /** Saves an edited note (empty clears). Rejected errors reach the dialog. */
  async saveCharacterMemory(
    characterId: string,
    content: string,
  ): Promise<void> {
    await apiSetCharacterMemory(characterId, content);
    if (this.showsCharacterMemory(characterId)) {
      this.character_memory = content;
      this.character_memory_for = characterId;
    }
  }

  /** Manual "Reflect now": regenerates the note from conversation summaries
   *  via the chat provider; resolves with the new note. */
  async dreamCharacterMemory(characterId: string): Promise<string> {
    const note = await apiDreamCharacterMemory(characterId);
    if (this.showsCharacterMemory(characterId)) {
      this.character_memory = note;
      this.character_memory_for = characterId;
    }
    return note;
  }

  /** Opens the memory dialog for a character and loads its note. */
  openMemoryDialog(characterId: string): void {
    this.memory_dialog_character_id = characterId;
    this.character_memory = "";
    this.character_memory_for = null;
    void this.loadCharacterMemory(characterId);
  }

  closeMemoryDialog(): void {
    this.memory_dialog_character_id = null;
    // Reload the active chat's note so a Library edit of another character
    // does not linger in the chat header's state.
    if (this.active_character)
      void this.loadCharacterMemory(this.active_character.id);
  }

  /** Toggles cross-conversation memory for the active conversation. */
  async toggleActiveConversationMemory(): Promise<void> {
    const id = this.active_conversation_id;
    if (!id) return;
    const next = !(this.active_memory_enabled ?? true);
    this.active_memory_enabled = next;
    try {
      await apiSetConversationMemoryEnabled(id, next);
    } catch (err) {
      this.active_memory_enabled = !next; // Revert on failure.
      console.error("Failed to toggle conversation memory:", err);
    }
  }

  /** Loads the per-character forgotten-memory cutoffs (Library indicators). */
  async loadForgottenMemories(): Promise<void> {
    try {
      const list = await apiListCharacterMemoryForgotten();
      const map = new SvelteMap<string, string>();
      for (const item of list) {
        map.set(item.characterId, item.forgottenAt);
      }
      this.forgotten_memories = map;
    } catch {
      this.forgotten_memories = new SvelteMap();
    }
  }

  dismissMemoryPrompt(): void {
    this.memory_prompt = null;
  }

  async deleteConversation(id: string): Promise<void> {
    try {
      await apiDeleteConversation(id);
      this.conversations = this.conversations.filter((c) => c.id !== id);
      if (this.active_conversation_id === id) {
        this.closeConversation();
      }
    } catch (err) {
      console.error("Failed to delete conversation:", err);
      throw err;
    }
  }

  /** Rename a conversation locally and persist the new title to the backend. */
  async renameConversation(id: string, title: string): Promise<void> {
    const prevTitle = this.conversations.find((c) => c.id === id)?.title;
    this.conversations = this.conversations.map((c) =>
      c.id === id ? { ...c, title } : c,
    );
    try {
      await apiRenameConversation(id, title);
    } catch (err) {
      console.error("Failed to persist conversation rename:", err);
      if (prevTitle !== undefined) {
        this.conversations = this.conversations.map((c) =>
          c.id === id ? { ...c, title: prevTitle } : c,
        );
      }
      throw err;
    }
  }

  // ── Character CRUD ──────────────────────────────────────────────────────

  async createCharacter(
    data: Omit<CharacterCard, "id" | "created_at" | "updated_at"> & {
      id?: string;
    },
  ): Promise<CharacterCard> {
    const character: CharacterCard = {
      id: data.id ?? crypto.randomUUID(),
      name: data.name,
      description: data.description ?? "",
      personality: data.personality ?? "",
      scenario: data.scenario ?? "",
      first_mes: data.first_mes ?? "",
      mes_example: data.mes_example ?? "",
      creator_notes: data.creator_notes ?? "",
      system_prompt: data.system_prompt ?? "",
      post_history_instructions: data.post_history_instructions ?? "",
      alternate_greetings: data.alternate_greetings ?? [],
      tags: data.tags ?? [],
      creator: data.creator ?? "",
      character_version: data.character_version ?? "2.0",
      avatar_path: data.avatar_path,
      extensions: data.extensions,
      character_book: data.character_book,
      default_persona_id: data.default_persona_id,
      default_preset_id: data.default_preset_id,
      lorebook_scan_depth: data.lorebook_scan_depth ?? 2,
      lorebook_recursive_depth: data.lorebook_recursive_depth ?? 2,
      created_at: new Date().toISOString(),
      updated_at: new Date().toISOString(),
    };
    try {
      const saved = await apiSaveCharacter(character);
      this.characters = [saved, ...this.characters];
      return saved;
    } catch (err) {
      console.error("Failed to create character:", err);
      throw err;
    }
  }

  async updateCharacter(character: CharacterCard): Promise<CharacterCard> {
    const prev = this.characters.find((c) => c.id === character.id);
    try {
      const saved = await apiSaveCharacter({
        ...character,
        updated_at: new Date().toISOString(),
      });
      this.characters = this.characters.map((c) =>
        c.id === saved.id ? saved : c,
      );
      return saved;
    } catch (err) {
      console.error("Failed to update character:", err);
      // Revert on failure
      if (prev) {
        this.characters = this.characters.map((c) =>
          c.id === prev.id ? prev : c,
        );
      }
      throw err;
    }
  }

  async deleteCharacter(id: string): Promise<void> {
    const character = this.characters.find((c) => c.id === id);
    try {
      if (character?.avatar_path) {
        try {
          await apiDeleteAvatar(character.avatar_path);
        } catch (err) {
          console.warn("Failed to delete avatar file:", err);
        }
      }
      await apiDeleteCharacter(id);
      this.characters = this.characters.filter((c) => c.id !== id);
      if (this.active_character?.id === id) {
        this.closeConversation();
      }
    } catch (err) {
      console.error("Failed to delete character:", err);
      throw err;
    }
  }

  // ── Persona CRUD ────────────────────────────────────────────────────────

  async createPersona(
    data: Omit<UserPersona, "id" | "created_at" | "updated_at"> & {
      id?: string;
    },
  ): Promise<UserPersona> {
    const persona: UserPersona = {
      id: data.id ?? crypto.randomUUID(),
      name: data.name,
      avatar_path: data.avatar_path,
      appearance: data.appearance ?? "",
      personality: data.personality ?? "",
      background: data.background ?? "",
      role_description: data.role_description ?? "",
      relationships: data.relationships ?? "",
      speech_style: data.speech_style ?? "",
      tags: data.tags ?? [],
      created_at: new Date().toISOString(),
      updated_at: new Date().toISOString(),
    };
    try {
      const saved = await apiSavePersona(persona);
      this.personas = [saved, ...this.personas];
      return saved;
    } catch (err) {
      console.error("Failed to create persona:", err);
      throw err;
    }
  }

  async updatePersona(persona: UserPersona): Promise<UserPersona> {
    const prev = this.personas.find((p) => p.id === persona.id);
    try {
      const saved = await apiSavePersona({
        ...persona,
        updated_at: new Date().toISOString(),
      });
      this.personas = this.personas.map((p) => (p.id === saved.id ? saved : p));
      return saved;
    } catch (err) {
      console.error("Failed to update persona:", err);
      if (prev) {
        this.personas = this.personas.map((p) => (p.id === prev.id ? prev : p));
      }
      throw err;
    }
  }

  async deletePersona(id: string): Promise<void> {
    const persona = this.personas.find((p) => p.id === id);
    try {
      if (persona?.avatar_path) {
        try {
          await apiDeleteAvatar(persona.avatar_path);
        } catch (err) {
          console.warn("Failed to delete avatar file:", err);
        }
      }
      await apiDeletePersona(id);
      this.personas = this.personas.filter((p) => p.id !== id);
    } catch (err) {
      console.error("Failed to delete persona:", err);
      throw err;
    }
  }

  // ── Lorebook CRUD ───────────────────────────────────────────────────────

  async createLorebook(name: string): Promise<Lorebook> {
    const lorebook: Lorebook = {
      id: crypto.randomUUID(),
      name,
      description: "",
      created_at: new Date().toISOString(),
      updated_at: new Date().toISOString(),
    };
    try {
      const saved = await apiSaveLorebook(lorebook);
      this.lorebooks = [saved, ...this.lorebooks];
      return saved;
    } catch (err) {
      console.error("Failed to create lorebook:", err);
      throw err;
    }
  }

  async updateLorebook(lorebook: Lorebook): Promise<Lorebook> {
    const prev = this.lorebooks.find((l) => l.id === lorebook.id);
    try {
      const saved = await apiSaveLorebook({
        ...lorebook,
        updated_at: new Date().toISOString(),
      });
      this.lorebooks = this.lorebooks.map((l) =>
        l.id === saved.id ? saved : l,
      );
      return saved;
    } catch (err) {
      console.error("Failed to update lorebook:", err);
      if (prev) {
        this.lorebooks = this.lorebooks.map((l) =>
          l.id === prev.id ? prev : l,
        );
      }
      throw err;
    }
  }

  async deleteLorebook(id: string): Promise<void> {
    try {
      await apiDeleteLorebook(id);
      this.lorebooks = this.lorebooks.filter((l) => l.id !== id);
    } catch (err) {
      console.error("Failed to delete lorebook:", err);
      throw err;
    }
  }

  // ── Character-lorebook junction ────────────────────────────────────────

  async getCharacterLorebooks(characterId: string): Promise<Lorebook[]> {
    try {
      return await apiGetCharacterLorebooks(characterId);
    } catch (err) {
      console.error("Failed to load character lorebooks:", err);
      throw err;
    }
  }

  async assignLorebookToCharacter(
    characterId: string,
    lorebookId: string,
    sortOrder: number,
  ): Promise<void> {
    try {
      await apiAssignLorebookToCharacter(characterId, lorebookId, sortOrder);
    } catch (err) {
      console.error("Failed to assign lorebook to character:", err);
      throw err;
    }
  }

  async removeLorebookFromCharacter(
    characterId: string,
    lorebookId: string,
  ): Promise<void> {
    try {
      await apiRemoveLorebookFromCharacter(characterId, lorebookId);
    } catch (err) {
      console.error("Failed to remove lorebook from character:", err);
      throw err;
    }
  }

  // ── Regex scripts ────────────────────────────────────────────────────

  async loadRegexScripts(characterId: string): Promise<void> {
    if (this.regex_scripts.has(characterId)) return; // cached
    try {
      const scripts = await apiGetRegexScripts(characterId);
      this.regex_scripts.set(characterId, scripts);
      // Trigger reactivity by creating new Map
      this.regex_scripts = new Map(this.regex_scripts);
    } catch (err) {
      console.error("Failed to load regex scripts:", err);
      this.regex_scripts.set(characterId, []);
      this.regex_scripts = new Map(this.regex_scripts);
    }
  }

  async saveRegexScript(script: RegexScript): Promise<RegexScript> {
    try {
      const saved = await apiSaveRegexScript(script);
      const charScripts = this.regex_scripts.get(saved.character_id) ?? [];
      const updated = charScripts.map((s) => (s.id === saved.id ? saved : s));
      if (!charScripts.find((s) => s.id === saved.id)) {
        updated.push(saved);
      }
      this.regex_scripts.set(saved.character_id, updated);
      this.regex_scripts = new Map(this.regex_scripts);
      return saved;
    } catch (err) {
      console.error("Failed to save regex script:", err);
      throw err;
    }
  }

  async deleteRegexScript(id: string, characterId: string): Promise<void> {
    try {
      await apiDeleteRegexScript(id);
      const charScripts = this.regex_scripts.get(characterId) ?? [];
      this.regex_scripts.set(
        characterId,
        charScripts.filter((s) => s.id !== id),
      );
      this.regex_scripts = new Map(this.regex_scripts);
    } catch (err) {
      console.error("Failed to delete regex script:", err);
      throw err;
    }
  }

  async testRegexPattern(
    pattern: string,
    replacePattern: string,
    flags: string,
    sampleText: string,
  ): Promise<RegexTestResult> {
    return await apiApplySingleRegex(
      pattern,
      replacePattern,
      flags,
      sampleText,
    );
  }

  // ── Conversation lorebooks ──────────────────────────────────────────

  async loadConversationLorebooks(conversationId: string): Promise<void> {
    try {
      this.conversation_lorebooks =
        await apiGetConversationLorebooks(conversationId);
    } catch (err) {
      console.error("Failed to load conversation lorebooks:", err);
      this.conversation_lorebooks = [];
    }
  }

  async loadCharacterLorebooks(characterId: string): Promise<void> {
    try {
      this.character_lorebooks = await apiGetCharacterLorebooks(characterId);
    } catch (err) {
      console.error("Failed to load character lorebooks:", err);
      this.character_lorebooks = [];
    }
  }

  async toggleConversationLorebook(
    conversationId: string,
    lorebookId: string,
  ): Promise<void> {
    const isAssigned = this.conversation_lorebooks.some(
      (l) => l.id === lorebookId,
    );
    try {
      if (isAssigned) {
        await apiRemoveLorebookFromConversation(conversationId, lorebookId);
        this.conversation_lorebooks = this.conversation_lorebooks.filter(
          (l) => l.id !== lorebookId,
        );
      } else {
        const sortOrder = this.conversation_lorebooks.length;
        await apiAssignLorebookToConversation(
          conversationId,
          lorebookId,
          sortOrder,
        );
        const lorebook = this.lorebooks.find((l) => l.id === lorebookId);
        if (lorebook) {
          this.conversation_lorebooks = [
            ...this.conversation_lorebooks,
            lorebook,
          ];
        }
      }
    } catch (err) {
      console.error("Failed to toggle conversation lorebook:", err);
      throw err;
    }
  }

  // ── Avatar upload ──────────────────────────────────────────────────────

  async uploadAvatar(id: string, sourcePath: string): Promise<string> {
    try {
      return await apiUploadAvatar(id, sourcePath);
    } catch (err) {
      console.error("Failed to upload avatar:", err);
      throw err;
    }
  }

  // ── Card import/export ────────────────────────────────────────────────

  /** Open a file picker for card import, parse the file via backend,
   *  and return the character data for the editor to consume. */
  async importCharacterFromFile(): Promise<CharacterCard> {
    const filePath = await open({
      multiple: false,
      filters: [{ name: "Character Cards", extensions: ["png", "json"] }],
    });

    if (!filePath) {
      throw new Error("cancelled");
    }

    return await apiImportCard(filePath);
  }

  /** Export a character card as a TavernAI V2 PNG file.
   *  Opens a native save dialog and writes the file via backend. */
  async exportCharacter(id: string): Promise<void> {
    const character = this.characters.find((c) => c.id === id);
    if (!character) throw new Error("Character not found");

    const savePath = await save({
      defaultPath: `${character.name}.png`,
      filters: [{ name: "PNG Image", extensions: ["png"] }],
    });

    if (!savePath) return; // User cancelled

    await apiExportCard(id, savePath);
  }

  /** Import a lorebook from a CharacterBook V2 JSON file.
   *  Opens a native file picker, parses + persists via backend, and
   *  adds the saved lorebook to the library. */
  async importLorebookFromFile(): Promise<Lorebook> {
    const filePath = await open({
      multiple: false,
      filters: [{ name: "Lorebook", extensions: ["json"] }],
    });

    if (!filePath) {
      throw new Error("cancelled");
    }

    const saved = await apiImportLorebook(filePath);
    this.lorebooks = [saved, ...this.lorebooks];
    return saved;
  }

  // ── Provider CRUD ──────────────────────────────────────────────────────

  async createProvider(
    data: Omit<Provider, "id" | "created_at" | "updated_at" | "has_api_key"> & {
      id?: string;
      api_key?: string;
    },
  ): Promise<Provider> {
    const provider: Provider = {
      id: data.id ?? crypto.randomUUID(),
      name: data.name,
      provider_type: data.provider_type,
      base_url: data.base_url,
      model_name: data.model_name,
      models: data.models ?? [],
      context_window_size: data.context_window_size,
      default_params: data.default_params,
      has_api_key: false,
      enabled: data.enabled ?? true,
      created_at: new Date().toISOString(),
      updated_at: new Date().toISOString(),
    };
    try {
      const saved = await apiSaveProvider(provider);
      if (data.api_key) {
        try {
          await apiSaveApiKey(saved.id, data.api_key);
          saved.has_api_key = true;
        } catch (err) {
          console.error("Failed to save API key to keyring:", err);
        }
      }
      this.providers = [saved, ...this.providers];
      return saved;
    } catch (err) {
      console.error("Failed to create provider:", err);
      throw err;
    }
  }

  async updateProvider(provider: Provider, apiKey?: string): Promise<Provider> {
    const prev = this.providers.find((p) => p.id === provider.id);
    try {
      const saved = await apiSaveProvider({
        ...provider,
        updated_at: new Date().toISOString(),
      });
      if (apiKey !== undefined) {
        try {
          await apiSaveApiKey(saved.id, apiKey);
          saved.has_api_key = true;
        } catch (err) {
          console.error("Failed to update API key:", err);
        }
      }
      this.providers = this.providers.map((p) =>
        p.id === saved.id ? saved : p,
      );
      return saved;
    } catch (err) {
      console.error("Failed to update provider:", err);
      if (prev) {
        this.providers = this.providers.map((p) =>
          p.id === prev.id ? prev : p,
        );
      }
      throw err;
    }
  }

  async deleteProvider(id: string): Promise<void> {
    try {
      await apiDeleteProvider(id);
      this.providers = this.providers.filter((p) => p.id !== id);
    } catch (err) {
      console.error("Failed to delete provider:", err);
      throw err;
    }
  }

  async updateConversationProvider(
    providerId: string | null,
    modelName: string | null,
  ): Promise<void> {
    if (!this.active_conversation_id) return;
    const conv = this.active_conversation;
    const prevProviderId = conv?.provider_id ?? null;
    const prevModelName = conv?.model_name ?? null;
    // Optimistically update local state
    this.conversations = this.conversations.map((c) =>
      c.id === this.active_conversation_id
        ? {
            ...c,
            provider_id: providerId ?? undefined,
            model_name: modelName ?? undefined,
          }
        : c,
    );
    try {
      await apiUpdateConversationProvider(
        this.active_conversation_id,
        providerId,
        modelName,
      );
    } catch (err) {
      console.error("Failed to persist provider/model switch:", err);
      // Revert on failure
      this.conversations = this.conversations.map((c) =>
        c.id === this.active_conversation_id
          ? {
              ...c,
              provider_id: prevProviderId ?? undefined,
              model_name: prevModelName ?? undefined,
            }
          : c,
      );
    }
  }

  async deleteApiKey(providerId: string): Promise<void> {
    try {
      await apiDeleteApiKey(providerId);
      this.providers = this.providers.map((p) =>
        p.id === providerId ? { ...p, has_api_key: false } : p,
      );
    } catch (err) {
      console.error("Failed to delete API key:", err);
      throw err;
    }
  }

  async checkKeyring(): Promise<void> {
    try {
      this.keyring_available = await apiCheckKeyringAvailable();
    } catch (err) {
      this.keyring_available = false;
      console.error("Failed to check keyring availability:", err);
    }
  }

  // ── Streaming chat actions ───────────────────────────────────────────

  /** Create a streaming Channel handler that processes token/complete/error chunks.
   *  Shared by startChat, regenerate, and editResend to eliminate duplication. */
  private createStreamHandler(
    aiId: string,
    rollback?: { userId: string; attachments: MessageAttachment[] },
  ): Channel<StreamChunk> {
    const onEvent = new Channel<StreamChunk>();
    let accumulated = "";

    onEvent.onmessage = (chunk: StreamChunk) => {
      switch (chunk.event) {
        case "thinking":
          // Reasoning text is deliberately not rendered; just show that it's happening.
          this.patchStreamingMessage(aiId, { is_thinking: true });
          break;
        case "token":
          accumulated += chunk.data.content;
          this.updateStreamingMessage(aiId, accumulated, false, {
            is_thinking: false,
          });
          break;
        case "complete": {
          this.updateStreamingMessage(
            aiId,
            chunk.data.content || accumulated,
            true,
            {
              is_thinking: false,
            },
          );
          // Update metadata with stop reason
          const stopReason: StopReason = (
            VALID_STOP_REASONS as readonly string[]
          ).includes(chunk.data.stopReason)
            ? (chunk.data.stopReason as StopReason)
            : "end";
          this.messages = this.messages.map((m) =>
            m.id === aiId
              ? {
                  ...m,
                  metadata: {
                    ...m.metadata,
                    stop_reason: stopReason,
                    thinking: chunk.data.thinking ?? m.metadata?.thinking,
                  },
                }
              : m,
          );
          // Update context budget
          this.updateContextBudget({
            tokensUsed: chunk.data.tokensUsed,
            tokensLimit: chunk.data.tokensLimit,
            truncatedCount: chunk.data.truncatedCount,
            lorebookDetails: chunk.data.lorebookDetails,
            memory: chunk.data.memory ?? undefined,
          });
          // Update lorebook details from complete event
          if (chunk.data.lorebookDetails) {
            this.lorebook_details = chunk.data.lorebookDetails;
          }
          // The backend persists the streamed assistant message itself
          // (placeholder + incremental flushes), so no frontend save here.
          const completedMsg = this.messages.find((m) => m.id === aiId);
          if (completedMsg) {
            this.updateConversationPreview(
              completedMsg.conversation_id,
              completedMsg.content,
            );
          }
          break;
        }
        case "error":
          this.messages = this.messages.map((m) =>
            m.id === aiId
              ? {
                  ...m,
                  content: chunk.data.error,
                  is_streaming: false,
                  metadata: {
                    ...m.metadata,
                    stop_reason: "error" as const,
                    error_type: chunk.data.errorType,
                  },
                }
              : m,
          );
          this.is_generating = false;
          // These refusals are emitted before the backend saves anything, so
          // the optimistic user message was never written. Drop it (and its
          // copied files) rather than leave a ghost the next reload erases.
          // Streaming-phase errors arrive after the save and keep the turn.
          const refusedBeforeSave =
            chunk.data.errorType === "vision_unsupported" ||
            chunk.data.errorType === "no_provider_configured" ||
            chunk.data.errorType === "no_api_key";
          if (refusedBeforeSave && rollback) {
            this.messages = this.messages.filter(
              (m) => m.id !== rollback.userId,
            );
            for (const attachment of rollback.attachments) {
              apiDeleteAttachment(attachment.path).catch((error) =>
                console.warn("deleteAttachment failed:", error),
              );
            }
          }
          break;
      }
    };

    return onEvent;
  }

  /** Set error content on a streaming AI placeholder and stop generating. */
  private setStreamingError(aiId: string, errorContent: string) {
    this.messages = this.messages.map((m) =>
      m.id === aiId
        ? {
            ...m,
            content: errorContent,
            is_streaming: false,
            metadata: {
              ...m.metadata,
              stop_reason: "error" as const,
              error_type: "provider_error",
            },
          }
        : m,
    );
    this.is_generating = false;
  }

  /** Send a user message and stream an AI response via Tauri Channel. */
  async startChat(
    content: string,
    attachments: MessageAttachment[] = [],
  ): Promise<void> {
    if (!this.active_conversation_id) return;
    const conv = this.active_conversation;
    if (!conv) return;

    // Check provider is configured
    if (!conv.provider_id) {
      const errMsg: Message = {
        id: crypto.randomUUID(),
        conversation_id: this.active_conversation_id,
        role: "assistant",
        content:
          "No provider configured. Select a provider and model from the header.",
        sort_order: (this.messages.at(-1)?.sort_order ?? -1) + 1,
        timestamp: new Date().toISOString(),
        is_streaming: false,
        branch_id: this.active_branch_id,
        metadata: {
          stop_reason: "error",
          error_type: "no_provider_configured",
        },
      };
      this.appendMessage(errMsg);
      return;
    }

    const now = new Date().toISOString();
    const baseSortOrder = (this.messages.at(-1)?.sort_order ?? -1) + 1;

    // Parse steering instructions from the input
    const parsed = parseSteering(content);
    const hasSteering = parsed.steering.length > 0;
    // An image-only turn is a real user message even with no text.
    const hasContent = parsed.content.length > 0 || attachments.length > 0;

    let userMsgId: string;
    let userSortOrder: number;
    let aiSortOrder: number;

    if (hasSteering && hasContent) {
      // User message + system message (inserted by backend) + AI response
      userSortOrder = baseSortOrder;
      aiSortOrder = baseSortOrder + 2;
    } else if (hasSteering) {
      // Steer-only: system message (inserted by backend) + AI response
      // No user message is created; sort_order N is for the system msg
      userSortOrder = baseSortOrder;
      aiSortOrder = baseSortOrder + 1;
    } else {
      // Normal: user message + AI response
      userSortOrder = baseSortOrder;
      aiSortOrder = baseSortOrder + 1;
    }

    // Create user message (skip if steer-only with no in-character text)
    userMsgId = crypto.randomUUID();
    if (hasContent) {
      const userMsg: Message = {
        id: userMsgId,
        conversation_id: this.active_conversation_id,
        role: "user",
        content: parsed.content,
        sort_order: userSortOrder,
        timestamp: now,
        branch_id: this.active_branch_id,
        ...(hasSteering ? { steering: parsed.steering } : {}),
        ...(attachments.length > 0 ? { attachments } : {}),
      };
      this.appendMessage(userMsg);
    }

    // Create AI placeholder
    const aiId = crypto.randomUUID();
    const aiMsg: Message = {
      id: aiId,
      conversation_id: this.active_conversation_id,
      role: "assistant",
      content: "",
      sort_order: aiSortOrder,
      timestamp: now,
      is_streaming: true,
      branch_id: this.active_branch_id,
      metadata: {
        model: conv.model_name,
      },
    };
    this.appendMessage(aiMsg);
    this.is_generating = true;

    const onEvent = this.createStreamHandler(
      aiId,
      attachments.length > 0 ? { userId: userMsgId, attachments } : undefined,
    );

    try {
      await apiStartChat(
        this.active_conversation_id,
        parsed.content,
        hasContent ? userMsgId : crypto.randomUUID(),
        userSortOrder,
        aiId,
        onEvent,
        this.active_branch_id,
        hasSteering ? parsed.steering : undefined,
        attachments,
      );
    } catch (err) {
      console.error("startChat invoke failed:", err);
      const errorContent =
        err instanceof Error
          ? err.message
          : typeof err === "string"
            ? err
            : "Failed to start generation.";
      this.setStreamingError(aiId, errorContent);
    }
  }

  /** Stop the active AI generation. */
  async stopGeneration(): Promise<void> {
    try {
      await apiStopGeneration();
    } catch (err) {
      console.error("stopGeneration failed:", err);
    }
  }

  /** Regenerate the last AI response. */
  async regenerate(): Promise<void> {
    if (!this.active_conversation_id) return;

    // Remove the last AI message from local state
    const lastAiIdx = this.messages.findLastIndex(
      (m) => m.role === "assistant" && m.metadata?.stop_reason !== "error",
    );
    if (lastAiIdx === -1) return;

    this.messages = this.messages.filter((_, i) => i !== lastAiIdx);

    // Create AI placeholder
    const aiId = crypto.randomUUID();
    const nextSortOrder = (this.messages.at(-1)?.sort_order ?? -1) + 1;
    const aiMsg: Message = {
      id: aiId,
      conversation_id: this.active_conversation_id,
      role: "assistant",
      content: "",
      sort_order: nextSortOrder,
      timestamp: new Date().toISOString(),
      is_streaming: true,
      branch_id: this.active_branch_id,
      metadata: { model: this.active_conversation?.model_name },
    };
    this.appendMessage(aiMsg);
    this.is_generating = true;

    const onEvent = this.createStreamHandler(aiId);

    try {
      const newBranchId = await apiRegenerate(
        this.active_conversation_id,
        aiId,
        onEvent,
        this.active_branch_id,
      );
      // Backend may fork a new branch (preserving the old response) and return
      // its id. Switch the active branch so the placeholder lands on the right
      // branch; the local view already matches the new branch's fork-point view,
      // so no message reload is needed (avoids racing in-flight stream tokens).
      if (newBranchId) {
        this.active_branch_id = newBranchId;
        this.messages = this.messages.map((m) =>
          m.id === aiId ? { ...m, branch_id: newBranchId } : m,
        );
        await this.loadBranchesForConversation(this.active_conversation_id);
      }
    } catch (err) {
      console.error("regenerate failed:", err);
      const errorContent =
        err instanceof Error
          ? err.message
          : typeof err === "string"
            ? err
            : "Regeneration failed.";
      this.setStreamingError(aiId, errorContent);
    }
  }

  /** Edit a message and resend from that point. */
  async editResend(messageId: string, newContent: string): Promise<void> {
    if (!this.active_conversation_id) return;

    // Find the message and update its content locally
    const msg = this.messages.find((m) => m.id === messageId);
    if (!msg) return;

    // Save state for rollback on failure
    const prevMessages = [...this.messages];

    // Update content locally
    this.messages = this.messages.map((m) =>
      m.id === messageId ? { ...m, content: newContent } : m,
    );

    // Remove all subsequent messages
    this.messages = this.messages.filter((m) => m.sort_order <= msg.sort_order);

    // Create AI placeholder
    const aiId = crypto.randomUUID();
    const nextSortOrder = msg.sort_order + 1;
    const aiMsg: Message = {
      id: aiId,
      conversation_id: this.active_conversation_id,
      role: "assistant",
      content: "",
      sort_order: nextSortOrder,
      timestamp: new Date().toISOString(),
      is_streaming: true,
      branch_id: this.active_branch_id,
      metadata: { model: this.active_conversation?.model_name },
    };
    this.appendMessage(aiMsg);
    this.is_generating = true;

    const onEvent = this.createStreamHandler(aiId);

    try {
      await apiEditAndResend(
        messageId,
        newContent,
        this.active_conversation_id,
        aiId,
        onEvent,
        this.active_branch_id,
      );
    } catch (err) {
      console.error("editResend failed:", err);
      // Rollback to previous state (removes AI placeholder too)
      this.messages = prevMessages;
      this.is_generating = false;
      throw err;
    }
  }
}

export const app = new AppState();
