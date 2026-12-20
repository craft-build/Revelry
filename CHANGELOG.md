# Changelog

All notable changes to **Revelry** are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Android tablet builds. `bun run android:apk` and `bun run android:aab` package
  the arm64 build through the checked-in `src-tauri/gen/android` project
  (`bun run android:init` regenerates it). The Android activity pads the webview
  for the system bars, display cutouts and the soft keyboard, and the back
  gesture walks the webview history. On Android, app paths come from Tauri's
  path plugin, API keys live in an Android Keystore-backed store, HTTPS is
  verified against the Android trust store through the matching Kotlin
  verifier component, and card and avatar import/export read and write the
  `content://` URIs the system pickers return. Release APKs and AABs are signed
  from a gitignored `keystore.properties` that `scripts/android-keystore.sh`
  creates, so the artifact installs instead of failing with "App not installed".
  Below the `lg` breakpoint the conversation sidebar and the Generation panel
  become drawers with a scrim, hover-only controls also show on touch devices,
  and the composer's Enter key inserts a newline on soft keyboards.

## [0.4.0]

### Added

- Per-conversation reasoning level. The Generation panel gets a Thinking
  select (off, adaptive, low, medium, high, xhigh, or max); each turn resolves
  the conversation's choice → the model's default → off, then clamps to the
  efforts the model actually advertises so a request never fails over an
  unsupported level. Streaming replies show a "Thinking…" indicator and
  finished messages carry a "Reasoned · N tokens" badge; reasoning text is
  streamed and counted but never persisted or rendered. Character generation,
  story summaries, and memory consolidation keep sending `off`.
- Reasoning capability is reported per model. Anthropic and oMLX listings
  carry it natively; OpenAI, Z.AI, Synthetic, and known compatible hosts
  (OpenRouter, DeepSeek, Groq, xAI, Mistral, Perplexity) get it from the
  models.dev catalog, fetched once a day and cached on disk, with saved
  entries enriched in place. Ollama, llama.cpp, and oMLX have no catalog
  entries, so the provider editor exposes a per-model Reasoning control.
- Consolidated character memory. A per-character memory merges the rolling
  summaries of every conversation with that character. It regenerates in the
  background once story summaries refresh (at least two eligible chats, and
  ten minutes since the last automatic run) or on demand via "Reflect now",
  and is viewable and editable in a new dialog from the Library and the chat
  header. It respects "start fresh" and forgotten-memory cutoffs, is injected
  after the story summary within an eight percent budget, works without
  embeddings, and is gated by the cross-conversation memory toggle — which
  no longer requires embeddings to be configured.
- Local embedding models run on Animist's tract backend: `bge-small-en-v1.5`
  (default) and `all-MiniLM-L6-v2`, pinned to exact revisions, downloaded
  once on first use into the platform cache directory and loaded offline
  afterwards. Metal on Apple Silicon, CPU elsewhere. Asymmetric queries carry
  their instruction while documents are embedded bare.
- Lorebook activation eval set (12 entries, 16 scenes, two deliberate
  recursion chains) with an offline test pinning the keyword leg and an
  opt-in run against the local model — on bge-small the fixture scores
  F1 0.97 at the 0.60 default threshold (precision 0.94, recall 1.00).

### Changed

- Replaced rig with Animist for inference, model discovery, and remote
  embedding protocols, and moved local ONNX embeddings onto Animist's tract
  backend (fastembed is gone). Revelry builds against Animist 0.10, which
  requires Rust 1.95 or later. Provider creation offers OpenAI, Anthropic,
  Ollama, Synthetic, llama.cpp, oMLX, Z.AI Coding Plan, and custom
  OpenAI-compatible endpoints; legacy provider records and keychain entries
  remain intact, but unsupported inference types must be replaced with a
  supported provider or custom endpoint. See `docs/animist-migration.md`.
- Local embedding model keys now include the Animist release and weights
  revision (`local:animist-0.10/bge-small-en-v1.5@5c38ec7`), so vectors from
  the previous runtime are dropped and the index rebuilds once on first use
  instead of silently mixing embedding spaces. The retired nomic model is no
  longer selectable.
- System messages (including at-depth lore, steering, and post-history
  instructions) retain their roles and positions on OpenAI-compatible APIs.
  Anthropic explicitly retains the privileged-preamble fallback because its
  API cannot represent at-depth instructions.
- Chat, character generation, and background summaries share one Animist
  streaming path: a bounded event channel is drained concurrently with the
  HTTP exchange, partial text is kept when a provider errors or the stream is
  cancelled, truncated streams are reported as failures rather than
  completions, and output-limit stops map to the existing `length` metadata.
  Tauri event names and payloads are unchanged apart from the new `thinking`
  chunk and reasoning-token info on `complete`.
- Hybrid conversation search fuses lexical and semantic hits with
  reciprocal-rank fusion instead of appending semantic results after the FTS
  list, and ranks conversations rather than messages in the semantic leg.
  Each result keeps its own rank and match type.
- Bumped dependencies in both layers — rusqlite 0.43, rusqlite_migration 2.9,
  jiff 1.1, keyring 4.2, Tauri CLI 2.13, Svelte 5.61, Vite 8.4, bits-ui 2.24.

### Fixed

- The persona switcher caps its list and scrolls instead of growing
  off-screen, so every persona is reachable with a large library.
- Schema migration tests compile again after the rusqlite bump.

## [0.3.0]

### Added

- Opt-in embeddings: remote provider sources or local fastembed models,
  semantic lorebook activation with per-entry thresholds, rolling story
  summaries with semantic recall of out-of-window messages, and a
  Settings page with connection test and background index rebuilds.
