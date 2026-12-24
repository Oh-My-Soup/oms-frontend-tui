//! `:emoji:` shortcode completion and inline replacement (`P0-22`).

use crate::slash::subsequence_score;

/// Maximum emoji suggestions displayed in the completion popup.
const MAX_EMOJI_SUGGESTIONS: usize = 12;

/// Curated `:shortcode:` -> Unicode emoji table covering developer, status, and chat staples.
pub const EMOJI_SHORTCODES: &[(&str, &str)] = &[
    ("100", "💯"),
    ("alarm_clock", "⏰"),
    ("art", "🎨"),
    ("bell", "🔔"),
    ("book", "📖"),
    ("bookmark", "🔖"),
    ("boom", "💥"),
    ("brain", "🧠"),
    ("bug", "🐛"),
    ("bulb", "💡"),
    ("calendar", "📅"),
    ("chart", "📈"),
    ("check", "✔"),
    ("checkmark", "✅"),
    ("clap", "👏"),
    ("clipboard", "📋"),
    ("clock", "🕒"),
    ("cloud", "☁"),
    ("coffee", "☕"),
    ("compass", "🧭"),
    ("computer", "💻"),
    ("construction", "🚧"),
    ("crab", "🦀"),
    ("cross", "❌"),
    ("crown", "👑"),
    ("crystal_ball", "🔮"),
    ("dart", "🎯"),
    ("earth", "🌍"),
    ("exclamation", "❗"),
    ("eyes", "👀"),
    ("file", "📄"),
    ("fire", "🔥"),
    ("flag", "🚩"),
    ("folder", "📁"),
    ("gear", "⚙"),
    ("gem", "💎"),
    ("ghost", "👻"),
    ("gift", "🎁"),
    ("globe", "🌐"),
    ("green_circle", "🟢"),
    ("hammer", "🔨"),
    ("heart", "❤"),
    ("hourglass", "⏳"),
    ("house", "🏠"),
    ("inbox", "📥"),
    ("info", "ℹ"),
    ("joy", "😂"),
    ("key", "🔑"),
    ("label", "🏷"),
    ("laughing", "😆"),
    ("leaf", "🍃"),
    ("link", "🔗"),
    ("lock", "🔒"),
    ("mag", "🔍"),
    ("mail", "✉"),
    ("megaphone", "📣"),
    ("memo", "📝"),
    ("microscope", "🔬"),
    ("minus", "➖"),
    ("moneybag", "💰"),
    ("muscle", "💪"),
    ("music", "🎵"),
    ("nerd", "🤓"),
    ("new", "🆕"),
    ("no_entry", "⛔"),
    ("ok", "👌"),
    ("package", "📦"),
    ("paperclip", "📎"),
    ("party", "🥳"),
    ("pencil", "✏"),
    ("pin", "📌"),
    ("pizza", "🍕"),
    ("plus", "➕"),
    ("point_right", "👉"),
    ("pray", "🙏"),
    ("pushpin", "📌"),
    ("question", "❓"),
    ("rainbow", "🌈"),
    ("recycle", "♻"),
    ("red_circle", "🔴"),
    ("repeat", "🔁"),
    ("robot", "🤖"),
    ("rocket", "🚀"),
    ("salute", "🫡"),
    ("scales", "⚖"),
    ("scissors", "✂"),
    ("scroll", "📜"),
    ("seedling", "🌱"),
    ("shield", "🛡"),
    ("ship", "🚢"),
    ("skull", "💀"),
    ("sleeping", "😴"),
    ("smile", "😄"),
    ("sob", "😭"),
    ("soup", "🍜"),
    ("sparkles", "✨"),
    ("speech_balloon", "💬"),
    ("star", "⭐"),
    ("stethoscope", "🩺"),
    ("stop_sign", "🛑"),
    ("sunglasses", "😎"),
    ("tada", "🎉"),
    ("target", "🎯"),
    ("telescope", "🔭"),
    ("terminal", "🖥"),
    ("test_tube", "🧪"),
    ("thinking", "🤔"),
    ("thumbsdown", "👎"),
    ("thumbsup", "👍"),
    ("toolbox", "🧰"),
    ("tools", "🛠"),
    ("trash", "🗑"),
    ("tree", "🌳"),
    ("trophy", "🏆"),
    ("truck", "🚚"),
    ("unlock", "🔓"),
    ("warning", "⚠"),
    ("wave", "👋"),
    ("white_check_mark", "✅"),
    ("wink", "😉"),
    ("wrench", "🔧"),
    ("x", "❌"),
    ("yellow_circle", "🟡"),
    ("zap", "⚡"),
];

