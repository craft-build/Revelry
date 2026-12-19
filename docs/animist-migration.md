# Animist migration

Revelry requires Animist `0.10` with its `tract` and `tract-metal` features
enabled. Rust 1.95 or later is required. Animist is the only inference
dependency — rig and the earlier local ONNX runtime are gone.

## Providers

| Provider type            | Inference and model discovery    | Remote embeddings                                          |
| ------------------------ | -------------------------------- | ---------------------------------------------------------- |
| OpenAI                   | Animist OpenAI, Chat Completions | Animist OpenAI embedding protocol + Revelry HTTP transport |
| Anthropic                | Animist Messages                 | Not supported                                              |
| Ollama                   | Animist `/v1` compatibility API  | Animist Ollama                                             |
| Synthetic                | Animist Synthetic                | Animist Synthetic                                          |
| llama.cpp                | Animist llama.cpp                | Animist llama.cpp                                          |
| oMLX                     | Animist oMLX                     | Animist oMLX                                               |
| Z.AI Coding Plan         | Animist Z.AI Coding Plan         | Not supported                                              |
| Custom OpenAI-compatible | Animist OpenAI, Chat Completions | Animist OpenAI embedding protocol + Revelry HTTP transport |

Custom endpoints must implement the selected OpenAI protocol; compatibility is
not guaranteed merely because the endpoint accepts some OpenAI-shaped requests.
The OpenAI client sends `max_completion_tokens`, not the older `max_tokens`.
If a gateway needs provider-specific behavior, use its native Animist provider.

Z.AI Coding Plan is not the pay-as-you-go endpoint. Check subscription
eligibility for Revelry. Without catalog metadata its model list is empty;
enter model IDs manually and mark reasoning-capable models on their entry so
the reasoning level can be applied (see below).

Animist's optional Bedrock integration is not enabled: Revelry's existing
provider configuration supports keychain API keys, not AWS credential chains,
regions, or inference profiles.

## Saved configurations

Legacy provider enum values remain readable in SQLite and IPC. Upgrading does
not delete, relabel, disable, or rewrite providers, model lists, conversations,
or keychain entries. Unsupported inference providers remain editable/deletable
in Settings, carry a warning in the editor, and are excluded from inference
selectors. Existing conversations using one receive an actionable error.
Create a supported provider and select it for the conversation to resume.

Legacy OpenAI-shaped embedding endpoints (Groq, Together, xAI, Perplexity,
HuggingFace, DeepSeek, OpenRouter) still use the generic embedding protocol
where the server actually supports embeddings. Gemini, Cohere, and Azure OpenAI
embedding configurations are retained but no longer run; select a supported
embedding provider instead. Azure's deployment/authentication scheme is not
treated as generic OpenAI compatibility.

Ollama roots saved as `http://localhost:11434` are normalized at runtime to
`http://localhost:11434/v1`. Already-versioned URLs are not doubled. No database
migration is needed.

llama.cpp and oMLX allow optional API keys. Keys, when configured, still live
only in the OS keychain and are read on blocking workers. Ollama remains
unauthenticated.

## Local embeddings and indexes

In-process local inference runs on Animist's tract backend: the model
registry in `src-tauri/src/ai/embeddings/local.rs` pins two ONNX encoders —
`bge-small-en-v1.5` (default, 384 dims, CLS pooling, query instruction) and
`all-minilm-l6-v2` (384 dims, mean pooling) — each at an exact Hugging Face
commit revision. Weights and `tokenizer.json` download once on first use
(streamed to a `.part` file, then renamed) into
`<cache dir>/revelry/embeddings/<model key>/`; later runs load offline.
`TractRuntime::Auto` picks Metal on Apple Silicon and CPU elsewhere, and the
loaded session is cached for the process lifetime. Queries from asymmetric
models carry their query instruction; documents are embedded bare.

Local model keys embed the Animist release and the pinned weights revision
(`local:animist-0.10/bge-small-en-v1.5@5c38ec7`). Vectors from the previous local runtime (`local:<model>` keys) are therefore
stale after the upgrade and the index rebuilds once; the retired nomic model
is no longer selectable.

Changing provider type or embedding model changes the embedding-space key and
requires rebuilding the index. Do not reuse vectors across different spaces,
even if their dimensions match. Remote embedding responses are validated by
Animist, including indices, dimensions, missing vectors, and finite values.

