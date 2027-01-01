//! Platform-specific pieces: where app data lives, how the database worker
//! comes up, and how files the user picked in a dialog are opened.
//!
//! Desktop resolves every path up front through [`dirs`]. Android cannot:
//! its paths come from Tauri's Kotlin path plugin, which has to be driven
//! from the Android main looper, so a lookup made from the thread that runs
//! the Tauri `setup` hook would deadlock. There the lookup and the database
//! start move to a helper thread, and the pending [`DbWorker`] makes callers
//! wait for it. Android's file pickers also return `content://` URIs rather
//! than paths; [`UserFile`] hides that difference from the commands.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::OnceLock;

#[cfg(target_os = "android")]
use anyhow::Context;
use anyhow::{anyhow, Result};
#[cfg(target_os = "android")]
use tauri::Manager;

use crate::db::DbWorker;

/// Bundle identifier, kept in sync with `tauri.conf.json > identifier`.
pub const IDENTIFIER: &str = "com.revelry.desktop";

#[derive(Debug, Clone)]
pub struct AppPaths {
    /// Database and avatars — everything the user would miss.
    pub data_dir: PathBuf,
    /// Regenerable downloads: the models.dev catalog.
    pub cache_dir: PathBuf,
    /// Downloaded local embedding models, one directory per model key.
    pub embedding_models_dir: PathBuf,
}

impl AppPaths {
    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("revelry.db")
    }

    pub fn catalog_cache_path(&self) -> PathBuf {
        self.cache_dir.join("models-dev-catalog.json")
    }

    pub fn embedding_model_dir(&self, model_key: &str) -> PathBuf {
        self.embedding_models_dir.join(model_key)
    }
}

static PATHS: OnceLock<AppPaths> = OnceLock::new();

/// The paths resolved at startup. Until [`init`] has run they are unknown.
pub fn get() -> Result<&'static AppPaths> {
    PATHS
        .get()
        .ok_or_else(|| anyhow!("app paths are not resolved yet"))
}

/// A file the user picked through the dialog plugin. Desktop hands back
/// paths; Android's document picker hands back `content://` URIs, which only
/// the fs plugin can open (through the Android ContentResolver).
#[derive(Clone, Debug)]
pub enum UserFile {
    Path(PathBuf),
    ContentUri(String),
}

impl UserFile {
    pub fn parse(location: &str) -> Self {
        if location.starts_with("content://") {
            Self::ContentUri(location.to_string())
        } else {
            Self::Path(PathBuf::from(location))
        }
    }

    /// Lowercased extension without the dot, when the name carries one.
    pub fn extension(&self) -> Option<String> {
        let name = match self {
            Self::Path(path) => path.file_name()?.to_str()?.to_string(),
            Self::ContentUri(uri) => percent_decode(
                uri.split(['?', '#'])
                    .next()
                    .and_then(|without_query| without_query.rsplit('/').next())
                    .unwrap_or_default(),
            ),
        };
        let (_, extension) = name.rsplit_once('.')?;
        (!extension.is_empty()
            && extension.len() <= 5
            && extension.chars().all(|c| c.is_ascii_alphanumeric()))
        .then(|| extension.to_ascii_lowercase())
    }

    /// The file's name as shown to the user, when the location carries one.
    pub fn display_name(&self) -> Option<String> {
        let name = match self {
            Self::Path(path) => path.file_name()?.to_str()?,
            Self::ContentUri(uri) => &percent_decode(
                uri.split(['?', '#'])
                    .next()
                    .and_then(|without_query| without_query.rsplit('/').next())
                    .unwrap_or_default(),
            ),
        };
        (!name.is_empty()).then(|| name.to_string())
    }

    pub fn read(&self, handle: &tauri::AppHandle) -> Result<Vec<u8>> {
        match self {
            Self::Path(path) => Ok(std::fs::read(path)?),
            Self::ContentUri(_) => {
                let mut file = open_content_uri(handle, self, |opts| {
                    opts.read(true);
                })?;
                let mut bytes = Vec::new();
                file.read_to_end(&mut bytes)?;
                Ok(bytes)
            }
        }
    }

    pub fn write(&self, handle: &tauri::AppHandle, bytes: &[u8]) -> Result<()> {
        match self {
            Self::Path(path) => std::fs::write(path, bytes).map_err(Into::into),
            Self::ContentUri(_) => {
                let mut file = open_content_uri(handle, self, |opts| {
                    opts.read(false);
                    opts.write(true);
                    opts.create(true);
                    opts.truncate(true);
                })?;
                file.write_all(bytes)?;
                Ok(())
            }
        }
    }
}

fn open_content_uri(
    handle: &tauri::AppHandle,
    file: &UserFile,
    configure: impl FnOnce(&mut tauri_plugin_fs::OpenOptions),
) -> Result<std::fs::File> {
    use tauri_plugin_fs::FsExt;

    let UserFile::ContentUri(uri) = file else {
        anyhow::bail!("not a content URI");
    };
    let uri = tauri::Url::parse(uri)?;
    let mut opts = tauri_plugin_fs::OpenOptions::new();
    configure(&mut opts);
    Ok(handle
        .fs()
        .open(tauri_plugin_fs::FilePath::Url(uri), opts)?)
}

