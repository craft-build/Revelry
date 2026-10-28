/// Map provider failures to the frontend's stable error categories.
pub(crate) fn classify_error(err: &str) -> String {
    let err = err.to_lowercase();
    let kind =
        if err.contains("context") || err.contains("max_tokens") || err.contains("token limit") {
            "context_length_exceeded"
        } else if err.contains("auth")
            || err.contains("api key")
            || err.contains("unauthorized")
            || err.contains("401")
        {
            "authentication_failed"
        } else if err.contains("rate") || err.contains("429") || err.contains("quota") {
            "rate_limited"
        } else if err.contains("network")
            || err.contains("connection")
            || err.contains("timeout")
            || err.contains("dns")
        {
            "network_error"
        } else {
            "provider_error"
        };
    kind.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_keep_the_frontend_categories() {
        for (error, expected) in [
            ("context length exceeded", "context_length_exceeded"),
            ("max_tokens limit reached", "context_length_exceeded"),
            ("invalid API key (401)", "authentication_failed"),
            ("429 Too Many Requests", "rate_limited"),
            ("connection timeout", "network_error"),
            ("unknown error", "provider_error"),
        ] {
            assert_eq!(classify_error(error), expected);
        }
    }
}