## Prompt compatibility

Prompt assembly uses application-owned `PromptMessage` values instead of
provider-library types. With Animist 0.10, Revelry maps each message directly
to its user, assistant, or system role without changing its position. The
separate system preamble remains separate and unchanged.

OpenAI Chat Completions and the compatible adapters (Synthetic, Ollama,
llama.cpp, oMLX, Z.AI Coding Plan, and custom endpoints) send at-depth lore,
steering, and post-history instructions as system messages at their assembled
positions. Actual model/chat-template support remains server-dependent; an
endpoint that rejects interleaved system messages returns an error rather than
silently relocating them or presenting them as user/assistant dialogue.

Anthropic Messages cannot represent system messages within dialogue. Revelry
explicitly sets Animist's `SystemMessagePolicy::MoveToPreamble` for Anthropic
requests only. This retains the prior behavior: history instructions are
appended to the privileged preamble in order, but their exact depth is lost.
They are never demoted to user dialogue. Other providers keep Animist's default
`Reject` policy for unsupported placement.

No saved lorebook depths or conversation records need migration. Depth settings
that were retained during the 0.5.0 migration now take effect on compatible APIs.

## Streaming and IPC

Chat, character generation, and background story summaries use one shared
Animist streaming path. A bounded event channel is consumed concurrently with
the HTTP exchange. Queued text is drained even on provider errors; truncated
streams are failures, not successful completions. Cancellation drops the
exchange, retains partial chat text, and runs post-stream maintenance once.
Final chat output still passes through regex scripts and persistence, and
reported output usage is used when available.

The Tauri event names and payload fields are unchanged. Animist output-limit
stops map to the existing `length` metadata value.

## Reasoning level

Animist 0.10 validates `RequestOptions.thinking` against the model's reported
capability (`ModelInfo.features.thinking`) and rejects unsupported efforts,
`off` on required-thinking models, and budgets on budget-less providers.
Revelry owns that `ModelInfo`: `stream_completion` builds it from the
`ProviderModelEntry.thinking` capability instead of Animist's default, which
reads every model as "no reasoning".

Capability comes from three places. Anthropic (`/v1/models`) and oMLX (status
extension) report it in their own listings, and `list_provider_models` keeps
it on the entry. For OpenAI, Z.AI, Synthetic, and compatible endpoints on a
known host (OpenRouter, DeepSeek, Groq, xAI, Mistral, Perplexity), it comes
from the **models.dev catalog** — the same source Craft uses. `ai/catalog.rs`
fetches it once a day (20s budget), caches the normalized document under the
platform cache dir (`com.revelry.desktop/models-dev-catalog.json`), serves a
stale copy when the refresh fails, and degrades to an empty catalog offline.
`build_provider` hands each Animist provider its catalog slice, which Animist
merges into `list_models()` by exact model ID. Z.AI has no model listing of its
own — its list _is_ the catalog slice. models.dev has no entries for Ollama,
llama.cpp, or oMLX, so local models stay manual: the user sets reasoning per
model in the provider editor (default efforts low/medium/high, which every
provider accepts). Unknown compatible hosts are deliberately left alone so
the default level sends no `reasoning_effort` field a proxy might reject.

Entries saved before the catalog was consulted are enriched in place:
`get_providers(wait_for_catalog)` and `AiService::model_capability` fill in
`thinking` from the catalog without overwriting anything the user or a
listing set. Hydration never waits on the catalog; `lib.rs` warms it at
startup, and the Generation panel re-reads providers on mount with a bounded
wait.

The request level resolves per turn in `commands/chat.rs`: conversation
override → model default → `off`, then clamped by `domain::thinking::resolve_thinking_level`
so a turn never fails over an unsupported effort. The clamp is mirrored in
`src/lib/utils/thinking.ts` so the Generation panel can show the level that
will actually be sent. Reasoning text is streamed as `thinking` chunks for an
activity indicator, counted with tiktoken, and reported on `complete` as
`thinking: { level, reasoningTokens, note }`; it is never persisted in the
message. Character generation, story summaries, and memory consolidation send
`off` explicitly.

Automated tests use local HTTP fixtures, not paid inference. Live provider
accounts, subscription eligibility, local model downloads, and packaged desktop
behavior require separate smoke tests.
