use serde::{Deserialize, Serialize};

/// User-facing reasoning intensity for a model. This is the subset of Animist's
/// `Effort` values that maps onto every supported provider; token budgets and
/// `minimal` are deliberately left out.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThinkingLevel {
    /// Disables reasoning where the model allows it.
    #[default]
    Off,
    /// Lets the model allocate its own reasoning budget.
    Adaptive,
    Low,
    Medium,
    High,
    XHigh,
    Max,
}

impl ThinkingLevel {
    /// Fixed-intensity levels in ascending order (excludes `Off`/`Adaptive`).
    pub const EFFORTS: [ThinkingLevel; 5] = [
        ThinkingLevel::Low,
        ThinkingLevel::Medium,
        ThinkingLevel::High,
        ThinkingLevel::XHigh,
        ThinkingLevel::Max,
    ];

    pub fn is_effort(self) -> bool {
        matches!(
            self,
            ThinkingLevel::Low
                | ThinkingLevel::Medium
                | ThinkingLevel::High
                | ThinkingLevel::XHigh
                | ThinkingLevel::Max
        )
    }

    /// Wire/serialised form (matches serde's lowercase output).
    pub fn as_str(self) -> &'static str {
        match self {
            ThinkingLevel::Off => "off",
            ThinkingLevel::Adaptive => "adaptive",
            ThinkingLevel::Low => "low",
            ThinkingLevel::Medium => "medium",
            ThinkingLevel::High => "high",
            ThinkingLevel::XHigh => "xhigh",
            ThinkingLevel::Max => "max",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ThinkingLevel::Off => "Off",
            ThinkingLevel::Adaptive => "Auto",
            ThinkingLevel::Low => "Low",
            ThinkingLevel::Medium => "Medium",
            ThinkingLevel::High => "High",
            ThinkingLevel::XHigh => "Extra high",
            ThinkingLevel::Max => "Max",
        }
    }
}

impl std::fmt::Display for ThinkingLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for ThinkingLevel {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "off" => Ok(ThinkingLevel::Off),
            "adaptive" | "auto" => Ok(ThinkingLevel::Adaptive),
            "low" => Ok(ThinkingLevel::Low),
            "medium" => Ok(ThinkingLevel::Medium),
            "high" => Ok(ThinkingLevel::High),
            "xhigh" => Ok(ThinkingLevel::XHigh),
            "max" => Ok(ThinkingLevel::Max),
            _ => Err(format!("Unknown thinking level: {s}")),
        }
    }
}

/// Reasoning capability of one model entry plus the user's default for it.
/// Populated from the provider's model listing where reported (Anthropic, oMLX)
/// and set manually otherwise (local Ollama / llama.cpp, compatible proxies).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelThinking {
    pub supported: bool,
    /// The model refuses to answer without reasoning (e.g. R1-style models).
    pub required: bool,
    /// Efforts the model accepts.
    pub efforts: Vec<ThinkingLevel>,
    /// Level used when a conversation has no override of its own.
    #[serde(default)]
    pub default: ThinkingLevel,
}

impl ModelThinking {
    /// Capability assumed when a user enables reasoning on a model whose
    /// listing doesn't report it: the three efforts every provider accepts.
    pub fn manual(default: ThinkingLevel) -> Self {
        Self {
            supported: true,
            required: false,
            efforts: vec![
                ThinkingLevel::Low,
                ThinkingLevel::Medium,
                ThinkingLevel::High,
            ],
            default,
        }
    }

    pub fn supports(&self, level: ThinkingLevel) -> bool {
        self.efforts.contains(&level)
    }
}

/// Outcome of resolving a requested level against a model's capability.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThinkingResolution {
    pub level: ThinkingLevel,
    /// Why the resolved level differs from what was asked for.
    pub note: Option<String>,
}

/// Resolves the level to send for a conversation. `requested` is the
/// conversation's override or the model's default (already folded together).
/// Never fails: Animist rejects unsupported efforts outright, and a turn should
/// not die over this — clamp instead and tell the user.
pub fn resolve_thinking_level(
    requested: Option<ThinkingLevel>,
    capability: Option<&ModelThinking>,
) -> ThinkingResolution {
    let wanted = requested.unwrap_or_default();

    let Some(cap) = capability.filter(|c| c.supported) else {
        return clamped(
            ThinkingLevel::Off,
            (wanted != ThinkingLevel::Off)
                .then(|| "This model doesn't report reasoning support; thinking is off.".into()),
        );
    };

    if cap.required && wanted == ThinkingLevel::Off {
        return clamped(
            ThinkingLevel::Adaptive,
            Some("This model always reasons; using its own default level.".into()),
        );
    }

    if !wanted.is_effort() || cap.supports(wanted) {
        return clamped(wanted, None);
    }
    if cap.efforts.is_empty() {
        return clamped(
            ThinkingLevel::Adaptive,
            Some(format!(
                "{} isn't reported for this model; letting it decide.",
                wanted.label()
            )),
        );
    }

    // Highest supported level at or below the request; otherwise the lowest above it.
    let below = cap.efforts.iter().copied().filter(|e| *e <= wanted).max();
    let nearest = below.or_else(|| cap.efforts.iter().copied().min());
    let note = nearest.map(|level| {
        if level > wanted {
            format!(
                "This model's lowest reasoning level is {}; using {}.",
                level.label(),
                level.label()
            )
        } else if cap.efforts.iter().any(|e| *e > wanted) {
            // Higher levels exist, so this is a gap in the model's ladder
            // (e.g. GLM offers low/high/max but not medium), not a ceiling.
            format!(
                "{} isn't offered by this model; using {}.",
                wanted.label(),
                level.label()
            )
        } else {
            format!(
                "This model supports up to {}; using {}.",
                level.label(),
                level.label()
            )
        }
    });
    clamped(nearest.unwrap_or(ThinkingLevel::Adaptive), note)
}