/// Active `:query` shortcode prefix detected at the composer caret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveEmojiQuery {
    pub token_start: usize,
    pub token_end: usize,
    pub query: String,
}

/// One emoji suggestion entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmojiSuggestion {
    pub shortcode: &'static str,
    pub glyph: &'static str,
}

/// Look up an exact `:shortcode:` name (case-insensitive).
pub fn lookup_emoji_shortcode(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    EMOJI_SHORTCODES
        .iter()
        .find(|(code, _)| *code == lower)
        .map(|(_, glyph)| *glyph)
}

/// Detect an open `:query` emoji prefix at `cursor_byte` (ignoring URLs like `https://` and
/// namespace tokens like `std::` or `@m:foo`).
pub fn parse_emoji_at_cursor(text: &str, cursor_byte: usize) -> Option<ActiveEmojiQuery> {
    let clamped = cursor_byte.min(text.len());
    let before = text.get(..clamped)?;
    let line_start = before.rfind('\n').map_or(0, |newline| newline + 1);
    let line_prefix = before.get(line_start..)?;

    let rel_token_start = line_prefix
        .char_indices()
        .rev()
        .find(|(_, ch)| ch.is_whitespace() || matches!(ch, '(' | '[' | '{' | ',' | ';'))
        .map_or(0, |(idx, ch)| idx.saturating_add(ch.len_utf8()));
    let token = line_prefix.get(rel_token_start..)?;
    let query = token.strip_prefix(':')?;
    if query.is_empty()
        || !query
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    {
        return None;
    }

    Some(ActiveEmojiQuery {
        token_start: line_start.saturating_add(rel_token_start),
        token_end: clamped,
        query: query.to_ascii_lowercase(),
    })
}

/// Try an inline `:shortcode:` replacement right after the user typed a closing `:`.
///
/// Returns `(replace_start_byte, emoji_glyph)` when the token ending at `cursor_byte` is a valid
/// closed `:name:` shortcode at a word boundary.
pub fn try_inline_emoji_replace(text: &str, cursor_byte: usize) -> Option<(usize, &'static str)> {
    let clamped = cursor_byte.min(text.len());
    let before = text.get(..clamped)?;
    let without_close = before.strip_suffix(':')?;
    let active = parse_emoji_at_cursor(without_close, without_close.len())?;
    let glyph = lookup_emoji_shortcode(&active.query)?;
    Some((active.token_start, glyph))
}

/// Rank emoji shortcode suggestions matching `active`.
pub fn emoji_suggestions(active: &ActiveEmojiQuery) -> Vec<EmojiSuggestion> {
    let mut scored: Vec<(i64, usize, EmojiSuggestion)> = Vec::new();
    for (idx, &(shortcode, glyph)) in EMOJI_SHORTCODES.iter().enumerate() {
        if let Some(score) = subsequence_score(&active.query, shortcode) {
            scored.push((score, idx, EmojiSuggestion { shortcode, glyph }));
        }
    }
    scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    scored
        .into_iter()
        .take(MAX_EMOJI_SUGGESTIONS)
        .map(|(_, _, item)| item)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emoji_shortcodes_suggest_and_inline_replace_at_word_boundaries() {
        let query = parse_emoji_at_cursor("ship it :roc", 12).expect(":roc");
        let hits = emoji_suggestions(&query);
        assert_eq!(hits[0].shortcode, "rocket");
        assert_eq!(hits[0].glyph, "🚀");

        assert_eq!(
            try_inline_emoji_replace("great :fire:", 12),
            Some((6, "🔥"))
        );
        // Must not trigger inside URLs or Rust paths
        assert_eq!(parse_emoji_at_cursor("https://example.com", 19), None);
        assert_eq!(parse_emoji_at_cursor("std::vec", 8), None);
        assert_eq!(parse_emoji_at_cursor("@m:opus", 7), None);
    }
}
