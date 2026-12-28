//! Registry table of all 40 built-in per-tool transcript presenters covering files, edit/diff,
//! shell, grep, glob, tree, `web_search`, fetch, lsp, dap, ssh, mcp, browser, desktop, board,
//! beads, memory, mesh/subagent, git, forge, `ast_grep`, `ast_edit`, docs, eval, ask, todo, notes,
//! worktree, jobs, schedule, irc, forum, changes, objdump, wait, yield, goal, autoresearch,
//! `delete_file`, and `write_file`.

use super::{
    PresentedToolCard, PresentedToolLine, ToolLineKind, ToolPresenterCategory, ToolPresenterFn,
    ToolPresenterRegistry, formatters,
};
use crate::{
    app::ToolExecutionView,
    render::COLLAPSED_TOOL_BODY_LIMIT,
    theme::{OmsTheme, SymbolPreset},
    tsp::{sanitize_single_line, sanitize_terminal_text},
};

/// Canonical names of all 40 built-in per-tool presenters.
pub const BUILTIN_TOOL_PRESENTER_NAMES: [&str; 40] = [
    "ask",
    "ast_edit",
    "ast_grep",
    "autoresearch",
    "beads",
    "board",
    "browser",
    "changes",
    "dap",
    "delete_file",
    "desktop",
    "docs",
    "edit_file",
    "eval",
    "fetch",
    "forge",
    "forum",
    "git",
    "glob",
    "goal",
    "grep",
    "irc",
    "jobs",
    "lsp",
    "mcp",
    "memory",
    "mesh",
    "notes",
    "objdump",
    "read_file",
    "schedule",
    "shell",
    "ssh",
    "todo",
    "tree",
    "wait",
    "web_search",
    "worktree",
    "write_file",
    "yield",
];

/// Total number of built-in per-tool presenters (40).
pub const fn builtin_presenter_count() -> usize {
    BUILTIN_TOOL_PRESENTER_NAMES.len()
}

pub(super) struct PresenterSpec {
    pub(super) name: &'static str,
    pub(super) aliases: &'static [&'static str],
    pub(super) category: ToolPresenterCategory,
    pub(super) unicode_icon: &'static str,
    pub(super) ascii_icon: &'static str,
    pub(super) collapsed_limit: usize,
    pub(super) formatter: ToolPresenterFn,
}

