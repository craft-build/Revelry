//! Application-owned prompt messages, converted to Animist roles at the provider
//! boundary without changing instruction placement.

#[derive(Clone, Debug)]
pub enum PromptMessage {
    User { content: String },
    Assistant { content: String },
    System { content: String },
}

impl PromptMessage {
    pub fn user(content: impl Into<String>) -> Self {
        Self::User {
            content: content.into(),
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
