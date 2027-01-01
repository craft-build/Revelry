use super::catalog::{self, reported_thinking};
use super::providers::build_provider;
use super::AiService;
use crate::domain::provider::{ProviderConfig, ProviderModelEntry, ProviderType};
use crate::domain::thinking::ModelThinking;
use animist::catalog::Catalog;
use animist::provider::ModelInfo;

impl AiService {
    /// Lists a provider's models with the models.dev catalog merged in, which
    /// is where OpenAI, Z.AI, and known compatible hosts get their reasoning
    /// capability (Anthropic and oMLX report their own). Loads the catalog on
    /// first use; the user is waiting on this button anyway.
    pub async fn list_provider_models(
        provider_type: &ProviderType,
        base_url: Option<&str>,
        api_key: &str,
    ) -> Result<Vec<ProviderModelEntry>, String> {
        let catalog = catalog::shared().await;
        let provider = build_provider(provider_type, base_url, api_key, Some(catalog.as_ref()))?;
        let models = provider.list_models().await.map_err(|e| e.to_string())?;
        Ok(Self::model_list_to_entries(models))
    }

    /// Fills in reasoning and vision capability for saved entries that predate
    /// the catalog, without touching anything the user or a listing already set.
    /// Non-blocking: skips enrichment when the catalog hasn't loaded yet.
    pub fn enrich_capabilities(providers: &mut [ProviderConfig]) {
        let Some(catalog) = catalog::loaded() else {
            return;
        };
        Self::enrich_capabilities_from(providers, &catalog);
    }

    /// Catalog-backed enrichment with an explicit catalog: only entries with
    /// no claim at all are touched, and only when the catalog reports something.
    pub fn enrich_capabilities_from(providers: &mut [ProviderConfig], catalog: &Catalog) {
        for provider in providers.iter_mut() {
            for entry in provider.models.iter_mut() {
                if entry.thinking.is_none() {
                    entry.thinking = catalog::model_thinking(
                        catalog,
                        &provider.provider_type,
                        provider.base_url.as_deref(),
                        &entry.name,
                    );
                }
                if entry.vision.is_none() {
                    entry.vision = catalog::model_vision(
                        catalog,
                        &provider.provider_type,
                        provider.base_url.as_deref(),
                        &entry.name,
                    );
                }
            }
        }
    }

    /// Reasoning capability for one saved model: the entry's own claim first,
    /// then models.dev for models saved before it was consulted.
    pub async fn model_capability(
        provider: &ProviderConfig,
        model_name: &str,
    ) -> Option<ModelThinking> {
        if let Some(thinking) = provider
            .models
            .iter()
            .find(|m| m.name == model_name)
            .and_then(|m| m.thinking.clone())
        {
            return Some(thinking);
        }
        let catalog = catalog::shared().await;
        catalog::model_thinking(
            catalog.as_ref(),
            &provider.provider_type,
            provider.base_url.as_deref(),
            model_name,
        )
    }

    /// Whether one saved model accepts image inputs: the entry's own claim
    /// first, then models.dev for models saved before it was consulted.
    /// Unknown reads as `false` so the composer gates attaching rather than
    /// letting the provider reject the request.
    pub async fn model_vision(provider: &ProviderConfig, model_name: &str) -> bool {
        if let Some(vision) = provider
            .models
            .iter()
            .find(|m| m.name == model_name)
            .and_then(|m| m.vision)
        {
            return vision;
        }
        let catalog = catalog::shared().await;
        catalog::model_vision(
            catalog.as_ref(),
            &provider.provider_type,
            provider.base_url.as_deref(),
            model_name,
        )
        .unwrap_or(false)
    }