const SPECS: &[PresenterSpec] = &[
    PresenterSpec {
        name: "read_file",
        aliases: &["read", "file_read", "view_file"],
        category: ToolPresenterCategory::Files,
        unicode_icon: "📄",
        ascii_icon: "[R]",
        collapsed_limit: 6,
        formatter: formatters::present_read_file,
    },
    PresenterSpec {
        name: "write_file",
        aliases: &["write", "file_write", "create_file"],
        category: ToolPresenterCategory::Files,
        unicode_icon: "📝",
        ascii_icon: "[W]",
        collapsed_limit: 6,
        formatter: formatters::present_write_file,
    },
    PresenterSpec {
        name: "edit_file",
        aliases: &["edit", "apply_patch", "patch", "replace_in_file"],
        category: ToolPresenterCategory::Edit,
        unicode_icon: "±",
        ascii_icon: "[E]",
        collapsed_limit: 10,
        formatter: formatters::present_edit_file,
    },
    PresenterSpec {
        name: "delete_file",
        aliases: &["rm", "remove_file", "unlink"],
        category: ToolPresenterCategory::Files,
        unicode_icon: "🗑",
        ascii_icon: "[D]",
        collapsed_limit: 4,
        formatter: formatters::present_delete_file,
    },
    PresenterSpec {
        name: "shell",
        aliases: &["bash", "exec", "run_command", "terminal"],
        category: ToolPresenterCategory::Shell,
        unicode_icon: "$",
        ascii_icon: "[$]",
        collapsed_limit: 8,
        formatter: formatters::present_shell,
    },
    PresenterSpec {
        name: "grep",
        aliases: &["ripgrep", "rg", "search_content", "grep_search"],
        category: ToolPresenterCategory::Search,
        unicode_icon: "🔎",
        ascii_icon: "[/]",
        collapsed_limit: 8,
        formatter: formatters::present_grep,
    },
    PresenterSpec {
        name: "glob",
        aliases: &["find_files", "find", "find_by_name"],
        category: ToolPresenterCategory::Search,
        unicode_icon: "✱",
        ascii_icon: "[*]",
        collapsed_limit: 8,
        formatter: formatters::present_glob,
    },
    PresenterSpec {
        name: "tree",
        aliases: &["list_dir", "ls", "dir_tree"],
        category: ToolPresenterCategory::Files,
        unicode_icon: "🌳",
        ascii_icon: "[T]",
        collapsed_limit: 8,
        formatter: formatters::present_tree,
    },
    PresenterSpec {
        name: "web_search",
        aliases: &["search_web", "web"],
        category: ToolPresenterCategory::Web,
        unicode_icon: "🌐",
        ascii_icon: "[?]",
        collapsed_limit: 6,
        formatter: formatters::present_web_search,
    },
    PresenterSpec {
        name: "fetch",
        aliases: &["read_url", "web_fetch", "http_fetch", "curl"],
        category: ToolPresenterCategory::Web,
        unicode_icon: "↗",
        ascii_icon: "[U]",
        collapsed_limit: 6,
        formatter: formatters::present_fetch,
    },
    PresenterSpec {
        name: "lsp",
        aliases: &[
            "lsp_definition",
            "lsp_references",
            "lsp_diagnostics",
            "lsp_hover",
        ],
        category: ToolPresenterCategory::Diagnostics,
        unicode_icon: "λ",
        ascii_icon: "[L]",
        collapsed_limit: 8,
        formatter: formatters::present_lsp,
    },
    PresenterSpec {
        name: "dap",
        aliases: &["debug", "debugger", "breakpoint"],
        category: ToolPresenterCategory::Diagnostics,
        unicode_icon: "🐞",
        ascii_icon: "[B]",
        collapsed_limit: 8,
        formatter: formatters::present_dap,
    },
    PresenterSpec {
        name: "ssh",
        aliases: &["remote_exec", "remote_shell"],
        category: ToolPresenterCategory::Remote,
        unicode_icon: "⇄",
        ascii_icon: "[S]",
        collapsed_limit: 8,
        formatter: formatters::present_ssh,
    },
    PresenterSpec {
        name: "mcp",
        aliases: &["mcp_call", "mcp_tool"],
        category: ToolPresenterCategory::Integration,
        unicode_icon: "🔌",
        ascii_icon: "[M]",
        collapsed_limit: 6,
        formatter: formatters::present_mcp,
    },
    PresenterSpec {
        name: "browser",
        aliases: &["browser_navigate", "browser_action", "playwright"],
        category: ToolPresenterCategory::UiAutomation,
        unicode_icon: "🧭",
        ascii_icon: "[W]",
        collapsed_limit: 6,
        formatter: formatters::present_browser,
    },
    PresenterSpec {
        name: "desktop",
        aliases: &["gui", "computer_use", "screen"],
        category: ToolPresenterCategory::UiAutomation,
        unicode_icon: "🖥",
        ascii_icon: "[G]",
        collapsed_limit: 6,
        formatter: formatters::present_desktop,
    },
    PresenterSpec {
        name: "board",
        aliases: &["blackboard", "board_post", "dibs"],
        category: ToolPresenterCategory::Coordination,
        unicode_icon: "📋",
        ascii_icon: "[#]",
        collapsed_limit: 6,
        formatter: formatters::present_board,
    },
    PresenterSpec {
        name: "beads",
        aliases: &["bead", "beads_dag", "beads_ready"],
        category: ToolPresenterCategory::Planning,
        unicode_icon: "📿",
        ascii_icon: "[o]",
        collapsed_limit: 6,
        formatter: formatters::present_beads,
    },
    PresenterSpec {
        name: "memory",
        aliases: &["mnemopi", "memory_recall", "memory_store", "recall"],
        category: ToolPresenterCategory::Knowledge,
        unicode_icon: "🧠",
        ascii_icon: "[K]",
        collapsed_limit: 6,
        formatter: formatters::present_memory,
    },
    PresenterSpec {
        name: "mesh",
        aliases: &[
            "subagent",
            "spawn_subagent",
            "invoke_subagent",
            "task",
            "swarm",
        ],
        category: ToolPresenterCategory::Coordination,
        unicode_icon: "🐝",
        ascii_icon: "[&]",
        collapsed_limit: 6,
        formatter: formatters::present_mesh,
    },
    PresenterSpec {
        name: "git",
        aliases: &["git_status", "git_diff", "git_commit", "git_log"],
        category: ToolPresenterCategory::Vcs,
        unicode_icon: "⎇",
        ascii_icon: "[g]",
        collapsed_limit: 8,
        formatter: formatters::present_git,
    },
    PresenterSpec {
        name: "forge",
        aliases: &["github", "gitlab", "pr", "issue"],
        category: ToolPresenterCategory::Vcs,
        unicode_icon: "⑂",
        ascii_icon: "[F]",
        collapsed_limit: 6,
        formatter: formatters::present_forge,
    },
    PresenterSpec {
        name: "ast_grep",
        aliases: &["ast_search", "sg"],
        category: ToolPresenterCategory::Search,
        unicode_icon: "🌲",
        ascii_icon: "[A]",
        collapsed_limit: 8,
        formatter: formatters::present_ast_grep,
    },
    PresenterSpec {
        name: "ast_edit",
        aliases: &["ast_rewrite"],
        category: ToolPresenterCategory::Edit,
        unicode_icon: "✂",
        ascii_icon: "[a]",
        collapsed_limit: 10,
        formatter: formatters::present_ast_edit,
    },
    PresenterSpec {
        name: "docs",
        aliases: &["doc_search", "context7", "rustdoc"],
        category: ToolPresenterCategory::Knowledge,
        unicode_icon: "📖",
        ascii_icon: "[d]",
        collapsed_limit: 6,
        formatter: formatters::present_docs,
    },
    PresenterSpec {
        name: "eval",
        aliases: &["python", "repl", "sandbox_eval"],
        category: ToolPresenterCategory::Eval,
        unicode_icon: "▶",
        ascii_icon: "[>]",
        collapsed_limit: 8,
        formatter: formatters::present_eval,
    },
    PresenterSpec {
        name: "ask",
        aliases: &["ask_user", "prompt_user"],
        category: ToolPresenterCategory::Interaction,
        unicode_icon: "?",
        ascii_icon: "[?]",
        collapsed_limit: 6,
        formatter: formatters::present_ask,
    },
    PresenterSpec {
        name: "todo",
        aliases: &["todo_write", "todo_list", "checklist"],
        category: ToolPresenterCategory::Planning,
        unicode_icon: "☑",
        ascii_icon: "[x]",
        collapsed_limit: 8,
        formatter: formatters::present_todo,
    },
    PresenterSpec {
        name: "notes",
        aliases: &["session_notes", "note"],
        category: ToolPresenterCategory::Knowledge,
        unicode_icon: "🗒",
        ascii_icon: "[n]",
        collapsed_limit: 6,
        formatter: formatters::present_notes,
    },
    PresenterSpec {
        name: "worktree",
        aliases: &["git_worktree"],
        category: ToolPresenterCategory::Vcs,
        unicode_icon: "🌿",
        ascii_icon: "[w]",
        collapsed_limit: 6,
        formatter: formatters::present_worktree,
    },
    PresenterSpec {
        name: "jobs",
        aliases: &["proc", "ps", "background_job", "proc_read"],
        category: ToolPresenterCategory::Jobs,
        unicode_icon: "⚙",
        ascii_icon: "[J]",
        collapsed_limit: 6,
        formatter: formatters::present_jobs,
    },
    PresenterSpec {
        name: "schedule",
        aliases: &["cron", "timer"],
        category: ToolPresenterCategory::Jobs,
        unicode_icon: "⏰",
        ascii_icon: "[C]",
        collapsed_limit: 4,
        formatter: formatters::present_schedule,
    },
    PresenterSpec {
        name: "irc",
        aliases: &["chat", "agent_chat"],
        category: ToolPresenterCategory::Coordination,
        unicode_icon: "💬",
        ascii_icon: "[:]",
        collapsed_limit: 6,
        formatter: formatters::present_irc,
    },
    PresenterSpec {
        name: "forum",
        aliases: &["knowledge", "forum_post"],
        category: ToolPresenterCategory::Knowledge,
        unicode_icon: "📚",
        ascii_icon: "[f]",
        collapsed_limit: 6,
        formatter: formatters::present_forum,
    },
    PresenterSpec {
        name: "changes",
        aliases: &["diff_summary", "git_changes"],
        category: ToolPresenterCategory::Edit,
        unicode_icon: "Δ",
        ascii_icon: "[~]",
        collapsed_limit: 8,
        formatter: formatters::present_changes,
    },
    PresenterSpec {
        name: "objdump",
        aliases: &["disasm", "binary_inspect"],
        category: ToolPresenterCategory::Diagnostics,
        unicode_icon: "⌘",
        ascii_icon: "[X]",
        collapsed_limit: 8,
        formatter: formatters::present_objdump,
    },
    PresenterSpec {
        name: "wait",
        aliases: &["await_job", "sleep"],
        category: ToolPresenterCategory::Jobs,
        unicode_icon: "⏳",
        ascii_icon: "[.]",
        collapsed_limit: 4,
        formatter: formatters::present_wait,
    },
    PresenterSpec {
        name: "yield",
        aliases: &["checkpoint", "handoff"],
        category: ToolPresenterCategory::Coordination,
        unicode_icon: "⮑",
        ascii_icon: "[Y]",
        collapsed_limit: 4,
        formatter: formatters::present_yield,
    },
    PresenterSpec {
        name: "goal",
        aliases: &["session_goal"],
        category: ToolPresenterCategory::Planning,
        unicode_icon: "🎯",
        ascii_icon: "[!]",
        collapsed_limit: 4,
        formatter: formatters::present_goal,
    },
    PresenterSpec {
        name: "autoresearch",
        aliases: &["experiment", "bench_loop"],
        category: ToolPresenterCategory::Eval,
        unicode_icon: "🔬",
        ascii_icon: "[%]",
        collapsed_limit: 8,
        formatter: formatters::present_autoresearch,
    },
];

