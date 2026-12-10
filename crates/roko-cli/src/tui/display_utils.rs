//! Shared display helpers for TUI views and widgets.
//!
//! Consolidates `shorten_model`, `display_model`, `event_model_slug`, and
//! `truncate` which were previously copy-pasted across 10+ TUI source files,
//! and holds the character-safe cuts (`head_chars`, `tail_chars`) for text
//! that is not ASCII-only.

/// Shorten a model slug for compact display.
///
/// Strips common prefixes/infixes (`claude-`, `gpt-`, `-codex`, etc.) so the
/// model fits into narrow table columns.
pub fn shorten_model(slug: &str) -> String {
    slug.replace("claude-", "")
        .replace("gpt-", "")
        .replace("-codex", "c")
        .replace("-mini", "m")
        .replace("sonnet-", "s")
        .replace("opus-", "o")
        .replace("haiku-", "h")
}

/// Human-friendly model name for display, handling `None`/empty/sentinel values.
///
/// Returns an em-dash for missing/empty/sentinel values so the TUI shows a
/// clear placeholder rather than a misleading label.
pub fn display_model(model: Option<&str>) -> String {
    match model {
        None | Some("") | Some("-") | Some("unknown-model") => "\u{2014}".to_string(),
        Some(m) => shorten_model(m),
    }
}

/// Extract the effective model identifier from an efficiency event.
///
/// Prefers `model_used` (the resolved model the backend actually routed to)
/// over `model` (the requested model), falling back to `"unknown"`.
pub fn event_model_slug(event: &roko_learn::efficiency::AgentEfficiencyEvent) -> String {
    let used = event.model_used.trim();
    let model = event.model.trim();
    if !used.is_empty() {
        used.to_string()
    } else if !model.is_empty() {
        model.to_string()
    } else {
        "unknown".to_string()
    }
}

/// Truncate a string to at most `max` characters, appending an ellipsis when
/// truncated. UTF-8 safe — counts by `char`, not by byte.
pub fn truncate(s: &str, max: usize) -> String {
    let char_count = s.chars().count();
    if char_count <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    if max <= 1 {
        return "\u{2026}".to_string();
    }
    let keep = max - 1;
    let truncated: String = s.chars().take(keep).collect();
    format!("{truncated}\u{2026}")
}

/// The first `max` characters of `s`, or all of it when it is shorter.
///
/// Model names, task titles, paths and agent output are any text, so a cut
/// at a fixed byte offset can land inside a multi-byte character, and
/// slicing a `str` there panics. Cut such text with this or [`tail_chars`].
pub fn head_chars(s: &str, max: usize) -> &str {
    s.char_indices()
        .nth(max)
        .map_or(s, |(index, _)| &s[..index])
}

/// The last `max` characters of `s`, or all of it when it is shorter.
pub fn tail_chars(s: &str, max: usize) -> &str {
    if max == 0 {
        return "";
    }
    s.char_indices()
        .rev()
        .nth(max - 1)
        .map_or(s, |(index, _)| &s[index..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shorten_model_strips_prefixes() {
        assert_eq!(shorten_model("claude-sonnet-4-20250514"), "s4-20250514");
        assert_eq!(shorten_model("gpt-4o-mini"), "4om");
        assert_eq!(shorten_model("claude-haiku-4-5"), "h4-5");
    }

    #[test]
    fn display_model_handles_sentinels() {
        assert_eq!(display_model(None), "\u{2014}");
        assert_eq!(display_model(Some("")), "\u{2014}");
        assert_eq!(display_model(Some("-")), "\u{2014}");
        assert_eq!(display_model(Some("unknown-model")), "\u{2014}");
        assert_eq!(display_model(Some("claude-opus-4-6")), "o4-6");
    }

    #[test]
    fn event_model_slug_prefers_resolved_then_requested() {
        let mut event = roko_learn::efficiency::AgentEfficiencyEvent::default();
        event.model = "requested-model".to_string();
        event.model_used = "resolved-model".to_string();
        assert_eq!(event_model_slug(&event), "resolved-model");

        // Rows without a resolved model fall back to the requested slug.
        event.model_used.clear();
        assert_eq!(event_model_slug(&event), "requested-model");

        event.model.clear();
        assert_eq!(event_model_slug(&event), "unknown");
    }

    #[test]
    fn truncate_ascii() {
        assert_eq!(truncate("hello", 10), "hello");
        assert_eq!(truncate("hello world", 8), "hello w\u{2026}");
        assert_eq!(truncate("ab", 2), "ab");
        assert_eq!(truncate("abcdef", 1), "\u{2026}");
        assert_eq!(truncate("abcdef", 3), "ab\u{2026}");
    }

    #[test]
    fn truncate_utf8_safe() {
        // Multi-byte characters must not panic.
        let s = "caf\u{00e9} r\u{00e9}sum\u{00e9}";
        let t = truncate(s, 6);
        assert_eq!(t, "caf\u{00e9} \u{2026}");
    }

    #[test]
    fn head_and_tail_chars_cut_between_characters() {
        assert_eq!(head_chars("caf\u{00e9}s", 4), "caf\u{00e9}");
        assert_eq!(head_chars("caf\u{00e9}", 9), "caf\u{00e9}");
        assert_eq!(head_chars("caf\u{00e9}", 0), "");
        assert_eq!(tail_chars("\u{00e9}t\u{00e9}s", 3), "t\u{00e9}s");
        assert_eq!(tail_chars("\u{00e9}t\u{00e9}", 9), "\u{00e9}t\u{00e9}");
        assert_eq!(tail_chars("\u{00e9}t\u{00e9}", 0), "");
    }
}
