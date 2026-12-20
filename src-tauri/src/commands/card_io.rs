use crate::domain::character::CharacterCardV2;
use crate::error::AppError;
use crate::platform;
use crate::service::card_io;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

/// Import a character card from a file (PNG with embedded chara tEXt chunk or JSON).
/// Returns the parsed CharacterCardV2 with a new UUID and normalized fields.
#[tauri::command]
pub async fn import_card(app: AppHandle, file_path: String) -> Result<CharacterCardV2, AppError> {
    // Desktop paths carry their format in the extension; the content URIs
    // Android's picker returns may not, so there the bytes decide.
    let file = platform::UserFile::parse(&file_path);
    let data = file
        .read(&app)
        .map_err(|e| AppError::other(format!("Could not read {file_path}: {e}")))?;
    let ext = file.extension().unwrap_or_default();
    let unnamed = ext.is_empty();

    let (character, avatar_bytes) =
        if ext == "png" || (unnamed && data.starts_with(b"\x89PNG\r\n\x1a\n")) {
            card_io::import_from_png(&data)?
        } else if ext == "json" || unnamed {
            let json_str = String::from_utf8(data)
                .map_err(|e| AppError::Validation(format!("Not a UTF-8 JSON file: {e}")))?;
            let character = card_io::import_from_json(&json_str)?;
            (character, None)
        } else {
            return Err(AppError::Validation(format!(
                "Unsupported file format: .{}. Supported formats: .png, .json",
                ext
            )));
        };

    // Save avatar if present (PNG import provides the image as avatar)
    let mut character = character;
    if let Some(avatar_data) = avatar_bytes {
        let app_data = app
            .path()
            .app_data_dir()
            .map_err(|e| AppError::other(e.to_string()))?;

        let avatars_dir = app_data.join("avatars");
        std::fs::create_dir_all(&avatars_dir)?;

        let avatar_path = avatars_dir.join(format!("{}.png", character.id));
        std::fs::write(&avatar_path, &avatar_data)?;

        character.avatar_path = Some(
            avatar_path
                .to_str()
                .ok_or_else(|| AppError::validation("Failed to convert avatar path to string"))?
                .to_string(),
        );
    }

    Ok(character)
}

/// Export a character card as a PNG file with embedded chara tEXt chunk.
/// Reads the character's avatar (if any) and generates the PNG at the specified save path.
///
/// Security: Validates that the save path has a `.png` extension and resolves
/// any `..` or symlink components via canonicalization of the parent directory.
#[tauri::command]
pub async fn export_card(
    app: AppHandle,
    character_id: String,
    save_path: String,
) -> Result<(), AppError> {
    let save_path = PathBuf::from(&save_path);

    // Android's save dialog returns a `content://` URI from the system
    // document picker: no path to validate, written through the fs plugin.
    let target = if save_path.to_string_lossy().starts_with("content://") {
        platform::UserFile::ContentUri(save_path.to_string_lossy().into_owned())
    } else {
        validate_export_path(&save_path)?
    };

    // Load the character from the database via DbWorker
    let db = app.state::<crate::db::DbWorker>();
    let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
    db.send(crate::db::DbCommand::LoadCharacters { reply: reply_tx })
        .map_err(AppError::DbWorkerUnavailable)?;
    let characters = reply_rx
        .await
        .map_err(|e| AppError::DbWorkerUnavailable(format!("DB worker dropped: {}", e)))?
        .map_err(|e| AppError::Database(e.to_string()))?;

    let character = characters
        .into_iter()
        .find(|c| c.id == character_id)
        .ok_or_else(|| AppError::not_found(format!("Character not found: {}", character_id)))?;

    // Read avatar bytes if available
    let avatar_bytes = if let Some(ref avatar_path) = character.avatar_path {
        let path = PathBuf::from(avatar_path);
        if path.exists() {
            Some(std::fs::read(&path)?)
        } else {
            None
        }
    } else {
        None
    };

    // Generate PNG with embedded card data
    let png_data = card_io::export_to_png(&character, avatar_bytes.as_deref())?;

    // Write to the validated save path
    target.write(&app, &png_data)?;

    Ok(())
}

/// Security: accepts only `.png` and resolves `..` and symlink components
/// by canonicalizing the parent directory, refusing sensitive system dirs.
fn validate_export_path(save_path: &Path) -> Result<platform::UserFile, AppError> {
    match save_path.extension().and_then(|e| e.to_str()) {
        Some("png") => {}
        Some(other) => {
            return Err(AppError::Validation(format!(
                "Invalid file extension: .{}. Only .png is allowed for card export",
                other
            )));
        }
        None => {
            return Err(AppError::Validation(
                "Save path must have a .png extension".to_string(),
            ));
        }
    }

    let parent = save_path
        .parent()
        .ok_or_else(|| AppError::validation("Save path has no parent directory"))?;
    let canonical_parent = parent
        .canonicalize()
        .map_err(|e| AppError::Validation(format!("Invalid save directory: {}", e)))?;
    let safe_save_path = canonical_parent.join(save_path.file_name().unwrap_or_default());

    let path_str = canonical_parent.to_string_lossy();
    if path_str.starts_with("/etc")
        || path_str.starts_with("/usr")
        || path_str.starts_with("/System")
    {
        return Err(AppError::PathTraversal(canonical_parent));
    }

    Ok(platform::UserFile::Path(safe_save_path))
}