fn clamped(level: ThinkingLevel, note: Option<String>) -> ThinkingResolution {
    ThinkingResolution { level, note }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cap(efforts: &[ThinkingLevel]) -> ModelThinking {
        ModelThinking {
            supported: true,
            required: false,
            efforts: efforts.to_vec(),
            default: ThinkingLevel::Off,
        }
    }

    #[test]
    fn unknown_capability_is_off_unless_asked_otherwise() {
        assert_eq!(resolve_thinking_level(None, None).level, ThinkingLevel::Off);
        let r = resolve_thinking_level(Some(ThinkingLevel::High), None);
        assert_eq!(r.level, ThinkingLevel::Off);
        assert!(r.note.is_some());
    }

    #[test]
    fn unsupported_capability_is_off() {
        let mut c = cap(&[]);
        c.supported = false;
        assert_eq!(
            resolve_thinking_level(Some(ThinkingLevel::Low), Some(&c)).level,
            ThinkingLevel::Off
        );
    }

    #[test]
    fn required_model_never_gets_off() {
        let mut c = cap(&[ThinkingLevel::Low, ThinkingLevel::High]);
        c.required = true;
        let r = resolve_thinking_level(Some(ThinkingLevel::Off), Some(&c));
        assert_eq!(r.level, ThinkingLevel::Adaptive);
        assert!(r.note.is_some());
    }

    #[test]
    fn supported_effort_passes_through() {
        let c = cap(&[
            ThinkingLevel::Low,
            ThinkingLevel::Medium,
            ThinkingLevel::High,
        ]);
        assert_eq!(
            resolve_thinking_level(Some(ThinkingLevel::High), Some(&c)).level,
            ThinkingLevel::High
        );
        assert_eq!(
            resolve_thinking_level(Some(ThinkingLevel::Adaptive), Some(&c)).level,
            ThinkingLevel::Adaptive
        );
        assert_eq!(
            resolve_thinking_level(Some(ThinkingLevel::Off), Some(&c)).level,
            ThinkingLevel::Off
        );
    }

    #[test]
    fn unsupported_effort_steps_down_to_highest_below() {
        let c = cap(&[
            ThinkingLevel::Low,
            ThinkingLevel::Medium,
            ThinkingLevel::High,
        ]);
        let r = resolve_thinking_level(Some(ThinkingLevel::Max), Some(&c));
        assert_eq!(r.level, ThinkingLevel::High);
        assert!(r.note.as_deref().unwrap().contains("up to High"));
    }

    #[test]
    fn unsupported_effort_steps_up_when_only_higher_exists() {
        let c = cap(&[ThinkingLevel::High]);
        let r = resolve_thinking_level(Some(ThinkingLevel::Low), Some(&c));
        assert_eq!(r.level, ThinkingLevel::High);
        assert!(r.note.as_deref().unwrap().contains("lowest"));
    }

    #[test]
    fn gap_in_effort_ladder_says_not_offered() {
        // GLM-style ladder: low / high / max, no medium.
        let c = cap(&[ThinkingLevel::Low, ThinkingLevel::High, ThinkingLevel::Max]);
        let r = resolve_thinking_level(Some(ThinkingLevel::Medium), Some(&c));
        assert_eq!(r.level, ThinkingLevel::Low);
        assert!(r.note.as_deref().unwrap().contains("isn't offered"));
    }

    #[test]
    fn empty_effort_list_falls_back_to_adaptive() {
        let c = cap(&[]);
        let r = resolve_thinking_level(Some(ThinkingLevel::Medium), Some(&c));
        assert_eq!(r.level, ThinkingLevel::Adaptive);
        assert!(r.note.is_some());
    }

    #[test]
    fn manual_capability_defaults_to_common_efforts() {
        let c = ModelThinking::manual(ThinkingLevel::Medium);
        assert!(c.supported && !c.required);
        assert_eq!(c.default, ThinkingLevel::Medium);
        assert_eq!(
            c.efforts,
            vec![
                ThinkingLevel::Low,
                ThinkingLevel::Medium,
                ThinkingLevel::High
            ]
        );
    }

    #[test]
    fn serde_is_lowercase() {
        assert_eq!(
            serde_json::to_string(&ThinkingLevel::XHigh).unwrap(),
            "\"xhigh\""
        );
        assert_eq!(
            serde_json::to_string(&ThinkingLevel::Adaptive).unwrap(),
            "\"adaptive\""
        );
        let c: ModelThinking =
            serde_json::from_str(r#"{"supported":true,"required":false,"efforts":["low","high"]}"#)
                .unwrap();
        assert_eq!(c.default, ThinkingLevel::Off);
    }
}
