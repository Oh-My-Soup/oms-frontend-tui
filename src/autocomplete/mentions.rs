//! Unified `@` mentions (`@files`, `@m:`, `@chat:`, `@git:`, `@int:`, `@ssh:`, `@s:`) (`P0-22`).
//!
//! **Security Note (`CS-54`)**: The `@s:` secrets scope holds ONLY opaque secret handle names
//! and metadata descriptions — NEVER secret values!

use crate::{slash::subsequence_score, tsp::sanitize_single_line};

/// Maximum entries retained per mention scope (`CS-37`).
pub const MAX_MENTION_ITEMS_PER_SCOPE: usize = 512;

/// Maximum mention suggestions emitted in one popup query.
const MAX_MENTION_RESULTS: usize = 24;

/// All supported `@` mention scopes in `Tab` cycle order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MentionScopeId {
    Files,
    Models,
    Chat,
    Git,
    Integrations,
    Ssh,
    Secrets,
}

impl MentionScopeId {
    /// Canonical `Tab`-walk order matching upstream `oh-my-soup` `MENTION_SCOPES`.
    pub const ALL: [Self; 7] = [
        Self::Files,
        Self::Models,
        Self::Chat,
        Self::Git,
        Self::Integrations,
        Self::Ssh,
        Self::Secrets,
    ];

    /// Short namespace prefix after `@` (`None` for bare `@` files).
    pub const fn namespace(self) -> Option<&'static str> {
        match self {
            Self::Files => None,
            Self::Models => Some("m"),
            Self::Chat => Some("chat"),
            Self::Git => Some("git"),
            Self::Integrations => Some("int"),
            Self::Ssh => Some("ssh"),
            Self::Secrets => Some("s"),
        }
    }

    /// Parse a namespace prefix (`m`, `chat`, `git`, `int`, `ssh`, `s`, `files`).
    pub fn from_namespace(raw: &str) -> Option<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "files" | "file" => Some(Self::Files),
            "m" | "model" | "models" => Some(Self::Models),
            "chat" => Some(Self::Chat),
            "git" => Some(Self::Git),
            "int" | "integration" | "integrations" => Some(Self::Integrations),
            "ssh" => Some(Self::Ssh),
            "s" | "secret" | "secrets" => Some(Self::Secrets),
            _ => None,
        }
    }

    /// Display label shown in the scope bar.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Files => "Files",
            Self::Models => "Models",
            Self::Chat => "Chat",
            Self::Git => "Git",
            Self::Integrations => "Integrations",
            Self::Ssh => "SSH",
            Self::Secrets => "Secrets",
        }
    }

    /// Unicode and ASCII glyphs for this scope.
    pub const fn glyphs(self) -> (&'static str, &'static str) {
        match self {
            Self::Files => ("📄", "[F]"),
            Self::Models => ("🎛", "[M]"),
            Self::Chat => ("💬", "[C]"),
            Self::Git => ("⎇", "[G]"),
            Self::Integrations => ("🔗", "[I]"),
            Self::Ssh => ("🖥", "[H]"),
            Self::Secrets => ("🔒", "[S]"),
        }
    }

    /// Cycle to the next mention scope on `Tab`.
    pub const fn next(self) -> Self {
        match self {
            Self::Files => Self::Models,
            Self::Models => Self::Chat,
            Self::Chat => Self::Git,
            Self::Git => Self::Integrations,
            Self::Integrations => Self::Ssh,
            Self::Ssh => Self::Secrets,
            Self::Secrets => Self::Files,
        }
    }

    /// Format a draft mention token for `target` in this scope.
    pub fn format_token(self, target: &str) -> String {
        match self.namespace() {
            Some(ns) => format!("@{ns}:{target}"),
            None => format!("@{target}"),
        }
    }
}

/// One candidate entry in a mention scope catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MentionCandidate {
    pub scope: MentionScopeId,
    pub target: String,
    pub description: String,
    pub badge: Option<String>,
    pub recent: bool,
}

impl MentionCandidate {
    /// Construct a sanitized mention candidate.
    pub fn new(
        scope: MentionScopeId,
        target: impl AsRef<str>,
        description: impl AsRef<str>,
    ) -> Self {
        Self {
            scope,
            target: sanitize_single_line(target.as_ref()),
            description: sanitize_single_line(description.as_ref()),
            badge: None,
            recent: false,
        }
    }

