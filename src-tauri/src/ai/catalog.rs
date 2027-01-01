//! models.dev catalog: per-model reasoning capability and limits for
//! providers whose own listing doesn't report them (OpenAI, Z.AI, and
//! compatible endpoints on known hosts). Mirrors Craft's loader — a fresh
//! disk cache is served as is, a stale one is refreshed, a failed refresh
//! keeps the stale copy, and a cold start with no network yields an empty
//! catalog rather than an error.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use animist::catalog::{Catalog, ProviderCatalog};
use tokio::sync::OnceCell;

use crate::domain::provider::ProviderType;
use crate::domain::thinking::ModelThinking;

/// How long a cached catalog is served without a refresh.
const CACHE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
/// How long a refresh fetch may take before the cached copy stands.
const FETCH_BUDGET: Duration = Duration::from_secs(20);

static CATALOG: OnceCell<Arc<Catalog>> = OnceCell::const_new();

/// The session's catalog, loaded on first use. Never fails: with no cache
/// and no network it is empty, which leaves every model as "reasoning unknown"
/// (today's behaviour).
pub async fn shared() -> Arc<Catalog> {
    CATALOG.get_or_init(load).await.clone()
}

/// The catalog if it has already loaded; never blocks.
pub fn loaded() -> Option<Arc<Catalog>> {
    CATALOG.get().cloned()
}

/// models.dev provider id for a Revelry provider type, when models.dev has one.
///
/// Local runtimes (Ollama, llama.cpp, oMLX) have no models.dev entry: oMLX
/// reports capability itself and the others rely on the user's per-model
/// setting. Compatible endpoints are only enriched when the host is a known
/// models.dev provider — an unknown host keeps "reasoning unknown" so the
/// default level sends nothing rather than a field the proxy may reject.
pub fn provider_key(kind: &ProviderType, base_url: Option<&str>) -> Option<&'static str> {
    match kind {
        ProviderType::OpenAI => Some("openai"),
        ProviderType::Anthropic => Some("anthropic"),
        ProviderType::Synthetic => Some("synthetic"),
        ProviderType::ZaiCodingPlan => Some("zai-coding-plan"),
        ProviderType::CustomOpenAICompatible => base_url.and_then(host_key),
        _ => None,
    }
}

fn host_key(base_url: &str) -> Option<&'static str> {
    let host = base_url.split("://").nth(1)?.split(['/', ':']).next()?;
    match host {
        "api.openai.com" => Some("openai"),
        "api.anthropic.com" => Some("anthropic"),
        "api.z.ai" => Some("zai-coding-plan"),
        "api.synthetic.new" => Some("synthetic"),
        "openrouter.ai" => Some("openrouter"),
        "api.deepseek.com" => Some("deepseek"),
        "api.groq.com" => Some("groq"),
        "api.x.ai" => Some("xai"),
        "api.mistral.ai" => Some("mistral"),
        "api.perplexity.ai" => Some("perplexity"),
        _ => None,
    }
}

/// The catalog slice Animist merges into a provider's model listing.
pub fn provider_catalog(
    catalog: &Catalog,
    kind: &ProviderType,
    base_url: Option<&str>,
) -> Option<ProviderCatalog> {
    provider_key(kind, base_url)
        .and_then(|key| catalog.provider(key))
        .cloned()
}

/// Capability models.dev reports for one model, or `None` when it says
/// nothing (unknown or non-reasoning — both mean "off by default").
pub fn model_thinking(
    catalog: &Catalog,
    kind: &ProviderType,
    base_url: Option<&str>,
    model_id: &str,
) -> Option<ModelThinking> {
    let key = provider_key(kind, base_url)?;
    let entry = catalog.model(key, model_id)?;
    reported_thinking(&entry.info.features.thinking)
}

/// Whether models.dev says a model accepts image inputs, or `None` when the
/// catalog has no entry for it.
pub fn model_vision(
    catalog: &Catalog,
    kind: &ProviderType,
    base_url: Option<&str>,
    model_id: &str,
) -> Option<bool> {
    let key = provider_key(kind, base_url)?;
    catalog.model(key, model_id).map(|m| m.info.features.vision)
}

/// Keeps a listing's reasoning capability only when it says something.
/// `minimal` and Animist's `adaptive` effort have no domain counterpart.
pub(crate) fn reported_thinking(thinking: &animist::provider::Thinking) -> Option<ModelThinking> {
    if !thinking.supported && !thinking.required && thinking.efforts.is_empty() {
        return None;
    }
    Some(ModelThinking {
        supported: thinking.supported,
        required: thinking.required,
        efforts: thinking
            .efforts
            .iter()
            .filter_map(super::providers::effort_to_level)
            .collect(),
        default: crate::domain::thinking::ThinkingLevel::Off,
    })
}

async fn load() -> Arc<Catalog> {
    let Some(path) = cache_path() else {
        return Arc::new(Catalog::default());
    };
    if fresh(&path).await {
        if let Ok(bytes) = tokio::fs::read(&path).await {
            if let Ok(catalog) = serde_json::from_slice::<Catalog>(&bytes) {
                return Arc::new(catalog);
            }
        }
    }
    let fetched = tokio::time::timeout(FETCH_BUDGET, fetch()).await;
    match fetched {
        Ok(Ok(catalog)) => {
            save(&path, &catalog).await;
            Arc::new(catalog)
        }
        Ok(Err(error)) => {
            tracing::warn!(%error, "models.dev refresh failed; serving the stale cache");
            stale(&path).await
        }
        Err(_) => {
            tracing::warn!("models.dev refresh timed out; serving the stale cache");
            stale(&path).await
        }
    }
}

