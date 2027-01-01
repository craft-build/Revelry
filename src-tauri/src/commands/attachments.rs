use std::path::{Path, PathBuf};

use tauri::AppHandle;
use uuid::Uuid;

use crate::domain::conversation::Attachment;
use crate::error::AppError;
use crate::platform;

/// Pickable image formats: file extension → IANA media type.
const ATTACHMENT_EXTENSIONS: &[(&str, &str)] = &[
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("webp", "image/webp"),
    ("gif", "image/gif"),
];

/// Hard cap on one attachment. Images are sent inline (base64), so a large
/// file costs both the upload and the whole prompt budget on every turn.
const MAX_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;

/// Directory under the app data dir holding attachment files. Served to the
/// frontend by the asset protocol (`$APPDATA/**` is already in scope).
pub fn attachments_dir() -> Result<PathBuf, AppError> {
    Ok(platform::get()?.data_dir.join("attachments"))
}

/// Copies a user-chosen image into the app data dir and returns its metadata.
/// The source is read through [`platform::UserFile`] so Android `content://`
/// URIs work the same as desktop paths.
#[tauri::command]
pub async fn upload_attachment(
    app: AppHandle,
    source_path: String,
) -> Result<Attachment, AppError> {
    let file = platform::UserFile::parse(&source_path);
    let filename = file.display_name();
    let ext_from_name = file.extension();
    // Reading is synchronous (and on Android a blocking resolver IPC); keep it
    // off the async runtime like the write below.
    let data = tauri::async_runtime::spawn_blocking(move || file.read(&app))
        .await
        .map_err(|e| AppError::other(format!("Reading the attachment failed: {e}")))?
        .map_err(|e| AppError::other(format!("Could not read {source_path}: {e}")))?;

    // Desktop paths carry their format in the extension; content URIs may
    // not, so there the bytes decide (PNG only, like character-card import).
    let ext = match ext_from_name {
        Some(ext) if ATTACHMENT_EXTENSIONS.iter().any(|(e, _)| *e == ext) => ext,
        _ => {
            if data.starts_with(b"\x89PNG\r\n\x1a\n") {
                "png".to_string()
            } else {
                let supported = ATTACHMENT_EXTENSIONS
                    .iter()
                    .map(|(e, _)| format!(".{e}"))
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(AppError::Validation(format!(
                    "Unsupported image format. Supported: {supported}"
                )));
            }
        }
    };

    if data.len() > MAX_ATTACHMENT_BYTES {
        return Err(AppError::Validation(format!(
            "Image is too large ({} MB). The limit is {} MB.",
            data.len() / (1024 * 1024),
            MAX_ATTACHMENT_BYTES / (1024 * 1024),
        )));
    }

    let (_, media_type) = ATTACHMENT_EXTENSIONS
        .iter()
        .find(|(e, _)| *e == ext)
        .expect("extension was validated above");
    let id = Uuid::new_v4().to_string();
    let path = attachments_dir()?.join(format!("{id}.{ext}"));

    // Copying a multi-megabyte file is blocking work; keep it off the runtime.
    tauri::async_runtime::spawn_blocking({
        let path = path.clone();
        let data = data.clone();
        move || -> Result<(), std::io::Error> {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&path, data)
        }
    })
    .await
    .map_err(|e| AppError::other(format!("Writing the attachment failed: {e}")))??;

    Ok(Attachment {
        id,
        path: path.to_string_lossy().into_owned(),
        media_type: media_type.to_string(),
        filename,
    })
}

/// Removes an attachment file. Only paths inside the attachments directory
/// are accepted, so a crafted path can't delete arbitrary user files.
#[tauri::command]
pub async fn delete_attachment(path: String) -> Result<(), AppError> {
    let target = PathBuf::from(&path);
    if !is_inside(&target, &attachments_dir()?) {
        return Err(AppError::PathTraversal(target));
    }
    tauri::async_runtime::spawn_blocking(move || remove_if_exists(&target))
        .await
        .map_err(|e| AppError::other(format!("Deleting the attachment failed: {e}")))??;
    Ok(())
}

/// Best-effort cleanup used after a message or conversation is deleted.
/// Never fails: a stray file is harmless compared to failing the delete.
pub fn remove_attachments(paths: Vec<String>) {
    if paths.is_empty() {
        return;
    }
    tauri::async_runtime::spawn_blocking(move || {
        for path in &paths {
            if let Err(error) = remove_if_exists(Path::new(path)) {
                tracing::warn!(%path, %error, "could not remove attachment");
            }
        }
    });
}

fn remove_if_exists(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Lexical containment: the path must sit under `dir` with no `..` segment.
/// `..` is rejected outright rather than resolved, so a renderer-supplied
/// `…/attachments/../../revelry.db` can never escape.
fn is_inside(path: &Path, dir: &Path) -> bool {
    if path
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    path.strip_prefix(dir)
        .is_ok_and(|rest| !rest.as_os_str().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delete_scope_is_the_attachments_dir_only() {
        let dir = Path::new("/data/attachments");
        assert!(is_inside(&dir.join("x.png"), dir));
        assert!(is_inside(&dir.join("nested").join("x.png"), dir));
        assert!(!is_inside(dir, dir), "the dir itself is not a file");
        assert!(
            !is_inside(&dir.join("..").join("revelry.db"), dir),
            "a parent segment can never escape the attachments dir"
        );
        assert!(!is_inside(Path::new("../x"), dir));
        assert!(!is_inside(Path::new("/data/attachments-other/x"), dir));
        assert!(!is_inside(Path::new("/data/revelry.db"), dir));
    }

    #[test]
    fn supported_extensions_map_to_media_types() {
        for (ext, media) in ATTACHMENT_EXTENSIONS {
            assert!(media.starts_with("image/"), "{ext} → {media}");
        }
        assert_eq!(ATTACHMENT_EXTENSIONS[0], ("png", "image/png"));
    }

    #[test]
    fn removing_a_missing_file_is_fine() {
        let missing = std::env::temp_dir().join("revelry-no-such-attachment.png");
        remove_if_exists(&missing).expect("missing files are not an error");
    }
}