    /// Attach a right-aligned badge to this candidate.
    pub fn with_badge(mut self, badge: impl AsRef<str>) -> Self {
        let clean = sanitize_single_line(badge.as_ref());
        self.badge = (!clean.is_empty()).then_some(clean);
        self
    }

    /// Mark this candidate as recently accessed for ranking boost.
    pub const fn mark_recent(mut self, recent: bool) -> Self {
        self.recent = recent;
        self
    }
}

/// Host-supplied metadata catalog backing all 7 `@` mention scopes (`CS-37`, `CS-54`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MentionCatalog {
    pub files: Vec<MentionCandidate>,
    pub models: Vec<MentionCandidate>,
    pub chat: Vec<MentionCandidate>,
    pub git: Vec<MentionCandidate>,
    pub integrations: Vec<MentionCandidate>,
    pub ssh: Vec<MentionCandidate>,
    /// Metadata-only secret handles (names/descriptions only, NEVER secret values).
    pub secrets: Vec<MentionCandidate>,
}

impl MentionCatalog {
    /// Replace candidates for a single scope (bounded to [`MAX_MENTION_ITEMS_PER_SCOPE`]).
    pub fn set_scope(&mut self, scope: MentionScopeId, items: Vec<MentionCandidate>) {
        let bounded: Vec<MentionCandidate> = items
            .into_iter()
            .take(MAX_MENTION_ITEMS_PER_SCOPE)
            .map(|mut item| {
                item.scope = scope;
                item
            })
            .collect();
        *self.scope_vec_mut(scope) = bounded;
    }

    /// Borrow candidates for `scope`.
    pub fn scope_items(&self, scope: MentionScopeId) -> &[MentionCandidate] {
        match scope {
            MentionScopeId::Files => &self.files,
            MentionScopeId::Models => &self.models,
            MentionScopeId::Chat => &self.chat,
            MentionScopeId::Git => &self.git,
            MentionScopeId::Integrations => &self.integrations,
            MentionScopeId::Ssh => &self.ssh,
            MentionScopeId::Secrets => &self.secrets,
        }
    }

    fn scope_vec_mut(&mut self, scope: MentionScopeId) -> &mut Vec<MentionCandidate> {
        match scope {
            MentionScopeId::Files => &mut self.files,
            MentionScopeId::Models => &mut self.models,
            MentionScopeId::Chat => &mut self.chat,
            MentionScopeId::Git => &mut self.git,
            MentionScopeId::Integrations => &mut self.integrations,
            MentionScopeId::Ssh => &mut self.ssh,
            MentionScopeId::Secrets => &mut self.secrets,
        }
    }

    /// Iterate candidates across either a locked scope or all scopes.
    pub fn iter_scope(&self, scope: Option<MentionScopeId>) -> Vec<&MentionCandidate> {
        match scope {
            Some(specific) => self.scope_items(specific).iter().collect(),
            None => MentionScopeId::ALL
                .into_iter()
                .flat_map(|id| self.scope_items(id).iter())
                .collect(),
        }
    }

    /// Cycle to the next populated mention scope after `current` (skipping empty scopes),
    /// returning `None` (All scopes) once the last populated scope wraps around.
    pub fn next_non_empty_scope(&self, current: Option<MentionScopeId>) -> Option<MentionScopeId> {
        let start_idx = match current {
            None => 0,
            Some(scope) => MentionScopeId::ALL
                .iter()
                .position(|&cand| cand == scope)
                .map_or(MentionScopeId::ALL.len(), |pos| pos.saturating_add(1)),
        };
        MentionScopeId::ALL
            .get(start_idx..)
            .unwrap_or(&[])
            .iter()
            .copied()
            .find(|&scope| !self.scope_items(scope).is_empty())
    }
}

/// Parsed `@` mention token located directly at the composer caret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveMentionQuery {
    pub token_start: usize,
    pub token_end: usize,
    pub explicit_scope: Option<MentionScopeId>,
    pub query: String,
}