/// Minimal percent-decoding for the display name a document provider encodes
/// into the last segment of a `content://` URI.
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(byte) = u8::from_str_radix(&input[i + 1..i + 3], 16) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Resolves the app paths and starts the database on `db`, then runs
/// `on_ready` — on the calling thread on desktop, on a helper thread on
/// Android. A failed start is reported through `db` instead of panicking,
/// so the frontend can show the "Unable to load data" screen.
pub fn init(handle: &tauri::AppHandle, db: DbWorker, on_ready: impl FnOnce() + Send + 'static) {
    #[cfg(not(target_os = "android"))]
    {
        let _ = handle;
        start(resolve(), db);
        on_ready();
    }

    #[cfg(target_os = "android")]
    {
        let handle = handle.clone();
        std::thread::Builder::new()
            .name("revelry-startup".into())
            .spawn(move || {
                if let Err(error) = init_tls_verifier() {
                    tracing::error!(%error, "TLS verifier initialization failed; every HTTPS request will fail");
                }
                start(resolve(&handle), db);
                on_ready();
            })
            .expect("failed to spawn the startup thread");
    }
}

/// reqwest verifies TLS with the OS trust store. On Android that verifier
/// calls a Kotlin component (`org.rustls:rustls-platform-verifier`, wired up
/// in `gen/android/app/build.gradle.kts`) through the JVM, so it needs the
/// VM, application context and class loader tao registered before `setup`
/// ran — the first handshake would panic otherwise. The context tao hands
/// out is the `Application`, whose own class belongs to the boot loader, so
/// the verifier takes the loader from `Context#getClassLoader` rather than
/// from the object's class.
#[cfg(target_os = "android")]
fn init_tls_verifier() -> Result<()> {
    use jni::objects::JObject;

    let android = ndk_context::android_context();
    // SAFETY: tao's `onCreate` initialised ndk-context with this process's
    // JavaVM and application context before Tauri ran `setup`.
    let vm = unsafe { jni::JavaVM::from_raw(android.vm() as *mut _) };
    vm.attach_current_thread(|env| -> Result<(), anyhow::Error> {
        let context = unsafe { JObject::from_raw(env, android.context() as jni::sys::jobject) };
        rustls_platform_verifier::android::init_with_env(env, context)?;
        Ok(())
    })?;
    Ok(())
}

fn start(outcome: Result<AppPaths>, db: DbWorker) {
    let outcome = outcome.and_then(|paths| {
        PATHS
            .set(paths.clone())
            .map_err(|_| anyhow!("app paths were already initialized"))?;
        DbWorker::start(paths.db_path()).map_err(anyhow::Error::msg)
    });
    match outcome {
        Ok(worker) => db.bind(Ok(worker)),
        Err(error) => {
            tracing::error!(%error, "startup failed");
            db.bind(Err(error.to_string()));
        }
    }
}

#[cfg(not(target_os = "android"))]
fn resolve() -> Result<AppPaths> {
    let base_data = dirs::data_dir()
        .ok_or_else(|| anyhow!("could not determine the platform data directory"))?;
    let base_cache = dirs::cache_dir()
        .or_else(dirs::data_dir)
        .ok_or_else(|| anyhow!("could not determine the platform cache directory"))?;
    Ok(AppPaths {
        data_dir: base_data.join(IDENTIFIER),
        cache_dir: base_cache.join(IDENTIFIER),
        embedding_models_dir: base_cache.join("revelry").join("embeddings"),
    })
}

/// Must not run on the Android main thread: the path plugin answers through
/// the main looper, which a blocking caller would be holding up.
#[cfg(target_os = "android")]
fn resolve(handle: &tauri::AppHandle) -> Result<AppPaths> {
    let data_dir = handle
        .path()
        .app_data_dir()
        .context("resolving the app data directory")?;
    let cache_dir = handle
        .path()
        .app_cache_dir()
        .context("resolving the app cache directory")?;
    Ok(AppPaths {
        data_dir,
        embedding_models_dir: cache_dir.join("embeddings"),
        cache_dir,
    })
}

#[cfg(test)]
mod tests {
    use super::UserFile;

    #[test]
    fn extension_comes_from_the_name_or_the_decoded_uri_segment() {
        assert_eq!(
            UserFile::parse("/tmp/Mira.PNG").extension().as_deref(),
            Some("png")
        );
        assert_eq!(
            UserFile::parse(
                "content://com.android.externalstorage.documents/document/primary%3ADownload%2FMira.png"
            )
            .extension()
            .as_deref(),
            Some("png")
        );
        assert_eq!(
            UserFile::parse("content://x/doc/card.json?name=card.json")
                .extension()
                .as_deref(),
            Some("json")
        );
        // Opaque download-provider ids carry no name at all.
        assert_eq!(
            UserFile::parse(
                "content://com.android.providers.downloads.documents/document/msf%3A1234"
            )
            .extension(),
            None
        );
    }
}
