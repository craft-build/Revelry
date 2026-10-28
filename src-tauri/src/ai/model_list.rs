use super::providers::build_provider;
use super::AiService;
use crate::domain::provider::{ProviderModelEntry, ProviderType};
use animist::provider::ModelInfo;

impl AiService {
    pub async fn list_provider_models(
        provider_type: &ProviderType,
        base_url: Option<&str>,
        api_key: &str,
    ) -> Result<Vec<ProviderModelEntry>, String> {
        let provider = build_provider(provider_type, base_url, api_key)?;
        let models = provider.list_models().await.map_err(|e| e.to_string())?;
        Ok(Self::model_list_to_entries(models))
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
    }
}