const FALLBACK_SPEC: PresenterSpec = PresenterSpec {
    name: "generic",
    aliases: &[],
    category: ToolPresenterCategory::Generic,
    unicode_icon: "•",
    ascii_icon: "[*]",
    collapsed_limit: COLLAPSED_TOOL_BODY_LIMIT,
    formatter: present_generic,
};

pub(super) fn register_all_builtins(reg: &mut ToolPresenterRegistry) {
    for spec in SPECS {
        reg.register(spec.name, spec.formatter);
        for &alias in spec.aliases {
            reg.register_alias(alias, spec.name);
        }
    }
}

pub(super) fn spec_for(name: &str) -> &'static PresenterSpec {
    SPECS
        .iter()
        .find(|spec| spec.name == name)
        .unwrap_or(&FALLBACK_SPEC)
}

pub(super) fn pick_icon(spec: &PresenterSpec, theme: &OmsTheme) -> &'static str {
    if theme.symbol_preset == SymbolPreset::Ascii {
        spec.ascii_icon
    } else {
        spec.unicode_icon
    }
}

/// Look up the first non-empty top-level detail value matching any key in `keys` (evaluated in
/// `keys` priority order). Ignores indented nested fields so e.g. `entries[0].path` never shadows
/// top-level `pattern` or `path`.
pub(super) fn detail_value<'a>(tool: &'a ToolExecutionView, keys: &[&str]) -> Option<&'a str> {
    for key in keys {
        for line in &tool.details_lines {
            if line.starts_with(char::is_whitespace) {
                continue;
            }
            if let Some((lhs, rhs)) = line.split_once(':') {
                if lhs.trim().eq_ignore_ascii_case(key) {
                    let val = rhs.trim();
                    if !val.is_empty() {
                        return Some(val);
                    }
                }
            }
        }
    }
    None
}

