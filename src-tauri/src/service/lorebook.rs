use crate::domain::conversation::{Message, MessageRole};
use crate::domain::lorebook::{
    LorebookActivation, LorebookActivationMode, LorebookEntry, LorebookPosition,
};
use crate::service::token_count::TokenCountService;
use crate::service::vector::cosine_similarity;

use std::collections::HashMap;

/// A lorebook entry that has been activated and is ready for injection into the prompt.
#[derive(Clone, Debug)]
pub struct ActivatedEntry {
    /// The original lorebook entry.
    pub entry: LorebookEntry,
    /// The content to inject, possibly truncated by token budget enforcement.
    pub injected_content: String,
    /// The depth-from-bottom where this entry should be injected.
    /// 0 = after last message, 1 = one message from end, etc.
    pub effective_depth: i32,
    /// "always" | "keyword" | "semantic" — how the entry activated.
    pub activation_reason: Option<String>,
    /// Cosine similarity when semantic activation was evaluated.
    pub similarity: Option<f32>,
}

/// Role-filtered texts of the lorebook scan window, shared by the runtime
/// activator and the semantic context builder so both scan identical input.
pub struct ScanTexts {
    pub all: String,
    pub character_only: String,
    pub user_only: String,
}

/// Builds the scan texts from the last `scan_depth` messages (matching the
/// runtime scan scope), lowercased, role-filtered per activation type.
pub fn build_scan_texts(recent_messages: &[Message], scan_depth: i32) -> ScanTexts {
    let scan_count = scan_depth.max(0) as usize;
    let scan_messages: Vec<&Message> = recent_messages.iter().rev().take(scan_count).collect();

    let all = scan_messages
        .iter()
        .map(|m| m.content.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ");

    let character_only = scan_messages
        .iter()
        .filter(|m| m.role == MessageRole::Assistant)
        .map(|m| m.content.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ");

    let user_only = scan_messages
        .iter()
        .filter(|m| m.role == MessageRole::User)
        .map(|m| m.content.to_lowercase())
        .collect::<Vec<_>>()
        .join(" ");

    ScanTexts {
        all,
        character_only,
        user_only,
    }
}

/// Precomputed semantic inputs for one prompt assembly: query vectors for the
/// scan window (per activation role) and the indexed entry vectors. Built by
/// the caller (async DB + embedding calls); `None` everywhere means
/// "embeddings unavailable" and every entry fails open to keyword matching.
pub struct SemanticContext {
    pub query_all: Vec<f32>,
    pub query_character_only: Option<Vec<f32>>,
    pub query_user_only: Option<Vec<f32>>,
    /// Lorebook entry id → vector (current embedding model only).
    pub vectors: HashMap<String, Vec<f32>>,
}

impl SemanticContext {
    fn query_for(&self, state: LorebookActivation) -> Option<&[f32]> {
        match state {
            // Role-filtered queries refine the shared window query when the
            // builder provided them; otherwise fall back to it.
            LorebookActivation::Always => Some(&self.query_all),
            LorebookActivation::CharacterOnly => self
                .query_character_only
                .as_deref()
                .or(Some(self.query_all.as_slice())),
            LorebookActivation::UserOnly => self
                .query_user_only
                .as_deref()
                .or(Some(self.query_all.as_slice())),
        }
    }
}

/// Activates lorebook entries based on keyword and/or semantic matching
/// against recent messages.
///
/// Per the design spec:
/// - OR keyword matching: entry activates if ANY key or secondary_key appears in recent messages
/// - Scan depth: only the last `scan_depth` messages are scanned
/// - Recursive activation: activated entries' content may trigger other entries, up to `max_recursive_depth` iterations
/// - Token budget enforcement: per-entry soft token budgets truncate content from the end
/// - Entries without explicit budgets share the remaining lorebook allocation
/// - LorebookActivation role filtering: CharacterOnly scans only assistant messages, UserOnly scans only user messages
/// - Activation modes (Phase 11): `keyword` (classic), `semantic` (cosine ≥
///   threshold, keyword fallback when embeddings are unavailable or the entry
///   has no vector), `hybrid` (keyword OR semantic)
///
/// Returns activated entries sorted by sort_order, each with their effective
/// depth and how it activated.
pub fn activate_lorebook_entries(
    all_entries: &[LorebookEntry],
    recent_messages: &[Message],
    scan_depth: i32,
    max_recursive_depth: i32,
    lorebook_token_budget: i64,
    token_service: &TokenCountService,
    semantic: Option<&SemanticContext>,
) -> Vec<ActivatedEntry> {
    // Step 1: Filter to enabled entries only
    let enabled_entries: Vec<&LorebookEntry> = all_entries.iter().filter(|e| e.enabled).collect();

    // Step 2: Take the last `scan_depth` messages as scan scope
    let scan_texts = build_scan_texts(recent_messages, scan_depth);
    let scan_text_all = &scan_texts.all;
    let scan_text_character_only = &scan_texts.character_only;
    let scan_text_user_only = &scan_texts.user_only;

    // Step 3: Initial scan — entries activate when their primary keys match the
    // appropriate scan text (per activation_state role filtering), or when a
    // semantic hit clears the entry's threshold.
    // `Always` entries are injected unconditionally (SillyTavern "constant"),
    // regardless of keyword hits. Secondary keys gate activation when present.
    let mut activated_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut activated_entries: Vec<LorebookEntry> = Vec::new();
    let mut activated_meta: HashMap<String, (Option<String>, Option<f32>)> = HashMap::new();

    for entry in &enabled_entries {
        let (matched, reason, similarity) = if entry.activation_state == LorebookActivation::Always
        {
            (true, Some("always".to_string()), None)
        } else {
            let scan_text = match entry.activation_state {
                LorebookActivation::Always => scan_text_all,
                LorebookActivation::CharacterOnly => scan_text_character_only,
                LorebookActivation::UserOnly => scan_text_user_only,
            };
            evaluate_entry_activation(entry, scan_text, semantic)
        };

        if matched {
            activated_ids.insert(entry.id.clone());
            activated_meta.insert(entry.id.clone(), (reason, similarity));
            activated_entries.push((*entry).clone());
        }
    }

    // Step 4: Recursive activation
    // Iteratively check if content of currently activated entries contains keywords of NOT-yet-activated entries
    for _iteration in 0..max_recursive_depth {
        let mut new_activations = Vec::new();

        // Concatenate content of all currently activated entries
        let activated_content: String = activated_entries
            .iter()
            .map(|e| e.content.to_lowercase())
            .collect::<Vec<_>>()
            .join(" ");

        // Check each enabled entry that hasn't been activated yet.
        // `Always` entries are already activated in the initial pass, so here
        // only keyword-gated entries (CharacterOnly/UserOnly) are considered.
        for entry in &enabled_entries {
            if !activated_ids.contains(&entry.id)
                && keyword_matches(&entry.keys, &entry.secondary_keys, &activated_content)
            {
                activated_ids.insert(entry.id.clone());
                new_activations.push((*entry).clone());
            }
        }

        if new_activations.is_empty() {
            break; // No new activations — stop early
        }

        activated_entries.extend(new_activations);
    }

    // Step 5: Sort by sort_order
    activated_entries.sort_by_key(|e| e.sort_order);

    // Step 6: Token budget enforcement
    let mut remaining_budget = lorebook_token_budget;
    let mut result = Vec::new();

    for entry in &activated_entries {
        let (reason, similarity) = activated_meta
            .get(&entry.id)
            .cloned()
            .unwrap_or((None, None));
        let content_tokens = token_service.count_tokens(&entry.content) as i64;

        if let Some(budget) = entry.token_budget {
            // Per-entry explicit token budget: truncate from end if exceeds budget
            if content_tokens > budget {
                let truncated =
                    truncate_to_token_budget(&entry.content, budget as usize, token_service);
                remaining_budget -= budget.min(content_tokens);
                result.push(ActivatedEntry {
                    entry: entry.clone(),
                    injected_content: truncated,
                    effective_depth: entry.depth,
                    activation_reason: reason,
                    similarity,
                });
            } else {
                // Under budget — remaining tokens freed for others
                remaining_budget -= content_tokens;
                result.push(ActivatedEntry {
                    entry: entry.clone(),
                    injected_content: entry.content.clone(),
                    effective_depth: entry.depth,
                    activation_reason: reason,
                    similarity,
                });
            }
        } else {
            // No explicit budget — share remaining lorebook allocation
            if remaining_budget <= 0 {
                // No budget left — skip this entry
                continue;
            }
            if content_tokens <= remaining_budget {
                remaining_budget -= content_tokens;
                result.push(ActivatedEntry {
                    entry: entry.clone(),
                    injected_content: entry.content.clone(),
                    effective_depth: entry.depth,
                    activation_reason: reason,
                    similarity,
                });
            } else {
                // Truncate to fit remaining budget
                let truncated = truncate_to_token_budget(
                    &entry.content,
                    remaining_budget as usize,
                    token_service,
                );
                remaining_budget = 0;
                result.push(ActivatedEntry {
                    entry: entry.clone(),
                    injected_content: truncated,
                    effective_depth: entry.depth,
                    activation_reason: reason,
                    similarity,
                });
            }
        }
    }

    result
}

/// Evaluates one keyword-gated entry against its scan text, honoring the
/// entry's activation mode. Returns (activated, reason, similarity).
///
/// - Keyword: classic `keyword_matches`.
/// - Semantic: cosine(entry vector, role query) ≥ threshold. Falls back to
///   keyword matching when embeddings are unavailable (no context, no query
///   for the role, or the entry has no indexed vector) so an entry never
///   silently goes dead.
/// - Hybrid: keyword OR semantic.
fn evaluate_entry_activation(
    entry: &LorebookEntry,
    scan_text: &str,
    semantic: Option<&SemanticContext>,
) -> (bool, Option<String>, Option<f32>) {
    let keyword_hit = keyword_matches(&entry.keys, &entry.secondary_keys, scan_text);

    let semantic_hit = |ctx: &SemanticContext| -> Option<f32> {
        let query = ctx.query_for(entry.activation_state)?;
        let vector = ctx.vectors.get(&entry.id)?;
        if !entry.secondary_keys.is_empty()
            && !secondary_keys_present(&entry.secondary_keys, scan_text)
        {
            return None; // Secondary keys gate semantic activation too.
        }
        let similarity = cosine_similarity(vector, query);
        (similarity >= entry.semantic_threshold).then_some(similarity)
    };

    match entry.activation_mode {
        LorebookActivationMode::Keyword => (
            keyword_hit,
            keyword_hit.then(|| "keyword".to_string()),
            None,
        ),
        LorebookActivationMode::Semantic => {
            if let Some(ctx) = semantic {
                if let Some(similarity) = semantic_hit(ctx) {
                    return (true, Some("semantic".to_string()), Some(similarity));
                }
                if ctx.vectors.contains_key(&entry.id) {
                    // Indexed and evaluated below threshold — the semantic
                    // verdict is final; keyword does not override it.
                    (false, None, None)
                } else {
                    // Not indexed yet — fail open to keyword matching.
                    (
                        keyword_hit,
                        keyword_hit.then(|| "keyword".to_string()),
                        None,
                    )
                }
            } else {
                // No embeddings at all — fail open to keyword semantics.
                (
                    keyword_hit,
                    keyword_hit.then(|| "keyword".to_string()),
                    None,
                )
            }
        }
        LorebookActivationMode::Hybrid => {
            if keyword_hit {
                return (true, Some("keyword".to_string()), None);
            }
            if let Some(ctx) = semantic {
                if let Some(similarity) = semantic_hit(ctx) {
                    return (true, Some("semantic".to_string()), Some(similarity));
                }
            }
            (false, None, None)
        }
    }
}

/// Secondary keys present as a standalone gate (any key appears in text).
/// Used by the semantic path; the keyword path folds this into
/// `keyword_matches`.
/// True when at least one non-blank secondary key appears in the scan
/// text. Secondary keys gate activation (semantic included) but never
/// activate alone — shared by the runtime evaluator and the preview
/// command so the two cannot drift.
pub fn secondary_keys_present(secondary_keys: &[String], text: &str) -> bool {
    let text_lower = text.to_lowercase();
    secondary_keys
        .iter()
        .any(|sk| !sk.trim().is_empty() && text_lower.contains(&sk.to_lowercase()))
}

/// Injects activated lorebook entries into the prompt.
///
/// Separates entries by position:
/// - BeforeChar: append to preamble_before_char
/// - AfterChar: append to preamble_after_char
/// - AtDepth with depth == 0: append to preamble_after_char
/// - AtDepth with depth > 0: inject as system message into messages at N messages from end
///
/// Returns (preamble_before_char_with_injections, preamble_after_char_with_injections).
/// Modifies messages in place for AtDepth injections.
pub fn inject_lorebook_entries(
    preamble_before_char: &str,
    preamble_after_char: &str,
    entries: &[ActivatedEntry],
    messages: &mut Vec<crate::ai::PromptMessage>,
) -> (String, String) {
    let mut before_additions = Vec::new();
    let mut after_additions = Vec::new();
    let mut depth_injections: Vec<(i32, String)> = Vec::new();

    for activated in entries {
        match activated.entry.position {
            LorebookPosition::BeforeChar => {
                before_additions.push(activated.injected_content.clone());
            }
            LorebookPosition::AfterChar => {
                after_additions.push(activated.injected_content.clone());
            }
            LorebookPosition::AtDepth => {
                if activated.effective_depth == 0 {
                    // Depth 0: append to preamble_after_char
                    after_additions.push(activated.injected_content.clone());
                } else {
                    // Depth > 0: inject into chat history at N messages from end
                    depth_injections.push((
                        activated.effective_depth,
                        activated.injected_content.clone(),
                    ));
                }
            }
        }
    }

    // Build the modified preamble_before_char
    let mut result_before = preamble_before_char.to_string();
    if !before_additions.is_empty() {
        if !result_before.is_empty() {
            result_before.push_str("\n\n");
        }
        result_before.push_str(&before_additions.join("\n\n"));
    }

    // Build the modified preamble_after_char
    let mut result_after = preamble_after_char.to_string();
    if !after_additions.is_empty() {
        if !result_after.is_empty() {
            result_after.push_str("\n\n");
        }
        result_after.push_str(&after_additions.join("\n\n"));
    }

    // Inject depth-based entries into messages (from highest depth to lowest to preserve indices)
    depth_injections.sort_by_key(|a| std::cmp::Reverse(a.0));

    for (depth, content) in depth_injections {
        let insert_pos = if depth as usize >= messages.len() {
            0 // If depth exceeds message count, insert at the beginning
        } else {
            messages.len() - depth as usize
        };
        // Insert as a system message
        let msg = crate::ai::PromptMessage::system(&content);
        messages.insert(insert_pos, msg);
    }

    (result_before, result_after)
}

/// Canonical keyword-matching semantics (SillyTavern-style), shared by the
/// runtime lorebook activator and the test panel so preview == runtime.
///
/// - Primary `keys`: each key string may itself be a comma-separated group;
///   every sub-key in a group must appear in the text (AND within a group), and
///   any group matching is enough (OR across groups). At least one primary group
///   must match for the entry to activate.
/// - Secondary `secondary_keys`: when present, they gate activation (any
///   secondary key must also match) but never activate an entry on their own.
pub fn keyword_matches(keys: &[String], secondary_keys: &[String], text: &str) -> bool {
    let text_lower = text.to_lowercase();

    // Primary keys: AND within a comma-separated group, OR across groups.
    let primary_match = keys.iter().any(|key| {
        let sub_keys: Vec<&str> = key
            .split(',')
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect();
        if sub_keys.is_empty() {
            // Treat an empty/whitespace key string as a single empty token that
            // never matches, so an entry with only empty keys doesn't auto-fire.
            return false;
        }
        sub_keys
            .iter()
            .all(|sk| text_lower.contains(&sk.to_lowercase()))
    });

    if !primary_match {
        return false;
    }

    // Secondary keys gate activation but never activate alone.
    if secondary_keys.is_empty() {
        return true;
    }
    secondary_keys
        .iter()
        .any(|sk| !sk.trim().is_empty() && text_lower.contains(&sk.to_lowercase()))
}

/// Truncates text to fit within a token budget by removing characters from the end.
/// Uses binary search to find the longest prefix that fits within budget.
pub(crate) fn truncate_to_token_budget(
    content: &str,
    budget: usize,
    token_service: &TokenCountService,
) -> String {
    if token_service.count_tokens(content) <= budget {
        return content.to_string();
    }

    // Binary search for the right truncation point
    let chars: Vec<char> = content.chars().collect();
    let mut low = 0usize;
    let mut high = chars.len();

    while low < high {
        let mid = low + (high - low) / 2;
        let truncated: String = chars[..mid].iter().collect();
        if token_service.count_tokens(&truncated) <= budget {
            low = mid + 1;
        } else {
            high = mid;
        }
    }

    // low is now the first position that exceeds budget, so use low-1
    if low == 0 {
        return String::new();
    }
    chars[..low - 1].iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::conversation::Message as DomainMessage;
    use crate::domain::lorebook::{LorebookActivation, LorebookPosition};

    fn make_test_entry(name: &str, keys: Vec<&str>, content: &str) -> LorebookEntry {
        let mut entry = LorebookEntry::new("lorebook-1".to_string());
        entry.id = format!("entry-{}", name);
        entry.keys = keys.iter().map(|s| s.to_string()).collect();
        entry.content = content.to_string();
        entry
    }

    fn make_test_entry_with_details(
        name: &str,
        keys: Vec<&str>,
        content: &str,
        depth: i32,
        enabled: bool,
        token_budget: Option<i64>,
        sort_order: i32,
        secondary_keys: Vec<&str>,
        activation_state: LorebookActivation,
        position: LorebookPosition,
    ) -> LorebookEntry {
        let mut entry = LorebookEntry::new("lorebook-1".to_string());
        entry.id = format!("entry-{}", name);
        entry.keys = keys.iter().map(|s| s.to_string()).collect();
        entry.secondary_keys = secondary_keys.iter().map(|s| s.to_string()).collect();
        entry.content = content.to_string();
        entry.position = position;
        entry.depth = depth;
        entry.enabled = enabled;
        entry.token_budget = token_budget;
        entry.sort_order = sort_order;
        entry.activation_state = activation_state;
        entry
    }

    fn make_test_message(role: MessageRole, content: &str) -> DomainMessage {
        DomainMessage::new("conv-1".to_string(), role, content.to_string())
    }

    fn token_service() -> TokenCountService {
        TokenCountService::new()
    }

    #[test]
    fn test_keyword_in_recent_messages_activates_entry() {
        let entry = make_test_entry(
            "Dragon Lore",
            vec!["dragon"],
            "Dragons are ancient creatures.",
        );
        let messages = vec![make_test_message(MessageRole::User, "I saw a dragon!")];

        let activated =
            activate_lorebook_entries(&[entry], &messages, 2, 2, 10000, &token_service(), None);

        assert_eq!(
            activated.len(),
            1,
            "Entry should activate when keyword appears in recent messages"
        );
    }

    #[test]
    fn test_keyword_not_present_no_activation() {
        // Use a keyword-gated activation state (CharacterOnly) so absence of the
        // keyword means no activation. (`Always` entries activate unconditionally.)
        let mut entry = make_test_entry(
            "Dragon Lore",
            vec!["dragon"],
            "Dragons are ancient creatures.",
        );
        entry.activation_state = LorebookActivation::CharacterOnly;
        let messages = vec![make_test_message(MessageRole::Assistant, "I saw a cat!")];

        let activated =
            activate_lorebook_entries(&[entry], &messages, 2, 2, 10000, &token_service(), None);

        assert!(
            activated.is_empty(),
            "Entry should not activate when keyword is not in recent messages"
        );
    }

    #[test]
    fn test_or_logic_any_keyword_activates() {
        let mut entry = make_test_entry(
            "Fire Lore",
            vec!["dragon", "fire"],
            "Fire breathes from dragons.",
        );
        entry.keys = vec!["dragon".to_string(), "fire".to_string()];
        let messages = vec![make_test_message(MessageRole::User, "The fire is warm.")];

        let activated =
            activate_lorebook_entries(&[entry], &messages, 2, 2, 10000, &token_service(), None);

        assert_eq!(
            activated.len(),
            1,
            "Entry should activate on any keyword match (OR logic)"
        );
    }

    #[test]
    fn test_disabled_entry_not_activated() {
        let entry = make_test_entry_with_details(
            "Disabled",
            vec!["keyword"],
            "Content",
            4,
            false,
            None,
            0,
            vec![],
            LorebookActivation::Always,
            LorebookPosition::AfterChar,
        );
        let messages = vec![make_test_message(MessageRole::User, "A keyword appeared!")];

        let activated =
            activate_lorebook_entries(&[entry], &messages, 2, 2, 10000, &token_service(), None);

        assert!(
            activated.is_empty(),
            "Disabled entry should not be activated"
        );
    }

    #[test]
    fn test_scan_depth_limits_scope() {
        let mut entry = make_test_entry("Recent Only", vec!["dragon"], "Dragons exist.");
        // Keyword-gated so scan scope actually matters (Always would activate regardless).
        entry.activation_state = LorebookActivation::CharacterOnly;
        let messages = vec![
            make_test_message(MessageRole::User, "Hello there"),
            make_test_message(MessageRole::Assistant, "Hi!"),
            make_test_message(MessageRole::User, "I love dragons"),
            make_test_message(MessageRole::Assistant, "Cool!"),
        ];

        // scan_depth=1: only the most recent message is scanned, no "dragon"
        let activated = activate_lorebook_entries(
            &[entry.clone()],
            &messages,
            1,
            2,
            10000,
            &token_service(),
            None,
        );
        assert!(
            activated.is_empty(),
            "With scan_depth=1, keyword in 3rd-from-last message should not activate"
        );

        // scan_depth=3: "dragon" is in scope, but CharacterOnly scans only
        // assistant messages (none contain "dragon"), so it stays inactive.
        let activated =
            activate_lorebook_entries(&[entry], &messages, 3, 2, 10000, &token_service(), None);
        assert!(
            activated.is_empty(),
            "CharacterOnly scans assistant messages; none contain the keyword"
        );
    }

    #[test]
    fn test_recursive_activation() {
        // A is the seed (Always). B is keyword-gated (CharacterOnly) on
        // "dungeon", which only appears in A's injected content — so B can
        // only activate via recursive activation from A.
        let entry_a = make_test_entry_with_details(
            "A",
            vec!["castle"],
            "The castle has a dungeon.",
            4,
            true,
            None,
            0,
            vec![],
            LorebookActivation::Always,
            LorebookPosition::AfterChar,
        );
        let entry_b = make_test_entry_with_details(
            "B",
            vec!["dungeon"],
            "The dungeon is dark and cold.",
            4,
            true,
            None,
            1,
            vec![],
            LorebookActivation::CharacterOnly,
            LorebookPosition::AfterChar,
        );

        let messages = vec![make_test_message(
            MessageRole::Assistant,
            "I approach the castle.",
        )];

        let activated = activate_lorebook_entries(
            &[entry_a, entry_b],
            &messages,
            2,
            2,
            10000,
            &token_service(),
            None,
        );

        assert_eq!(
            activated.len(),
            2,
            "Entry B should activate recursively because entry A's content contains 'dungeon'"
        );
    }

    #[test]
    fn test_recursive_max_depth_prevents_infinite_loop() {
        // A is the seed (Always, activates unconditionally). B is keyword-gated
        // (CharacterOnly) so it can ONLY activate via recursion from A's content.
        let entry_a = make_test_entry_with_details(
            "A",
            vec!["castle"],
            "The castle has a dungeon.",
            4,
            true,
            None,
            0,
            vec![],
            LorebookActivation::Always,
            LorebookPosition::AfterChar,
        );
        let entry_b = make_test_entry_with_details(
            "B",
            vec!["dungeon"],
            "The dungeon has a treasure.",
            4,
            true,
            None,
            1,
            vec![],
            LorebookActivation::CharacterOnly,
            LorebookPosition::AfterChar,
        );

        let messages = vec![make_test_message(
            MessageRole::Assistant,
            "I approach the castle.",
        )];

        // max_recursive_depth=0: only initial scan, no recursive activation.
        // A activates (Always); B does not (keyword "dungeon" not in scan text,
        // and no recursion runs).
        let activated = activate_lorebook_entries(
            &[entry_a.clone(), entry_b.clone()],
            &messages,
            2,
            0,
            10000,
            &token_service(),
            None,
        );
        assert_eq!(
            activated.len(),
            1,
            "With max_recursive_depth=0, only A should activate"
        );
    }

    #[test]
    fn test_per_entry_token_budget_truncates() {
        let entry = make_test_entry_with_details(
            "Budget Entry",
            vec!["keyword"],
            "This is a longer piece of content that should be truncated when the token budget is very small.",
            4,
            true,
            Some(5), // Very small budget
            0,
            vec![],
            LorebookActivation::Always,
            LorebookPosition::AfterChar,
        );

        let messages = vec![make_test_message(MessageRole::User, "A keyword appeared!")];

        let original_content_len = entry.content.len();
        let activated =
            activate_lorebook_entries(&[entry], &messages, 2, 2, 10000, &token_service(), None);

        assert_eq!(activated.len(), 1, "Entry should activate even with budget");
        assert!(
            activated[0].injected_content.len() < original_content_len,
            "Content should be truncated when token budget is small"
        );
    }

    #[test]
    fn test_entries_without_budget_share_remaining() {
        let entry_a = make_test_entry_with_details(
            "A",
            vec!["keyword_a"],
            "Short content for A.",
            4,
            true,
            None,
            0,
            vec![],
            LorebookActivation::Always,
            LorebookPosition::AfterChar,
        );
        let entry_b = make_test_entry_with_details(
            "B",
            vec!["keyword_b"],
            "Short content for B.",
            4,
            true,
            None,
            1,
            vec![],
            LorebookActivation::Always,
            LorebookPosition::AfterChar,
        );

        let messages = vec![make_test_message(MessageRole::User, "keyword_a keyword_b")];

        let activated = activate_lorebook_entries(
            &[entry_a, entry_b],
            &messages,
            2,
            2,
            10,
            &token_service(),
            None,
        );

        assert!(!activated.is_empty(), "At least one entry should activate");
    }

    #[test]
    fn test_depth_from_bottom_insertion() {
        let entry_depth0 = make_test_entry_with_details(
            "Depth0",
            vec!["keyword0"],
            "Content at depth 0",
            0,
            true,
            None,
            0,
            vec![],
            LorebookActivation::Always,
            LorebookPosition::AfterChar,
        );
        let entry_depth1 = make_test_entry_with_details(
            "Depth1",
            vec!["keyword1"],
            "Content at depth 1",
            1,
            true,
            None,
            1,
            vec![],
            LorebookActivation::Always,
            LorebookPosition::AfterChar,
        );

        let activated = activate_lorebook_entries(
            &[entry_depth0, entry_depth1],
            &[make_test_message(MessageRole::User, "keyword0 keyword1")],
            2,
            2,
            10000,
            &token_service(),
            None,
        );

        assert_eq!(activated.len(), 2);
        let depth0 = activated
            .iter()
            .find(|a| a.entry.id == "entry-Depth0")
            .unwrap();
        let depth1 = activated
            .iter()
            .find(|a| a.entry.id == "entry-Depth1")
            .unwrap();
        assert_eq!(depth0.effective_depth, 0);
        assert_eq!(depth1.effective_depth, 1);
    }

    #[test]
    fn test_secondary_keys_trigger_activation() {
        let entry = make_test_entry_with_details(
            "Secondary",
            vec!["primary_kw"],
            "Secondary term content.",
            4,
            true,
            None,
            0,
            vec!["secondary_kw"],
            LorebookActivation::Always,
            LorebookPosition::AfterChar,
        );
        let messages = vec![make_test_message(
            MessageRole::User,
            "The secondary_kw appeared!",
        )];

        let activated =
            activate_lorebook_entries(&[entry], &messages, 2, 2, 10000, &token_service(), None);

        assert_eq!(
            activated.len(),
            1,
            "Secondary key should trigger activation"
        );
    }

    #[test]
    fn test_sort_order_respected() {
        let entry_b = make_test_entry_with_details(
            "B",
            vec!["keyword"],
            "Content B",
            4,
            true,
            None,
            2,
            vec![],
            LorebookActivation::Always,
            LorebookPosition::AfterChar,
        );
        let entry_a = make_test_entry_with_details(
            "A",
            vec!["keyword"],
            "Content A",
            4,
            true,
            None,
            1,
            vec![],
            LorebookActivation::Always,
            LorebookPosition::AfterChar,
        );

        let messages = vec![make_test_message(MessageRole::User, "keyword")];

        let activated = activate_lorebook_entries(
            &[entry_b, entry_a],
            &messages,
            2,
            2,
            10000,
            &token_service(),
            None,
        );

        // Should be sorted by sort_order: A (1) then B (2)
        assert_eq!(activated[0].entry.id, "entry-A");
        assert_eq!(activated[1].entry.id, "entry-B");
    }

    #[test]
    fn test_activation_state_character_only() {
        let entry = make_test_entry_with_details(
            "CharOnly",
            vec!["magic"],
            "Magic content.",
            4,
            true,
            None,
            0,
            vec![],
            LorebookActivation::CharacterOnly,
            LorebookPosition::AfterChar,
        );

        // User message only — should NOT activate CharacterOnly entry
        let user_messages = vec![make_test_message(MessageRole::User, "I use magic!")];
        let activated = activate_lorebook_entries(
            &[entry.clone()],
            &user_messages,
            2,
            2,
            10000,
            &token_service(),
            None,
        );
        assert!(
            activated.is_empty(),
            "CharacterOnly should not activate on user-only messages"
        );

        // Assistant message — should activate CharacterOnly entry
        let assistant_messages = vec![make_test_message(MessageRole::Assistant, "I cast magic!")];
        let activated = activate_lorebook_entries(
            &[entry],
            &assistant_messages,
            2,
            2,
            10000,
            &token_service(),
            None,
        );
        assert_eq!(
            activated.len(),
            1,
            "CharacterOnly should activate on assistant messages"
        );
    }

    #[test]
    fn test_activation_state_user_only() {
        let entry = make_test_entry_with_details(
            "UserOnly",
            vec!["magic"],
            "Magic content.",
            4,
            true,
            None,
            0,
            vec![],
            LorebookActivation::UserOnly,
            LorebookPosition::AfterChar,
        );

        // Assistant message only — should NOT activate UserOnly entry
        let assistant_messages = vec![make_test_message(MessageRole::Assistant, "I cast magic!")];
        let activated = activate_lorebook_entries(
            &[entry.clone()],
            &assistant_messages,
            2,
            2,
            10000,
            &token_service(),
            None,
        );
        assert!(
            activated.is_empty(),
            "UserOnly should not activate on assistant-only messages"
        );

        // User message — should activate UserOnly entry
        let user_messages = vec![make_test_message(MessageRole::User, "I use magic!")];
        let activated = activate_lorebook_entries(
            &[entry],
            &user_messages,
            2,
            2,
            10000,
            &token_service(),
            None,
        );
        assert_eq!(
            activated.len(),
            1,
            "UserOnly should activate on user messages"
        );
    }

    #[test]
    fn test_activation_state_always_activates_on_both() {
        let entry = make_test_entry_with_details(
            "Always",
            vec!["magic"],
            "Magic content.",
            4,
            true,
            None,
            0,
            vec![],
            LorebookActivation::Always,
            LorebookPosition::AfterChar,
        );

        // User message
        let user_messages = vec![make_test_message(MessageRole::User, "I use magic!")];
        let activated = activate_lorebook_entries(
            &[entry.clone()],
            &user_messages,
            2,
            2,
            10000,
            &token_service(),
            None,
        );
        assert_eq!(
            activated.len(),
            1,
            "Always should activate on user messages"
        );

        // Assistant message
        let assistant_messages = vec![make_test_message(MessageRole::Assistant, "I cast magic!")];
        let activated = activate_lorebook_entries(
            &[entry],
            &assistant_messages,
            2,
            2,
            10000,
            &token_service(),
            None,
        );
        assert_eq!(
            activated.len(),
            1,
            "Always should activate on assistant messages"
        );
    }

    #[test]
    fn test_inject_before_char() {
        let mut entry = make_test_entry("Lore", vec!["kw"], "Lore content here");
        entry.position = LorebookPosition::BeforeChar;
        let activated = ActivatedEntry {
            entry,
            injected_content: "Lore content here".to_string(),
            effective_depth: 4,
            activation_reason: None,
            similarity: None,
        };
        let mut messages: Vec<crate::ai::PromptMessage> = vec![];

        let (before, after) = inject_lorebook_entries(
            "System prompt",
            "Character definition",
            &[activated],
            &mut messages,
        );

        assert!(before.contains("System prompt"));
        assert!(before.contains("Lore content here"));
        assert_eq!(after, "Character definition");
        assert!(messages.is_empty(), "BeforeChar should not modify messages");
    }

    #[test]
    fn test_inject_after_char() {
        let mut entry = make_test_entry("Lore", vec!["kw"], "Lore content here");
        entry.position = LorebookPosition::AfterChar;
        let activated = ActivatedEntry {
            entry,
            injected_content: "Lore content here".to_string(),
            effective_depth: 4,
            activation_reason: None,
            similarity: None,
        };
        let mut messages: Vec<crate::ai::PromptMessage> = vec![];

        let (before, after) = inject_lorebook_entries(
            "System prompt",
            "Character definition",
            &[activated],
            &mut messages,
        );

        assert_eq!(before, "System prompt");
        assert!(after.contains("Character definition"));
        assert!(after.contains("Lore content here"));
        assert!(messages.is_empty(), "AfterChar should not modify messages");
    }

    #[test]
    fn test_inject_at_depth() {
        let entry = make_test_entry_with_details(
            "Lore",
            vec!["kw"],
            "Lore injection",
            1,
            true,
            None,
            0,
            vec![],
            LorebookActivation::Always,
            LorebookPosition::AtDepth,
        );
        let activated = ActivatedEntry {
            entry,
            injected_content: "Lore injection".to_string(),
            effective_depth: 1,
            activation_reason: None,
            similarity: None,
        };
        let mut messages = vec![
            crate::ai::PromptMessage::user("First"),
            crate::ai::PromptMessage::assistant("Second"),
        ];

        let (before, after) =
            inject_lorebook_entries("System", "Character", &[activated], &mut messages);

        assert_eq!(before, "System");
        assert_eq!(after, "Character");
        assert_eq!(messages.len(), 3, "Should have inserted a system message");
        // The injection should be 1 message from end (index 1 in a 2-message list)
        // After insertion, the system message is at position 1
        assert!(matches!(
            messages[1],
            crate::ai::PromptMessage::System { .. }
        ));
    }

    #[test]
    fn test_keyword_matches_or_logic() {
        let keywords = vec!["dragon".to_string(), "fire".to_string()];
        assert!(keyword_matches(&keywords, &[], "the dragon flies"));
        assert!(keyword_matches(&keywords, &[], "the fire burns"));
        assert!(!keyword_matches(&keywords, &[], "the cat sleeps"));
    }

    #[test]
    fn test_keyword_matches_case_insensitive() {
        let keywords = vec!["Dragon".to_string()];
        assert!(keyword_matches(&keywords, &[], "the dragon flies"));
        assert!(keyword_matches(&keywords, &[], "the DRAGON flies"));
    }

    #[test]
    fn test_keyword_matches_empty_keyword() {
        let keywords = vec![String::new(), "valid".to_string()];
        assert!(keyword_matches(&keywords, &[], "a valid point"));
        // Empty keyword should not match
        let empty_only = vec![String::new()];
        assert!(!keyword_matches(&empty_only, &[], "any text"));
    }

    #[test]
    fn test_keyword_matches_comma_group_and_logic() {
        // Comma-separated group: all sub-keys must match (AND within group).
        let keys = vec!["dragon, fire".to_string()];
        assert!(keyword_matches(&keys, &[], "the dragon breathes fire"));
        assert!(
            !keyword_matches(&keys, &[], "the dragon sleeps"),
            "AND within a comma group: only one sub-key present"
        );
    }

    #[test]
    fn test_keyword_matches_multi_group_or_logic() {
        // OR across key groups.
        let keys = vec!["dragon".to_string(), "wizard, staff".to_string()];
        assert!(keyword_matches(&keys, &[], "a dragon"));
        assert!(keyword_matches(&keys, &[], "the wizard holds a staff"));
        assert!(!keyword_matches(&keys, &[], "the wizard sleeps"));
    }

    #[test]
    fn test_keyword_matches_secondary_only_no_activation() {
        // Secondary keys never activate alone.
        let keys = vec!["primary".to_string()];
        let secondary = vec!["secondary".to_string()];
        assert!(
            !keyword_matches(&keys, &secondary, "only the secondary appears"),
            "Secondary-only must not activate"
        );
    }

    #[test]
    fn test_keyword_matches_secondary_gates_primary() {
        // Primary matches but secondary present and absent → no activation.
        let keys = vec!["primary".to_string()];
        let secondary = vec!["secondary".to_string()];
        assert!(
            !keyword_matches(&keys, &secondary, "the primary is here"),
            "Primary match with absent gating secondary must not activate"
        );
        assert!(
            keyword_matches(&keys, &secondary, "primary and secondary both"),
            "Primary + matching secondary activates"
        );
    }

    #[test]
    fn test_always_entry_activates_without_keywords() {
        // `Always` entries activate unconditionally (SillyTavern "constant").
        let entry = make_test_entry_with_details(
            "Constant",
            vec![], // no keys
            "Constant content.",
            4,
            true,
            None,
            0,
            vec![],
            LorebookActivation::Always,
            LorebookPosition::AfterChar,
        );
        let messages = vec![make_test_message(
            MessageRole::User,
            "totally unrelated text",
        )];
        let activated =
            activate_lorebook_entries(&[entry], &messages, 2, 2, 10000, &token_service(), None);
        assert_eq!(
            activated.len(),
            1,
            "Always entry must activate without keywords"
        );
    }

    #[test]
    fn test_character_only_keyword_gated_not_constant() {
        // CharacterOnly with no keyword hit does NOT activate (proves Always is
        // special-cased, not all entries).
        let entry = make_test_entry_with_details(
            "Gated",
            vec!["magic"],
            "Magic content.",
            4,
            true,
            None,
            0,
            vec![],
            LorebookActivation::CharacterOnly,
            LorebookPosition::AfterChar,
        );
        let messages = vec![make_test_message(
            MessageRole::User,
            "nothing relevant here",
        )];
        let activated =
            activate_lorebook_entries(&[entry], &messages, 2, 2, 10000, &token_service(), None);
        assert!(
            activated.is_empty(),
            "CharacterOnly must require a keyword hit"
        );
    }

    // ── Semantic activation tests (Phase 11) ──────────────────────────────

    fn make_semantic_entry(
        name: &str,
        mode: LorebookActivationMode,
        threshold: f32,
        activation: LorebookActivation,
    ) -> LorebookEntry {
        let mut entry = LorebookEntry::new("lorebook-1".to_string());
        entry.id = format!("entry-{name}");
        entry.keys = vec![name.to_string()];
        entry.content = format!("{name} lore content.");
        entry.activation_mode = mode;
        entry.semantic_threshold = threshold;
        entry.activation_state = activation;
        entry
    }

    fn semantic_ctx(query: Vec<f32>, vectors: Vec<(&str, Vec<f32>)>) -> SemanticContext {
        SemanticContext {
            query_all: query,
            query_character_only: None,
            query_user_only: None,
            vectors: vectors
                .into_iter()
                .map(|(id, v)| (format!("entry-{id}"), v))
                .collect(),
        }
    }

    #[test]
    fn test_semantic_mode_activates_on_similarity() {
        // Query and entry vector point the same way; keyword is absent.
        let entry = make_semantic_entry(
            "dragon",
            LorebookActivationMode::Semantic,
            0.6,
            LorebookActivation::CharacterOnly,
        );
        let messages = vec![make_test_message(
            MessageRole::Assistant,
            "A great wyrm circled overhead.",
        )];
        let ctx = semantic_ctx(vec![1.0, 0.0], vec![("dragon", vec![0.9, 0.1])]);

        let activated = activate_lorebook_entries(
            &[entry],
            &messages,
            2,
            2,
            10000,
            &token_service(),
            Some(&ctx),
        );
        assert_eq!(activated.len(), 1, "semantic hit above threshold activates");
        assert_eq!(activated[0].activation_reason.as_deref(), Some("semantic"));
        assert!(activated[0].similarity.unwrap() >= 0.6);
    }

    #[test]
    fn test_semantic_mode_no_hit_below_threshold() {
        // Orthogonal vectors → similarity ~0, below any sane threshold.
        let entry = make_semantic_entry(
            "dragon",
            LorebookActivationMode::Semantic,
            0.6,
            LorebookActivation::CharacterOnly,
        );
        let messages = vec![make_test_message(MessageRole::Assistant, "unrelated talk")];
        let ctx = semantic_ctx(vec![1.0, 0.0], vec![("dragon", vec![0.0, 1.0])]);

        let activated = activate_lorebook_entries(
            &[entry],
            &messages,
            2,
            2,
            10000,
            &token_service(),
            Some(&ctx),
        );
        assert!(
            activated.is_empty(),
            "semantic-only entry must not activate below threshold without a keyword hit"
        );
    }

    #[test]
    fn test_semantic_mode_keyword_hit_does_not_activate_when_indexed() {
        // Embeddings available + entry indexed + keyword present but vectors
        // dissimilar → semantic mode stays inactive (it requires the
        // semantic hit; keyword is only the fallback when unindexed).
        let entry = make_semantic_entry(
            "dragon",
            LorebookActivationMode::Semantic,
            0.9,
            LorebookActivation::CharacterOnly,
        );
        let messages = vec![make_test_message(
            MessageRole::Assistant,
            "the dragon appears",
        )];
        let ctx = semantic_ctx(vec![1.0, 0.0], vec![("dragon", vec![0.0, 1.0])]);

        let activated = activate_lorebook_entries(
            &[entry],
            &messages,
            2,
            2,
            10000,
            &token_service(),
            Some(&ctx),
        );
        assert!(
            activated.is_empty(),
            "semantic mode with indexed vector must require the semantic hit"
        );
    }

    #[test]
    fn test_semantic_mode_falls_back_to_keyword_when_not_indexed() {
        // Entry has a keyword hit but no vector — fail open to keyword.
        let entry = make_semantic_entry(
            "dragon",
            LorebookActivationMode::Semantic,
            0.6,
            LorebookActivation::CharacterOnly,
        );
        let messages = vec![make_test_message(
            MessageRole::Assistant,
            "the dragon appears",
        )];
        let ctx = semantic_ctx(vec![1.0, 0.0], vec![]);

        let activated = activate_lorebook_entries(
            &[entry],
            &messages,
            2,
            2,
            10000,
            &token_service(),
            Some(&ctx),
        );
        assert_eq!(
            activated.len(),
            1,
            "unindexed semantic entry falls back to keyword"
        );
        assert_eq!(activated[0].activation_reason.as_deref(), Some("keyword"));
    }

    #[test]
    fn test_semantic_mode_no_embeddings_fails_open() {
        // No semantic context at all — keyword semantics apply unchanged.
        let entry = make_semantic_entry(
            "dragon",
            LorebookActivationMode::Semantic,
            0.6,
            LorebookActivation::CharacterOnly,
        );
        let messages = vec![make_test_message(
            MessageRole::Assistant,
            "the dragon appears",
        )];

        let activated =
            activate_lorebook_entries(&[entry], &messages, 2, 2, 10000, &token_service(), None);
        assert_eq!(activated.len(), 1, "embeddings off → keyword fallback");
    }

    #[test]
    fn test_hybrid_mode_keyword_or_semantic() {
        let entry = make_semantic_entry(
            "dragon",
            LorebookActivationMode::Hybrid,
            0.6,
            LorebookActivation::CharacterOnly,
        );

        // No keyword, semantic hit → activates semantically.
        let messages = vec![make_test_message(
            MessageRole::Assistant,
            "A great wyrm circled overhead.",
        )];
        let ctx = semantic_ctx(vec![1.0, 0.0], vec![("dragon", vec![0.9, 0.1])]);
        let activated = activate_lorebook_entries(
            &[entry.clone()],
            &messages,
            2,
            2,
            10000,
            &token_service(),
            Some(&ctx),
        );
        assert_eq!(activated.len(), 1);
        assert_eq!(activated[0].activation_reason.as_deref(), Some("semantic"));

        // Keyword hit, no semantic context → activates on keyword.
        let messages = vec![make_test_message(
            MessageRole::Assistant,
            "the dragon appears",
        )];
        let activated =
            activate_lorebook_entries(&[entry], &messages, 2, 2, 10000, &token_service(), None);
        assert_eq!(activated.len(), 1);
        assert_eq!(activated[0].activation_reason.as_deref(), Some("keyword"));
    }

    #[test]
    fn test_semantic_secondary_keys_gate() {
        // Semantic hit but secondary keys absent → gated off.
        let mut entry = make_semantic_entry(
            "dragon",
            LorebookActivationMode::Hybrid,
            0.6,
            LorebookActivation::CharacterOnly,
        );
        entry.secondary_keys = vec!["wings".to_string()];
        let messages = vec![make_test_message(
            MessageRole::Assistant,
            "A great wyrm circled overhead.",
        )];
        let ctx = semantic_ctx(vec![1.0, 0.0], vec![("dragon", vec![0.9, 0.1])]);

        let activated = activate_lorebook_entries(
            &[entry],
            &messages,
            2,
            2,
            10000,
            &token_service(),
            Some(&ctx),
        );
        assert!(
            activated.is_empty(),
            "secondary keys gate semantic hits too"
        );
    }

    #[test]
    fn test_always_reason_reported() {
        let entry = make_semantic_entry(
            "dragon",
            LorebookActivationMode::Keyword,
            0.6,
            LorebookActivation::Always,
        );
        let messages = vec![make_test_message(MessageRole::User, "anything")];

        let activated =
            activate_lorebook_entries(&[entry], &messages, 2, 2, 10000, &token_service(), None);
        assert_eq!(activated.len(), 1);
        assert_eq!(activated[0].activation_reason.as_deref(), Some("always"));
    }

    #[test]
    fn test_keyword_reason_reported() {
        let entry = make_semantic_entry(
            "dragon",
            LorebookActivationMode::Keyword,
            0.6,
            LorebookActivation::CharacterOnly,
        );
        let messages = vec![make_test_message(
            MessageRole::Assistant,
            "the dragon appears",
        )];

        let activated =
            activate_lorebook_entries(&[entry], &messages, 2, 2, 10000, &token_service(), None);
        assert_eq!(activated.len(), 1);
        assert_eq!(activated[0].activation_reason.as_deref(), Some("keyword"));
    }

    #[test]
    fn test_build_scan_texts_role_filtering() {
        let messages = vec![
            make_test_message(MessageRole::User, "Hello THERE"),
            make_test_message(MessageRole::Assistant, "Well MET"),
        ];
        let texts = build_scan_texts(&messages, 2);
        assert!(texts.all.contains("hello there"));
        assert!(texts.all.contains("well met"));
        assert!(texts.character_only.contains("well met"));
        assert!(!texts.character_only.contains("hello there"));
        assert!(texts.user_only.contains("hello there"));
        assert!(!texts.user_only.contains("well met"));

        let shallow = build_scan_texts(&messages, 1);
        assert!(shallow.all.contains("well met"));
        assert!(!shallow.all.contains("hello there"));
    }

    // ── Activation eval (fixture: tests/fixtures/lorebook_activation_eval.json) ──

    const EVAL_FIXTURE: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/lorebook_activation_eval.json"
    );
    /// Every scene fits inside one scan window.
    const EVAL_SCAN_DEPTH: i32 = 8;
    const EVAL_RECURSION_DEPTH: i32 = 2;
    /// Large enough that budget enforcement never drops an entry.
    const EVAL_TOKEN_BUDGET: i64 = 100_000;
    /// Ground-truth bar for the opt-in local-model run.
    const EVAL_MIN_F1: f32 = 0.80;

    #[derive(serde::Deserialize)]
    struct EvalEntry {
        id: String,
        keys: Vec<String>,
        mode: LorebookActivationMode,
        #[serde(default)]
        threshold: Option<f32>,
        activation: LorebookActivation,
        content: String,
    }

    #[derive(serde::Deserialize)]
    struct EvalScene {
        id: String,
        #[serde(default)]
        name: String,
        messages: Vec<serde_json::Value>,
        expect_keyword: Vec<String>,
        expect_semantic: Vec<String>,
    }

    #[derive(serde::Deserialize)]
    struct EvalFixture {
        entries: Vec<EvalEntry>,
        scenes: Vec<EvalScene>,
    }

    fn eval_fixture() -> EvalFixture {
        let raw = std::fs::read_to_string(EVAL_FIXTURE).expect("eval fixture is readable");
        serde_json::from_str(&raw).expect("eval fixture is well formed")
    }

    fn eval_entries(fixture: &EvalFixture) -> Vec<LorebookEntry> {
        fixture
            .entries
            .iter()
            .map(|spec| {
                let mut entry = LorebookEntry::new("eval-lorebook".to_string());
                entry.id = spec.id.clone();
                entry.keys = spec.keys.clone();
                entry.content = spec.content.clone();
                entry.activation_mode = spec.mode;
                entry.activation_state = spec.activation;
                entry.semantic_threshold = spec.threshold.unwrap_or(0.6);
                entry
            })
            .collect()
    }

    fn eval_messages(scene: &EvalScene) -> Vec<DomainMessage> {
        scene
            .messages
            .iter()
            .enumerate()
            .map(|(index, m)| {
                DomainMessage::with_order(
                    format!("conv-{}", scene.id),
                    serde_json::from_value(m["role"].clone()).expect("valid role"),
                    m["content"].as_str().unwrap_or_default().to_string(),
                    index as i32,
                )
            })
            .collect()
    }

    fn activated_ids(
        entries: &[LorebookEntry],
        messages: &[DomainMessage],
        semantic: Option<&SemanticContext>,
    ) -> Vec<String> {
        let mut ids: Vec<String> = activate_lorebook_entries(
            entries,
            messages,
            EVAL_SCAN_DEPTH,
            EVAL_RECURSION_DEPTH,
            EVAL_TOKEN_BUDGET,
            &token_service(),
            semantic,
        )
        .into_iter()
        .map(|activated| activated.entry.id)
        .collect();
        ids.sort();
        ids
    }

    fn sorted(mut ids: Vec<String>) -> Vec<String> {
        ids.sort();
        ids
    }

    #[test]
    fn lorebook_eval_fixture_is_well_formed_and_keyword_leg_matches() {
        let fixture = eval_fixture();
        let known: std::collections::HashSet<&str> =
            fixture.entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(known.len(), fixture.entries.len(), "entry ids are unique");
        assert!(fixture.entries.len() >= 12 && fixture.scenes.len() >= 14);

        for entry in &fixture.entries {
            assert_ne!(
                entry.activation,
                LorebookActivation::Always,
                "{}: always-entries fire trivially",
                entry.id
            );
            match entry.mode {
                LorebookActivationMode::Keyword => {}
                LorebookActivationMode::Semantic | LorebookActivationMode::Hybrid => {
                    let threshold = entry.threshold.expect("semantic entries pin a threshold");
                    assert!(
                        (0.5..=0.7).contains(&threshold),
                        "{}: {threshold}",
                        entry.id
                    );
                }
            }
        }

        let entries = eval_entries(&fixture);
        let mut covered: std::collections::HashSet<String> = std::collections::HashSet::new();
        for scene in &fixture.scenes {
            for id in scene
                .expect_keyword
                .iter()
                .chain(scene.expect_semantic.iter())
            {
                assert!(
                    known.contains(id.as_str()),
                    "{}: unknown entry {id}",
                    scene.id
                );
            }
            covered.extend(scene.expect_semantic.iter().cloned());
            let messages = eval_messages(scene);
            assert!(
                messages.len() <= EVAL_SCAN_DEPTH as usize,
                "{}: scene must fit one scan window",
                scene.id
            );
            let got = activated_ids(&entries, &messages, None);
            assert_eq!(
                got,
                sorted(scene.expect_keyword.clone()),
                "{}: keyword leg",
                scene.id
            );
        }
        for entry in &fixture.entries {
            assert!(
                covered.contains(&entry.id),
                "{}: no scene expects this entry with embeddings",
                entry.id
            );
        }
    }

    /// Opt-in: downloads/loads bge-small-en-v1.5 and scores the fixture.
    /// Run with `cargo test -- --ignored lorebook_activation_eval --nocapture`.
    #[tokio::test]
    #[ignore = "downloads an ONNX model and runs local inference"]
    async fn lorebook_activation_eval_with_local_model() {
        use crate::ai::embeddings::EmbeddingRuntime;

        let fixture = eval_fixture();
        let entries = eval_entries(&fixture);
        let runtime = EmbeddingRuntime::new();
        let loaded = runtime
            .build_local("bge-small-en-v1.5")
            .await
            .expect("local model loads");

        // Documents (entries) are embedded bare; the scan window is a query.
        let mut vectors = HashMap::new();
        for entry in &entries {
            vectors.insert(
                entry.id.clone(),
                loaded.embedder.embed_text(&entry.content).await.unwrap(),
            );
        }
        let mut queries = HashMap::new();
        for scene in &fixture.scenes {
            let texts = build_scan_texts(&eval_messages(scene), EVAL_SCAN_DEPTH);
            let query = loaded.embed_query(&texts.all).await.unwrap();
            queries.insert(scene.id.clone(), query);
        }

        fn metrics(tp: usize, false_neg: usize, false_pos: usize) -> (f32, f32, f32) {
            let precision = tp as f32 / (tp + false_pos).max(1) as f32;
            let recall = tp as f32 / (tp + false_neg).max(1) as f32;
            let f1 = if precision + recall == 0.0 {
                0.0
            } else {
                2.0 * precision * recall / (precision + recall)
            };
            (precision, recall, f1)
        }

        let score = |entries: &[LorebookEntry]| -> (usize, usize, usize, Vec<String>) {
            let (mut tp, mut false_neg, mut false_pos) = (0, 0, 0);
            let mut report = Vec::new();
            for scene in &fixture.scenes {
                let ctx = SemanticContext {
                    query_all: queries[&scene.id].clone(),
                    query_character_only: None,
                    query_user_only: None,
                    vectors: vectors.clone(),
                };
                let got = activated_ids(entries, &eval_messages(scene), Some(&ctx));
                let expected: std::collections::HashSet<&String> =
                    scene.expect_semantic.iter().collect();
                let got_set: std::collections::HashSet<&String> = got.iter().collect();
                let missed: Vec<String> = expected
                    .difference(&got_set)
                    .map(|id| {
                        let similarity =
                            cosine_similarity(&vectors[id.as_str()], &queries[&scene.id]);
                        format!("{id} ({similarity:.2})")
                    })
                    .collect();
                let extra: Vec<String> = got_set
                    .difference(&expected)
                    .map(|id| {
                        let similarity =
                            cosine_similarity(&vectors[id.as_str()], &queries[&scene.id]);
                        format!("{id} ({similarity:.2})")
                    })
                    .collect();
                tp += expected.intersection(&got_set).count();
                false_neg += missed.len();
                false_pos += extra.len();
                if !missed.is_empty() || !extra.is_empty() {
                    report.push(format!(
                        "  {} ({}): missed [{}] extra [{}]",
                        scene.id,
                        scene.name,
                        missed.join(", "),
                        extra.join(", ")
                    ));
                }
            }
            (tp, false_neg, false_pos, report)
        };

        let (tp, false_neg, false_pos, report) = score(&entries);
        let (precision, recall, f1) = metrics(tp, false_neg, false_pos);
        println!(
            "\nLorebook activation eval — bge-small-en-v1.5 ({} scenes)",
            fixture.scenes.len()
        );
        for line in &report {
            println!("{line}");
        }
        println!(
            "default thresholds: TP {tp} FN {false_neg} FP {false_pos} · precision {precision:.2} recall {recall:.2} F1 {f1:.2}"
        );

        // Sweep a uniform threshold to justify (or adjust) the 0.6 default.
        println!("\nthreshold sweep (uniform across semantic/hybrid entries):");
        let mut step: f32 = 0.40;
        while step <= 0.8001 {
            let swept: Vec<LorebookEntry> = entries
                .iter()
                .cloned()
                .map(|mut e| {
                    if e.activation_mode != LorebookActivationMode::Keyword {
                        e.semantic_threshold = (step * 100.0).round() / 100.0;
                    }
                    e
                })
                .collect();
            let (tp, false_neg, false_pos, _) = score(&swept);
            let (precision, recall, f1) = metrics(tp, false_neg, false_pos);
            println!(
                "  {step:.2}  F1 {f1:.2}  (P {precision:.2} R {recall:.2})  FP {false_pos}  FN {false_neg}"
            );
            step += 0.05;
        }

        assert!(f1 >= EVAL_MIN_F1, "F1 {f1:.2} < {EVAL_MIN_F1}");
    }
}