async fn fetch() -> Result<Catalog, String> {
    let client = reqwest::Client::builder()
        .build()
        .map_err(|e| format!("HTTP client unavailable: {e}"))?;
    Catalog::fetch(&client).await.map_err(|e| e.to_string())
}

/// Persist a fetched catalog. An empty parse is never cached: it would
/// poison the next session against a working refresh.
async fn save(path: &Path, catalog: &Catalog) {
    if catalog.providers.is_empty() {
        return;
    }
    if let Some(parent) = path.parent() {
        if let Err(error) = tokio::fs::create_dir_all(parent).await {
            tracing::warn!(%error, "creating the models.dev catalog directory failed");
            return;
        }
    }
    if let Ok(bytes) = serde_json::to_vec(catalog) {
        if let Err(error) = tokio::fs::write(path, &bytes).await {
            tracing::warn!(%error, "saving the models.dev catalog failed");
        }
    }
}

/// Serve the stale cache after a failed refresh, or an empty catalog when
/// there is nothing to fall back to.
async fn stale(path: &Path) -> Arc<Catalog> {
    tokio::fs::read(path)
        .await
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Catalog>(&bytes).ok())
        .map(Arc::new)
        .unwrap_or_else(|| Arc::new(Catalog::default()))
}

async fn fresh(path: &Path) -> bool {
    tokio::fs::metadata(path)
        .await
        .ok()
        .and_then(|meta| meta.modified().ok())
        .and_then(|at| at.elapsed().ok())
        .is_some_and(|age| age < CACHE_TTL)
}

fn cache_path() -> Option<PathBuf> {
    crate::platform::get()
        .ok()
        .map(|paths| paths.catalog_cache_path())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::thinking::ThinkingLevel;

    #[test]
    fn provider_keys_follow_models_dev_ids() {
        assert_eq!(provider_key(&ProviderType::OpenAI, None), Some("openai"));
        assert_eq!(
            provider_key(&ProviderType::Anthropic, None),
            Some("anthropic")
        );
        assert_eq!(
            provider_key(&ProviderType::ZaiCodingPlan, None),
            Some("zai-coding-plan")
        );
        assert_eq!(
            provider_key(&ProviderType::Synthetic, None),
            Some("synthetic")
        );
        // No models.dev entries exist for local runtimes.
        assert_eq!(provider_key(&ProviderType::Ollama, None), None);
        assert_eq!(provider_key(&ProviderType::LlamaCpp, None), None);
        assert_eq!(provider_key(&ProviderType::Omlx, None), None);
    }

    #[test]
    fn compatible_endpoints_map_by_known_host_only() {
        assert_eq!(
            provider_key(
                &ProviderType::CustomOpenAICompatible,
                Some("https://openrouter.ai/api/v1")
            ),
            Some("openrouter")
        );
        assert_eq!(
            provider_key(
                &ProviderType::CustomOpenAICompatible,
                Some("http://localhost:1234/v1")
            ),
            None
        );
        assert_eq!(
            provider_key(&ProviderType::CustomOpenAICompatible, None),
            None
        );
        assert_eq!(
            provider_key(
                &ProviderType::CustomOpenAICompatible,
                Some("https://api.z.ai/api/coding/paas/v4")
            ),
            Some("zai-coding-plan")
        );
    }

    #[test]
    fn reported_thinking_keeps_only_meaningful_claims() {
        use animist::provider::{Effort, Thinking};
        let unknown = Thinking::default();
        assert!(reported_thinking(&unknown).is_none());

        let reported = Thinking::builder()
            .supported(true)
            .required(false)
            .efforts(vec![Effort::Minimal, Effort::Low, Effort::High])
            .build();
        let kept = reported_thinking(&reported).expect("reported capability kept");
        assert!(kept.supported && !kept.required);
        assert_eq!(kept.efforts, vec![ThinkingLevel::Low, ThinkingLevel::High]);
        assert_eq!(kept.default, ThinkingLevel::Off);
    }

    #[test]
    fn model_lookup_uses_provider_key_and_exact_id() {
        let catalog = Catalog::from_slice(
            br#"{"openai":{"id":"openai","name":"OpenAI","models":{"gpt-x":{"name":"GPT X","reasoning":true,"reasoning_options":[{"type":"effort","values":["low","high"]}],"limit":{"output":100}}}}}"#,
        )
        .expect("catalog parses");
        let thinking =
            model_thinking(&catalog, &ProviderType::OpenAI, None, "gpt-x").expect("known model");
        assert_eq!(
            thinking.efforts,
            vec![ThinkingLevel::Low, ThinkingLevel::High]
        );
        assert!(model_thinking(&catalog, &ProviderType::OpenAI, None, "other").is_none());
        assert!(model_thinking(&catalog, &ProviderType::Ollama, None, "gpt-x").is_none());
    }
}