/// Parse a non-negative integer from a top-level structured detail field.
pub(super) fn detail_usize(tool: &ToolExecutionView, keys: &[&str]) -> Option<usize> {
    detail_value(tool, keys)?.parse::<usize>().ok()
}

/// Extract structured `(added_lines, removed_lines)` totals from top-level fields or by summing
/// per-file entries inside the top-level `diff_previews:` section. Returns `None` when the tool
/// did not report structured diff line counts.
pub(super) fn detail_diff_counts(tool: &ToolExecutionView) -> Option<(usize, usize)> {
    let top_added = detail_usize(tool, &["added_lines"]);
    let top_removed = detail_usize(tool, &["removed_lines"]);
    if top_added.is_some() || top_removed.is_some() {
        return Some((top_added.unwrap_or(0), top_removed.unwrap_or(0)));
    }

    let mut in_diff_previews = false;
    let mut found_any = false;
    let mut total_added = 0usize;
    let mut total_removed = 0usize;

    for line in &tool.details_lines {
        if !line.starts_with(char::is_whitespace) {
            in_diff_previews = line
                .split_once(':')
                .is_some_and(|(lhs, rhs)| lhs.trim() == "diff_previews" && rhs.trim().is_empty());
            continue;
        }
        if !in_diff_previews {
            continue;
        }
        // Direct fields of `diff_previews[i]` are indented by 4 spaces in `format_details_within`.
        if let Some(rest) = line.strip_prefix("    ") {
            if rest.starts_with(char::is_whitespace) {
                continue;
            }
            if let Some((lhs, rhs)) = rest.split_once(':') {
                let key = lhs.trim();
                if key == "added_lines" {
                    if let Ok(n) = rhs.trim().parse::<usize>() {
                        total_added = total_added.saturating_add(n);
                        found_any = true;
                    }
                } else if key == "removed_lines" {
                    if let Ok(n) = rhs.trim().parse::<usize>() {
                        total_removed = total_removed.saturating_add(n);
                        found_any = true;
                    }
                }
            }
        }
    }

    found_any.then_some((total_added, total_removed))
}

