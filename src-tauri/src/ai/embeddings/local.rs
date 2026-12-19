//! Local embedding models: pinned ONNX + tokenizer artifacts downloaded from
//! Hugging Face on first use and served in-process by Animist's tract backend
//! (Metal on Apple Silicon, CPU elsewhere). Every property of a `LocalModel`
//! is compile-time pinned so vectors produced under one key stay comparable.

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use animist::provider::tract::{Pooling, Tract, TractConfig, TractModelConfig, TractRuntime};
use animist::provider::{EmbeddingModel, EmbeddingProvider};

/// The Animist release local vectors are tied to; bump with the `animist`
/// dependency so a runtime upgrade rebuilds the index once.
pub const ANIMIST_BACKEND_VERSION: &str = "0.10";

/// Where registry models download from unless a caller overrides it (tests).
pub const DEFAULT_BASE_URL: &str = "https://huggingface.co";

/// ONNX graph inside a registry repo; emits the encoder's raw
/// `last_hidden_state` — Animist pools in Rust.
const ONNX_FILE: &str = "onnx/model.onnx";
/// Hugging Face tokenizer inside a registry repo.
const TOKENIZER_FILE: &str = "tokenizer.json";

/// One selectable local model. Keys are stable config strings stored in
/// `EmbeddingConfig::Local`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalModel {
    /// Configuration value, e.g. "bge-small-en-v1.5".
    pub key: &'static str,
    /// Hugging Face repo holding the weights.
    pub repo: &'static str,
    /// Pinned commit revision.
    pub revision: &'static str,
    pub onnx_file: &'static str,
    pub tokenizer_file: &'static str,
    pub dimensions: usize,
    pub max_sequence_length: u32,
    pub pooling: Pooling,
    /// Instruction prefixed to *query-side* text for asymmetric models
    /// (documents are embedded bare). Omitting it silently degrades recall.
    pub query_instruction: Option<&'static str>,
    /// Settings copy.
    pub label: &'static str,
}

pub const BGE_SMALL: LocalModel = LocalModel {
    key: "bge-small-en-v1.5",
    repo: "BAAI/bge-small-en-v1.5",
    revision: "5c38ec7c405ec4b44b94cc5a9bb96e735b38267a",
    onnx_file: ONNX_FILE,
    tokenizer_file: TOKENIZER_FILE,
    dimensions: 384,
    max_sequence_length: 512,
    pooling: Pooling::Cls,
    query_instruction: Some("Represent this sentence for searching relevant passages: "),
    label: "BGE small EN v1.5 · 384 dims · ~130 MB",
};

pub const MINILM: LocalModel = LocalModel {
    key: "all-minilm-l6-v2",
    repo: "sentence-transformers/all-MiniLM-L6-v2",
    revision: "1110a243fdf4706b3f48f1d95db1a4f5529b4d41",
    onnx_file: ONNX_FILE,
    tokenizer_file: TOKENIZER_FILE,
    dimensions: 384,
    max_sequence_length: 256,
    pooling: Pooling::Mean,
    query_instruction: None,
    label: "MiniLM L6 v2 · 384 dims · ~90 MB",
};

/// Models offered in Settings, default first.
pub static LOCAL_MODELS: &[LocalModel] = &[BGE_SMALL, MINILM];

pub fn local_model_from_key(key: &str) -> Option<&'static LocalModel> {
    LOCAL_MODELS.iter().find(|model| model.key == key)
}

/// `dirs::cache_dir()/revelry/embeddings/<key>/` — where a model's artifacts live.
pub fn model_cache_dir(model: &LocalModel) -> Result<PathBuf, String> {
    let base = dirs::cache_dir()
        .ok_or_else(|| "Could not determine the platform cache directory".to_string())?;
    Ok(base.join("revelry").join("embeddings").join(model.key))
}

/// Resolved artifact paths for a model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalArtifacts {
    pub onnx: PathBuf,
    pub tokenizer: PathBuf,
}

