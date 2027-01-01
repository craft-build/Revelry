//! Application-owned prompt messages, converted to Animist roles at the provider
//! boundary without changing instruction placement.

use std::path::PathBuf;

#[derive(Clone, Debug)]
pub enum PromptMessage {
    User {
        content: String,
        images: Vec<PromptImage>,
    },
    Assistant {
        content: String,
    },
    System {
        content: String,
    },
}

/// An image attached to a user message. Prompt assembly emits [`PromptImage::File`]
/// (cheap — just the stored path); `stream_chat` resolves it to
/// [`PromptImage::Bytes`] on the async runtime before the provider sees it.
#[derive(Clone, Debug)]
pub enum PromptImage {
    File { path: PathBuf, media_type: String },
    Bytes { media_type: String, data: Vec<u8> },
}

impl PromptMessage {
    pub fn user(content: impl Into<String>) -> Self {
        Self::User {
            content: content.into(),
            images: Vec::new(),
        }
    }

    pub fn user_with_images(content: impl Into<String>, images: Vec<PromptImage>) -> Self {
        Self::User {
            content: content.into(),
            images,
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self::Assistant {
            content: content.into(),
        }
    }

    pub fn system(content: impl Into<String>) -> Self {
        Self::System {
            content: content.into(),
        }
    }
}