    fn model_list_to_entries(models: Vec<ModelInfo>) -> Vec<ProviderModelEntry> {
        let mut entries: Vec<_> = models
            .into_iter()
            .filter_map(|model| {
                // The first ID is canonical; aliases are not separate models.
                model.ids.into_iter().next().map(|name| ProviderModelEntry {
                    name,
                    context_window_size: model.config.context_window.map(i64::from),
                    enabled: true,
                    // Listings already merge the models.dev slice, so a plain
                    // `false` here is a claim worth keeping over a stale cache.
                    thinking: reported_thinking(&model.features.thinking),
                    vision: Some(model.features.vision),
                })
            })
            .collect();
        entries.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then(a.name.cmp(&b.name))
        });
        entries.dedup_by(|a, b| a.name == b.name);
        entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::thinking::ThinkingLevel;
    use animist::provider::Thinking;

    #[test]
    fn model_entries_keep_context_and_canonical_ids_and_deduplicate() {
        let make = |ids: &[&str]| ModelInfo {
            ids: ids.iter().map(|id| id.to_string()).collect(),
            config: animist::provider::Config {
                context_window: Some(200000),
                ..Default::default()
            },
            ..Default::default()
        };
        let entries = AiService::model_list_to_entries(vec![
            make(&["zeta"]),
            make(&["Alpha", "alias"]),
            make(&["zeta"]),
            make(&[]),
        ]);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "Alpha");
        assert_eq!(entries[1].name, "zeta");
        assert!(entries
            .iter()
            .all(|e| e.enabled && e.context_window_size == Some(200000)));
        assert!(entries.iter().all(|e| e.thinking.is_none()));
        assert!(
            entries.iter().all(|e| e.vision == Some(false)),
            "a listing without the vision flag is an explicit no"
        );
    }

    #[test]
    fn model_entries_carry_reported_thinking_and_drop_minimal() {
        let make = |thinking: Thinking| ModelInfo {
            ids: vec!["m".into()],
            features: animist::provider::Features {
                thinking,
                ..Default::default()
            },
            ..Default::default()
        };
        let reported = Thinking::builder()
            .supported(true)
            .required(false)
            .efforts(vec![
                animist::provider::Effort::Minimal,
                animist::provider::Effort::Low,
                animist::provider::Effort::High,
            ])
            .build();
        let entries = AiService::model_list_to_entries(vec![make(reported)]);
        let thinking = entries[0]
            .thinking
            .as_ref()
            .expect("reported capability kept");
        assert!(thinking.supported && !thinking.required);
        assert_eq!(
            thinking.efforts,
            vec![ThinkingLevel::Low, ThinkingLevel::High]
        );
        assert_eq!(thinking.default, ThinkingLevel::Off);

        let vision = ModelInfo {
            ids: vec!["m".into()],
            features: animist::provider::Features {
                vision: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let entries = AiService::model_list_to_entries(vec![vision]);
        assert_eq!(entries[0].vision, Some(true), "reported vision is kept");
    }

    #[test]
    fn enrichment_fills_only_unclaimed_entries_from_the_right_catalog_slice() {
        let catalog = animist::catalog::Catalog::from_slice(
            br#"{"openai":{"id":"openai","name":"OpenAI","models":{
                "gpt-x":{"name":"X","reasoning":true,"reasoning_options":[{"type":"effort","values":["high"]}],"modalities":{"input":["text","image"]}},
                "gpt-plain":{"name":"P"}}},
                "ollama":{"id":"ollama","name":"Ollama","models":{
                "gpt-x":{"name":"X","reasoning":true,"reasoning_options":[{"type":"effort","values":["low"]}]}}}}"#,
        )
        .expect("catalog parses");

        let entry = |name: &str, thinking: Option<ModelThinking>| ProviderModelEntry {
            name: name.into(),
            context_window_size: None,
            enabled: true,
            thinking,
            vision: None,
        };
        let mut openai = ProviderConfig::new("OpenAI".into(), ProviderType::OpenAI);
        openai.models = vec![
            entry("gpt-x", None), // never set → filled
            entry("gpt-plain", Some(ModelThinking::manual(ThinkingLevel::Low))), // user claim → kept
            entry("gpt-other", None), // unknown to the catalog → untouched
        ];
        let mut ollama = ProviderConfig::new("Local".into(), ProviderType::Ollama);
        ollama.models = vec![entry("gpt-x", None)];
        let mut providers = vec![openai, ollama];
        // A user's "no vision" claim must survive enrichment.
        providers[0].models[0].vision = Some(false);

        AiService::enrich_capabilities_from(&mut providers, &catalog);

        let openai = &providers[0];
        assert_eq!(
            openai.models[0]
                .thinking
                .as_ref()
                .map(|t| t.efforts.clone()),
            Some(vec![ThinkingLevel::High])
        );
        assert_eq!(
            openai.models[1].thinking.as_ref().map(|t| t.default),
            Some(ThinkingLevel::Low)
        );
        assert!(openai.models[2].thinking.is_none());
        // Ollama has no models.dev provider key, so the catalog never fills it.
        assert!(providers[1].models[0].thinking.is_none());

        assert_eq!(
            openai.models[0].vision,
            Some(false),
            "a user claim is never overwritten"
        );
        assert_eq!(
            openai.models[1].vision,
            Some(false),
            "a known model without an image modality reads as no vision"
        );
        assert!(
            openai.models[2].vision.is_none(),
            "unknown model stays unknown"
        );
        assert!(providers[1].models[0].vision.is_none());
    }
}