/// Returns the artifact paths when both files are already cached; otherwise
/// downloads each from `{base_url}/{repo}/resolve/{revision}/{file}`,
/// streaming to `<file>.part` and renaming once complete.
pub async fn ensure_downloaded(
    model: &LocalModel,
    cache_dir: &Path,
    base_url: &str,
) -> Result<LocalArtifacts, String> {
    let artifacts = LocalArtifacts {
        onnx: cache_dir.join(model.onnx_file),
        tokenizer: cache_dir.join(model.tokenizer_file),
    };
    if artifacts.onnx.is_file() && artifacts.tokenizer.is_file() {
        return Ok(artifacts);
    }

    let base = base_url.trim_end_matches('/');
    download_file(
        &format!(
            "{base}/{}/resolve/{}/{}",
            model.repo, model.revision, model.onnx_file
        ),
        &artifacts.onnx,
    )
    .await?;
    download_file(
        &format!(
            "{base}/{}/resolve/{}/{}",
            model.repo, model.revision, model.tokenizer_file
        ),
        &artifacts.tokenizer,
    )
    .await?;
    Ok(artifacts)
}

/// Streams one URL to `destination` via a sibling `.part` file that is only
/// renamed into place once the transfer completes. File I/O runs on a
/// blocking task fed by a bounded channel, so the async runtime never
/// blocks on disk.
async fn download_file(url: &str, destination: &Path) -> Result<(), String> {
    let client = animist::reqwest::Client::builder()
        .user_agent(format!("revelry/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;
    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?;

    let part = part_of(destination);
    let (chunks_tx, mut chunks_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(4);
    let writer_part = part.clone();
    let writer = tokio::task::spawn_blocking(move || -> Result<(), String> {
        if let Some(parent) = writer_part.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("could not create {}: {e}", parent.display()))?;
        }
        let mut file = std::fs::File::create(&writer_part)
            .map_err(|e| format!("could not create {}: {e}", writer_part.display()))?;
        while let Some(chunk) = chunks_rx.blocking_recv() {
            std::io::Write::write_all(&mut file, &chunk).map_err(|e| e.to_string())?;
        }
        Ok(())
    });
    let mut response = response;
    let failure = loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                // A send error means the writer died (disk full, etc.);
                // its error is reported after the join below.
                if chunks_tx.send(chunk.to_vec()).await.is_err() {
                    break None;
                }
            }
            Ok(None) => break None,
            Err(e) => break Some(e.to_string()),
        }
    };

    if let Some(error) = failure {
        drop(chunks_tx);
        let _ = writer.await;
        let _ = std::fs::remove_file(&part);
        return Err(error);
    }
    drop(chunks_tx);
    if let Err(e) = writer
        .await
        .unwrap_or(Err("download write task failed".into()))
    {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    let destination = destination.to_path_buf();
    tokio::task::spawn_blocking(move || std::fs::rename(&part, destination))
        .await
        .map_err(|e| format!("download rename task failed: {e}"))?
        .map_err(|e| e.to_string())
}

/// `path` with a `.part` suffix appended.
fn part_of(path: &Path) -> PathBuf {
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    PathBuf::from(part)
}