- Hybrid conversation search — FTS5 plus an optional semantic toggle in
  the sidebar.
- Cross-conversation character memory (off by default): characters
  recall moments from other conversations with them, with controls to
  forget/restore a character's cross-chat memories, exclude a single
  chat via "start fresh", toggle memory mid-chat from the chat header,
  and a "Carry over memories?" prompt when starting a new chat.

### Changed

- UI migrated to design v2 "Night fox" — palette rebuilt from the fox
  app icon (night surfaces, fox-blue accent, tail accents), translucent
  header/sidebar, floating composer with persona + model chips and a
  mini context meter, and name-hashed avatar tints.
- Chat bubble backgrounds now derive from the selected code theme so
  markdown prose colors always render with the theme's designed
  contrast (user bubbles keep a subtle accent tint).
- Upgraded rig 0.42 to 0.44, porting the AI layer to the rewritten
  client/streaming API. IPC wire formats unchanged.
- Regenerated all app icons from the squircle logo; system prompt now
  includes formatting instructions.

### Fixed

- OpenAI providers stream through Chat Completions again — rig 0.44's
  completion path silently switched them to the Responses API, which
  rejected the penalty params presets always set and broke chat-only
  proxies and non-Responses models.
- Cross-conversation echoes now inject on a new conversation's first
  turn, reserve recall budget, and appear in the MemoryInfo badge;
  semantic activation previews gate by secondary keys and no longer
  panic on keyless entries.
- Editing a provider no longer clears its API key status — saved
  providers re-report keyring state, so chat kept working after an
  edit-save without waiting for a restart.
- Forgotten-memory indicators update reactively (plain Maps held in
  $state were never deeply proxied), and the generation panel extends
  to the full chat height.

## [0.2.1]

### Changed

- Split the backend AI module (previously a single large file) into focused
  submodules for chat, character generation, provider client building, and
  utilities. No behavior change.

### Fixed

- Chat now sends the conversation's selected model to the LLM instead of the
  provider's default model. Previously the per-conversation model override was
  ignored at the streaming boundary, so the wrong model was used on every send,
  regenerate, and edit-and-resend (most visible on Ollama via `ollama ps`).
- macOS release build no longer fails on a missing signing identity. Code
  signing env/secrets were removed from the release workflow; the app now
  builds as an ad-hoc/unsigned bundle.

## [0.2.0]

### Added

- Dismissable avatar lightbox for enlarged character/persona images.

### Changed

- UI redesign around the new logo colorspace.

### Fixed

- Closed several unwired/incomplete gaps across chat, lorebook, and prompt
  assembly.

## [0.1.0] - Initial Release

The first functional build of Revelry — an AI roleplay desktop app built on
Tauri v2, SvelteKit 2 + Svelte 5, and a Rust backend.

### Added

#### App shell & navigation

- Application shell with conversation sidebar and conversation list.
- F9 keyboard shortcut to toggle the sidebar.
- Welcome landing page with suggested characters.

#### Chat

- Active conversation view with AI streaming, auto-scroll, and live token
  counting.
- Message input with auto-growing textarea, token estimate, and context budget
  bar.
- Chat streaming across all 15 supported LLM provider types.
- Message regeneration, edit-and-resend, conversation forking, and branch
  navigation.
- Full-text message search (FTS5) and conversation search.
- Animated thinking indicator during streaming.

#### Characters

- Character editor (create / edit / import) with avatar upload.
- Character import/export (PNG + JSON card formats).
- Lorebook assignment and regex script attachment per character.
- AI-powered character generation with provider selection and streaming preview.
- Search/filter in the character library.

#### Personas

- Persona editor (create / edit) with avatar upload.
- Persona switcher in the chat header.
- Persona template compression (tiered) with budget-aware truncation.

#### Lorebooks

- Lorebook editor (create / edit) with entry management and keyword testing.
- JSON import for CharacterBook V2 format.
- Lorebook keyword matching and budget-aware context injection (before-char,
  after-char, at-depth positions; recursive activation).

#### Providers

- Provider management (CRUD) with API key storage in the OS keychain
  (Keychain / GNOME Keyring / Credential Manager).
- Auto-detection of available models from provider APIs.
- Generation parameter presets (CRUD).

#### Regex scripts

- Regex script CRUD with test/validate and live application to AI output.

#### Prompt engine

- Prompt assembly with persona compression and budget-aware history truncation.

#### Settings & theming

- Light and dark themes with flash-prevention and persistence.
- Syntax highlighting theme selection (Shiki) for code blocks.
- Key-value app settings persistence.

#### Backend

- Layered Rust backend: Tauri commands, domain types, services, async
  `DbWorker` actor (SQLite + rusqlite + migrations), AI service
  (`rig-core`), tokenization (`tiktoken-rs`), and OS keyring secrets.
- Cancellation support for chat and character generation streams.
- Typed `AppError` propagated to the frontend.

### Known limitations

- Markdown rendering is partial (naive asterisk-to-italic only; no full parser).
- Vault mode is not yet implemented.

[Unreleased]: https://github.com/craft-build/Revelry/compare/v0.4.0...HEAD
[0.4.0]: https://github.com/craft-build/Revelry/releases/tag/v0.4.0
[0.3.0]: https://github.com/craft-build/Revelry/releases/tag/v0.3.0
[0.2.1]: https://github.com/craft-build/Revelry/releases/tag/v0.2.1
[0.2.0]: https://github.com/craft-build/Revelry/releases/tag/v0.2.0
[0.1.0]: https://github.com/craft-build/Revelry/releases/tag/v0.1.0
