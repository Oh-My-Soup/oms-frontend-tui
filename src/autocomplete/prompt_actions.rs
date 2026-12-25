//! `#` prompt actions (`#copy`, `#undo`, `#start`, `#end`) and `#<num>` PR/issue refs.

use crate::{slash::subsequence_score, tsp::sanitize_single_line};

/// Built-in `#` prompt action or `#<num>` reference completion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptActionKind {
    /// Copy the current composer draft (or line) to the clipboard (`#copy`).
    Copy,
    /// Undo the most recent composer mutation (`#undo`).
    Undo,
    /// Jump caret to the beginning of the composer message (`#start`).
    Start,
    /// Jump caret to the end of the composer message (`#end`).
    End,
    /// Expand `#<num>` into a `pr://<num>` or `issue://<num>` reference.
    Reference { scheme: &'static str, number: u64 },
}

/// Host-provided `#<num>` reference title metadata (optional).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefCandidate {
    pub scheme: &'static str,
    pub number: u64,
    pub title: String,
}

impl RefCandidate {
    /// Construct a sanitized PR or issue reference candidate.
    pub fn new(scheme: &'static str, number: u64, title: impl AsRef<str>) -> Self {
        Self {
            scheme,
            number,
            title: sanitize_single_line(title.as_ref()),
        }
    }
}

/// Active `#` query located directly at the composer caret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveHashQuery {
    pub token_start: usize,
    pub token_end: usize,
    pub query: String,
}

/// Resolved suggestion for `#` actions or `#<num>` references.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HashSuggestion {
    pub label: String,
    pub completion: String,
    pub description: String,
    pub unicode_glyph: &'static str,
    pub ascii_glyph: &'static str,
    pub kind: PromptActionKind,
}

/// Detect a `#` prompt action or `#<num>` reference token at `cursor_byte`.
pub fn parse_hash_at_cursor(text: &str, cursor_byte: usize) -> Option<ActiveHashQuery> {
    let clamped = cursor_byte.min(text.len());
    let before = text.get(..clamped)?;
    let line_start = before.rfind('\n').map_or(0, |newline| newline + 1);
    let line_prefix = before.get(line_start..)?;

    let rel_token_start = line_prefix
        .char_indices()
        .rev()
        .find(|(_, ch)| ch.is_whitespace() || matches!(ch, '(' | '[' | '{' | ','))
        .map_or(0, |(idx, ch)| idx.saturating_add(ch.len_utf8()));
    let token = line_prefix.get(rel_token_start..)?;
    let query = token.strip_prefix('#')?;

    // Reject Markdown headings (`# ` with trailing space already stopped above, or `##` headings).
    if query.starts_with('#') {
        return None;
    }

    Some(ActiveHashQuery {
        token_start: line_start.saturating_add(rel_token_start),
        token_end: clamped,
        query: query.to_owned(),
    })
}

const BUILTIN_PROMPT_ACTIONS: &[(&str, &str, &str, &str, PromptActionKind)] = &[
    (
        "#copy",
        "Copy current draft to clipboard",
        "📎",
        "[C]",
        PromptActionKind::Copy,
    ),
    (
        "#undo",
        "Undo last composer edit",
        "↶",
        "[U]",
        PromptActionKind::Undo,
    ),
    (
        "#start",
        "Move caret to start of draft",
        "⇤",
        "[^]",
        PromptActionKind::Start,
    ),
    (
        "#end",
        "Move caret to end of draft",
        "⇥",
        "[$]",
        PromptActionKind::End,
    ),
];

/// Compute `#` prompt action suggestions (`#copy`, `#undo`, `#start`, `#end`) and `#<num>` refs.
pub fn hash_suggestions(
    active: &ActiveHashQuery,
    known_refs: &[RefCandidate],
) -> Vec<HashSuggestion> {
    // 1. Numeric `#<num>` references (`#42` -> `pr://42`, `issue://42`, plus host metadata)
    if !active.query.is_empty() && active.query.chars().all(|ch| ch.is_ascii_digit()) {
        let Ok(number) = active.query.parse::<u64>() else {
            return Vec::new();
        };
        let mut results = Vec::new();
        for known in known_refs.iter().filter(|item| item.number == number) {
            results.push(HashSuggestion {
                label: format!("{}://{number}", known.scheme),
                completion: format!("{}://{number} ", known.scheme),
                description: sanitize_single_line(&known.title),
                unicode_glyph: if known.scheme == "pr" { "🔀" } else { "🐞" },
                ascii_glyph: if known.scheme == "pr" { "[PR]" } else { "[#]" },
                kind: PromptActionKind::Reference {
                    scheme: known.scheme,
                    number,
                },
            });
        }
        if results.is_empty() {
            results.push(HashSuggestion {
                label: format!("pr://{number}"),
                completion: format!("pr://{number} "),
                description: format!("Reference pull request #{number}"),
                unicode_glyph: "🔀",
                ascii_glyph: "[PR]",
                kind: PromptActionKind::Reference {
                    scheme: "pr",
                    number,
                },
            });
            results.push(HashSuggestion {
                label: format!("issue://{number}"),
                completion: format!("issue://{number} "),
                description: format!("Reference issue #{number}"),
                unicode_glyph: "🐞",
                ascii_glyph: "[#]",
                kind: PromptActionKind::Reference {
                    scheme: "issue",
                    number,
                },
            });
        }
        return results;
    }

    // 2. Built-in prompt actions (`#copy`, `#undo`, `#start`, `#end`)
    let mut scored: Vec<(i64, usize, HashSuggestion)> = Vec::new();
    for (idx, (label, desc, uni, asc, kind)) in BUILTIN_PROMPT_ACTIONS.iter().enumerate() {
        let name = label.trim_start_matches('#');
        let score = if active.query.is_empty() {
            Some(0)
        } else {
            subsequence_score(&active.query, name)
        };
        if let Some(val) = score {
            scored.push((
                val,
                idx,
                HashSuggestion {
                    label: (*label).to_owned(),
                    completion: String::new(),
                    description: (*desc).to_owned(),
                    unicode_glyph: uni,
                    ascii_glyph: asc,
                    kind: kind.clone(),
                },
            ));
        }
    }
    scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    scored.into_iter().map(|(_, _, item)| item).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_actions_and_numeric_refs_parse_and_suggest() {
        let copy = parse_hash_at_cursor("hello #co", 9).expect("#co");
        let items = hash_suggestions(&copy, &[]);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].label, "#copy");
        assert_eq!(items[0].kind, PromptActionKind::Copy);

        let num = parse_hash_at_cursor("fixes #142", 10).expect("#142");
        let refs = hash_suggestions(&num, &[]);
        assert_eq!(refs.len(), 2);
        assert_eq!(refs[0].label, "pr://142");
        assert_eq!(refs[1].label, "issue://142");

        // Markdown `##` heading does not trigger hash prompt actions
        assert_eq!(parse_hash_at_cursor("## heading", 2), None);
    }

    #[test]
    fn the_title_of_a_reference_shows_no_control_sequences() {
        let query = parse_hash_at_cursor("#7", 2).expect("#7");
        // Not every title comes through `RefCandidate::new`.
        let known = RefCandidate {
            scheme: "pr",
            number: 7,
            title: "Fix\x1b]52;c;cHduZWQ=\x07 it".to_owned(),
        };
        assert_eq!(hash_suggestions(&query, &[known])[0].description, "Fix it");
    }
}