/// Detect whether the caret sits inside a `@` mention token (respecting word boundaries so email
/// addresses like `user@example.com` are ignored).
pub fn parse_mention_at_cursor(text: &str, cursor_byte: usize) -> Option<ActiveMentionQuery> {
    let clamped = cursor_byte.min(text.len());
    let before = text.get(..clamped)?;
    let line_start = before.rfind('\n').map_or(0, |newline| newline + 1);
    let line_prefix = before.get(line_start..)?;

    // Walk backward to the most recent whitespace/delimiter.
    let rel_token_start = line_prefix
        .char_indices()
        .rev()
        .find(|(_, ch)| is_mention_boundary(*ch))
        .map_or(0, |(idx, ch)| idx.saturating_add(ch.len_utf8()));
    let token = line_prefix.get(rel_token_start..)?;
    let after_at = token.strip_prefix('@')?;
    let token_start = line_start.saturating_add(rel_token_start);

    // Check explicit `@ns:query` syntax (e.g. `@m:`, `@chat:`, `@git:`, `@int:`, `@ssh:`, `@s:`, `@files:`).
    let (explicit_scope, query) = if let Some((ns, rest)) = after_at.split_once(':') {
        match MentionScopeId::from_namespace(ns) {
            Some(scope) => (Some(scope), rest.to_owned()),
            None => (None, after_at.to_owned()),
        }
    } else if after_at == "files" {
        (Some(MentionScopeId::Files), String::new())
    } else {
        (None, after_at.to_owned())
    };

    Some(ActiveMentionQuery {
        token_start,
        token_end: clamped,
        explicit_scope,
        query,
    })
}

/// Rank matching mention candidates for `active` (optionally constrained to `scope_lock`).
pub fn rank_mention_candidates<'a>(
    catalog: &'a MentionCatalog,
    active: &ActiveMentionQuery,
    scope_lock: Option<MentionScopeId>,
) -> Vec<&'a MentionCandidate> {
    let effective_scope = active.explicit_scope.or(scope_lock);
    let candidates = catalog.iter_scope(effective_scope);
    let mut scored: Vec<(i64, usize, &'a MentionCandidate)> = Vec::new();

    for (order_idx, candidate) in candidates.into_iter().enumerate() {
        let base_score = if active.query.is_empty() {
            Some(0)
        } else {
            let target_score = subsequence_score(&active.query, &candidate.target);
            let desc_score =
                subsequence_score(&active.query, &candidate.description).map(|val| val / 4);
            match (target_score, desc_score) {
                (Some(left), Some(right)) => Some(left.max(right)),
                (Some(val), None) | (None, Some(val)) => Some(val),
                (None, None) => None,
            }
        };
        let Some(mut score) = base_score else {
            continue;
        };
        if candidate.recent {
            score = score.saturating_add(180);
        }
        if effective_scope.is_none() && candidate.scope == MentionScopeId::Files {
            score = score.saturating_add(60);
        }
        scored.push((score, order_idx, candidate));
    }

    scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    scored
        .into_iter()
        .take(MAX_MENTION_RESULTS)
        .map(|(_, _, candidate)| candidate)
        .collect()
}

fn is_mention_boundary(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '(' | '[' | '{' | ',' | ';')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_mention_namespaces_and_ignores_emails() {
        assert_eq!(parse_mention_at_cursor("user@example.com", 16), None);

        let files = parse_mention_at_cursor("inspect @src/lib", 16).expect("files mention");
        assert_eq!(files.explicit_scope, None);
        assert_eq!(files.query, "src/lib");
        assert_eq!(files.token_start, 8);

        for (draft, expected_scope, expected_query) in [
            ("@m:opus", MentionScopeId::Models, "opus"),
            ("@chat:standup", MentionScopeId::Chat, "standup"),
            ("@git:HEAD", MentionScopeId::Git, "HEAD"),
            ("@int:linear", MentionScopeId::Integrations, "linear"),
            ("@ssh:prod", MentionScopeId::Ssh, "prod"),
            ("@s:OPENAI_KEY", MentionScopeId::Secrets, "OPENAI_KEY"),
        ] {
            let parsed = parse_mention_at_cursor(draft, draft.len()).expect(draft);
            assert_eq!(parsed.explicit_scope, Some(expected_scope), "{draft}");
            assert_eq!(parsed.query, expected_query, "{draft}");
        }
    }

    #[test]
    fn recent_files_boost_above_non_recent_matches() {
        let mut catalog = MentionCatalog::default();
        catalog.set_scope(
            MentionScopeId::Files,
            vec![
                MentionCandidate::new(MentionScopeId::Files, "src/render/frame.rs", "frame"),
                MentionCandidate::new(MentionScopeId::Files, "src/app/events.rs", "events")
                    .mark_recent(true),
            ],
        );
        let query = parse_mention_at_cursor("@src/", 5).expect("query");
        let ranked = rank_mention_candidates(&catalog, &query, None);
        assert_eq!(ranked[0].target, "src/app/events.rs");
    }
}