/// Extract the first edited file path from top-level `files:` or `diff_previews:` arrays when an
/// edit tool omits a top-level `path` key.
pub(super) fn first_edit_target_path(tool: &ToolExecutionView) -> Option<&str> {
    let mut in_section = false;
    for line in &tool.details_lines {
        if !line.starts_with(char::is_whitespace) {
            in_section = line.split_once(':').is_some_and(|(lhs, rhs)| {
                matches!(lhs.trim(), "files" | "diff_previews") && rhs.trim().is_empty()
            });
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some(rest) = line.strip_prefix("    ") {
            if rest.starts_with(char::is_whitespace) {
                continue;
            }
            if let Some((lhs, rhs)) = rest.split_once(':') {
                if lhs.trim() == "path" {
                    let val = rhs.trim();
                    if !val.is_empty() {
                        return Some(val);
                    }
                }
            }
        }
    }
    None
}

pub(super) fn collect_body_lines(
    tool: &ToolExecutionView,
    default_kind: ToolLineKind,
) -> Vec<PresentedToolLine> {
    let mut lines = Vec::new();
    let progress_suffix = match (tool.bytes_processed, tool.total_bytes) {
        (Some(done), Some(total)) => format!(" ({done}/{total} bytes)"),
        (Some(done), None) => format!(" ({done} bytes)"),
        _ => String::new(),
    };
    for msg in &tool.progress_messages {
        let clean = sanitize_terminal_text(msg);
        let start_len = lines.len();
        for part in clean.split('\n') {
            lines.push(PresentedToolLine::new(
                part.replace('\r', ""),
                ToolLineKind::Dim,
            ));
        }
        if !progress_suffix.is_empty() && lines.len() > start_len {
            if let Some(last) = lines.last_mut() {
                last.text.push_str(&progress_suffix);
            }
        }
    }
    for block in tool.output_text.iter().chain(&tool.details_lines) {
        let clean = sanitize_terminal_text(block);
        for part in clean.split('\n') {
            let line_text = part.replace('\r', "");
            let kind = classify_output_line(&line_text, default_kind);
            lines.push(PresentedToolLine::new(line_text, kind));
        }
    }
    for art in &tool.artifacts {
        let clean_art = sanitize_single_line(art);
        lines.push(PresentedToolLine::new(
            format!("artifact: {clean_art}"),
            ToolLineKind::Accent,
        ));
    }
    lines
}

fn classify_output_line(line: &str, default_kind: ToolLineKind) -> ToolLineKind {
    if line.starts_with('+') && !line.starts_with("+++") {
        ToolLineKind::Added
    } else if line.starts_with('-') && !line.starts_with("---") {
        ToolLineKind::Removed
    } else if line.starts_with("@@") {
        ToolLineKind::HunkHeader
    } else {
        default_kind
    }
}

pub(super) fn build_standard_card(
    name: &'static str,
    tool: &ToolExecutionView,
    theme: &OmsTheme,
    subtitle_keys: &[&str],
    default_kind: ToolLineKind,
    extra_badges: Vec<String>,
) -> PresentedToolCard {
    let spec = spec_for(name);
    let subtitle = detail_value(tool, subtitle_keys)
        .map(sanitize_single_line)
        .filter(|val| !val.is_empty())
        .or_else(|| tool.terminal_summary.as_deref().map(sanitize_single_line))
        .unwrap_or_default();
    let mut badges: Vec<String> = extra_badges
        .into_iter()
        .map(|badge| sanitize_single_line(&badge))
        .filter(|badge| !badge.is_empty())
        .collect();
    if let Some(bytes) = tool.bytes_processed {
        badges.push(format!("{bytes} B"));
    }
    PresentedToolCard {
        presenter_name: spec.name,
        category: spec.category,
        icon: pick_icon(spec, theme),
        subtitle,
        summary_badges: badges,
        body_lines: collect_body_lines(tool, default_kind),
        collapsed_limit: spec.collapsed_limit,
    }
}

pub(super) fn present_generic(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    let icon = if theme.symbol_preset == SymbolPreset::Ascii {
        "[*]"
    } else {
        "•"
    };
    PresentedToolCard {
        presenter_name: "generic",
        category: ToolPresenterCategory::Generic,
        icon,
        subtitle: tool
            .terminal_summary
            .as_deref()
            .map_or_default(sanitize_single_line),
        summary_badges: Vec::new(),
        body_lines: collect_body_lines(tool, ToolLineKind::Normal),
        collapsed_limit: COLLAPSED_TOOL_BODY_LIMIT,
    }
}