/// Binds Animist's tract provider to the downloaded artifacts. The worker
/// thread and ONNX session start on first `embed`, so this is cheap to
/// construct.
pub fn build_tract_embedder(
    model: &LocalModel,
    artifacts: &LocalArtifacts,
) -> Result<(EmbeddingProvider, EmbeddingModel), String> {
    let max_sequence_length = NonZeroU32::new(model.max_sequence_length)
        .ok_or_else(|| format!("{} has a zero max sequence length", model.key))?;
    let expected_dimensions = u32::try_from(model.dimensions)
        .ok()
        .and_then(NonZeroU32::new);
    let config = TractConfig::builder()
        .models(BTreeMap::from([(
            model.key.to_string(),
            TractModelConfig::builder()
                .onnx(artifacts.onnx.clone())
                .tokenizer(artifacts.tokenizer.clone())
                .max_sequence_length(max_sequence_length)
                .pooling(model.pooling)
                .normalize(true)
                .build(),
        )]))
        .runtime(TractRuntime::Auto)
        .build();
    let embedding_model = EmbeddingModel::builder()
        .id(model.key)
        .provider("tract")
        .maybe_expected_dimensions(expected_dimensions)
        .build();
    Ok((EmbeddingProvider::new(Tract::new(config)), embedding_model))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_model_from_key_resolves_both_registry_entries() {
        assert_eq!(
            local_model_from_key("bge-small-en-v1.5").map(|m| m.key),
            Some("bge-small-en-v1.5")
        );
        assert_eq!(
            local_model_from_key("all-minilm-l6-v2").map(|m| m.key),
            Some("all-minilm-l6-v2")
        );
        assert_eq!(local_model_from_key("nomic-embed-text-v1.5"), None);
        assert_eq!(local_model_from_key(""), None);
    }

    #[test]
    fn registry_defaults_to_bge_and_pins_every_field() {
        assert_eq!(
            LOCAL_MODELS[0].key, "bge-small-en-v1.5",
            "bge is the default"
        );
        for model in LOCAL_MODELS {
            assert!(model.revision.len() >= 7 && !model.revision.contains('@'));
            assert!(model.onnx_file.ends_with(".onnx"));
            assert!(model.label.contains(&model.dimensions.to_string()));
            assert!(model.dimensions > 0 && model.max_sequence_length > 0);
        }
        assert!(BGE_SMALL.query_instruction.is_some());
        assert!(MINILM.query_instruction.is_none());
    }

    #[tokio::test]
    async fn ensure_downloaded_fetches_from_the_base_url_via_part_and_rename() {
        let onnx = b"onnx-bytes".to_vec();
        let tokenizer = b"{'tokenizer': true}".to_vec();
        let (base_url, requests) =
            crate::ai::test_http::files_server(vec![(200, onnx.clone()), (200, tokenizer.clone())])
                .await;

        let cache = tempfile_dir();
        let artifacts = ensure_downloaded(&BGE_SMALL, &cache, &base_url)
            .await
            .unwrap();

        assert_eq!(std::fs::read(&artifacts.onnx).unwrap(), onnx);
        assert_eq!(std::fs::read(&artifacts.tokenizer).unwrap(), tokenizer);
        assert!(!part_of(&artifacts.onnx).exists());

        let requests = requests.await.unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests[0].starts_with(&format!(
            "GET /BAAI/bge-small-en-v1.5/resolve/{}/onnx/model.onnx ",
            BGE_SMALL.revision
        )));
        assert!(requests[1].starts_with(&format!(
            "GET /BAAI/bge-small-en-v1.5/resolve/{}/tokenizer.json ",
            BGE_SMALL.revision
        )));
        assert!(requests[0].contains("user-agent: revelry/"));
    }

    #[tokio::test]
    async fn ensure_downloaded_is_a_cache_hit_without_http() {
        let cache = tempfile_dir();
        std::fs::create_dir_all(cache.join("onnx")).unwrap();
        std::fs::write(cache.join("onnx/model.onnx"), b"cached").unwrap();
        std::fs::write(cache.join("tokenizer.json"), b"cached").unwrap();

        // A base URL nothing listens on: any request would fail the test.
        let artifacts = ensure_downloaded(&BGE_SMALL, &cache, "http://127.0.0.1:9")
            .await
            .unwrap();
        assert_eq!(std::fs::read(&artifacts.onnx).unwrap(), b"cached");
    }

    #[tokio::test]
    async fn ensure_downloaded_leaves_no_partial_file_on_failure() {
        let cache = tempfile_dir();
        let onnx = cache.join("onnx/model.onnx");

        // HTTP error: nothing is written at all.
        let (base_url, _requests) =
            crate::ai::test_http::files_server(vec![(404, b"missing".to_vec())]).await;
        let error = ensure_downloaded(&MINILM, &cache, &base_url)
            .await
            .expect_err("404 must error");
        assert!(!error.is_empty());
        assert!(!onnx.exists() && !part_of(&onnx).exists());

        // Truncated transfer: the in-progress `.part` file is removed.
        let (base_url, _requests) =
            crate::ai::test_http::files_server_short(b"half-an-onnx".to_vec()).await;
        assert!(ensure_downloaded(&MINILM, &cache, &base_url).await.is_err());
        assert!(!onnx.exists() && !part_of(&onnx).exists());
    }

    fn tempfile_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "revelry-local-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
