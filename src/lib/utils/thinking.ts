import type { ModelThinking, ThinkingLevel } from "$lib/types";

/** Fixed-intensity levels in ascending order (excludes off/adaptive). */
export const THINKING_EFFORTS: readonly ThinkingLevel[] = [
  "low",
  "medium",
  "high",
  "xhigh",
  "max",
];

export function isThinkingEffort(level: ThinkingLevel): boolean {
  return THINKING_EFFORTS.includes(level);
}

export function thinkingLabel(level: ThinkingLevel): string {
  switch (level) {
    case "off":
      return "Off";
    case "adaptive":
      return "Auto";
    case "low":
      return "Low";
    case "medium":
      return "Medium";
    case "high":
      return "High";
    case "xhigh":
      return "Extra high";
    case "max":
      return "Max";
  }
}

/** Rank by intensity, used for stepping down to the nearest supported effort. */
const RANK: Record<ThinkingLevel, number> = {
  off: 0,
  adaptive: 0,
  low: 1,
  medium: 2,
  high: 3,
  xhigh: 4,
  max: 5,
};

export interface ThinkingResolution {
  /** Level that will be sent (mirrors the backend's clamping). */
  level: ThinkingLevel;
  /** Why it differs from what was asked for. */
  note: string | null;
}

/** Mirrors `resolve_thinking_level` in `domain/thinking.rs`: clamp, never fail. */
export function resolveThinkingLevel(
  requested: ThinkingLevel | null | undefined,
  capability: ModelThinking | null | undefined,
): ThinkingResolution {
  const wanted = requested ?? "off";
  const cap = capability?.supported ? capability : undefined;
  if (!cap) {
    return {
      level: "off",
      note:
        wanted !== "off"
          ? "This model doesn't report reasoning support; thinking is off."
          : null,
    };
  }
  if (cap.required && wanted === "off") {
    return {
      level: "adaptive",
      note: "This model always reasons; using its own default level.",
    };
  }
  if (!isThinkingEffort(wanted) || cap.efforts.includes(wanted)) {
    return { level: wanted, note: null };
  }
  if (cap.efforts.length === 0) {
    return {
      level: "adaptive",
      note: `${thinkingLabel(wanted)} isn't reported for this model; letting it decide.`,
    };
  }
  const below = cap.efforts.filter((e) => RANK[e] <= RANK[wanted]);
  const nearest =
    below.length > 0
      ? below.reduce((a, b) => (RANK[a] >= RANK[b] ? a : b))
      : cap.efforts.reduce((a, b) => (RANK[a] <= RANK[b] ? a : b));
  let note: string;
  if (RANK[nearest] > RANK[wanted]) {
    note = `This model's lowest reasoning level is ${thinkingLabel(nearest)}; using ${thinkingLabel(nearest)}.`;
  } else if (cap.efforts.some((e) => RANK[e] > RANK[wanted])) {
    // Higher levels exist, so this is a gap in the model's ladder
    // (e.g. GLM offers low/high/max but not medium), not a ceiling.
    note = `${thinkingLabel(wanted)} isn't offered by this model; using ${thinkingLabel(nearest)}.`;
  } else {
    note = `This model supports up to ${thinkingLabel(nearest)}; using ${thinkingLabel(nearest)}.`;
  }
  return { level: nearest, note };
}

/** Levels worth offering for a model: off (unless required), auto, and the
 *  efforts it reports. Unknown/unsupported models get off only. */
export function thinkingOptions(
  capability: ModelThinking | null | undefined,
): ThinkingLevel[] {
  if (!capability?.supported) return ["off"];
  const efforts = THINKING_EFFORTS.filter((e) =>
    capability.efforts.includes(e),
  );
  return [
    ...(capability.required ? [] : ["off" as const]),
    "adaptive",
    ...efforts,
  ];
}
