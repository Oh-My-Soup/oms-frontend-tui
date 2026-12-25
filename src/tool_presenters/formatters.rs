//! Specialized per-tool formatter functions backing all 40 built-in presenters.

use super::{
    PresentedToolCard, ToolLineKind,
    builtin::{build_standard_card, count_diff_stats, count_output_lines, detail_value},
};
use crate::{app::ToolExecutionView, theme::OmsTheme, tsp::sanitize_single_line};

pub(super) fn present_read_file(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    let lines = count_output_lines(tool);
    let mut badges = Vec::new();
    if lines > 0 {
        badges.push(format!("{lines} lines"));
    }
    build_standard_card(
        "read_file",
        tool,
        theme,
        &["path", "file_path", "file"],
        ToolLineKind::Code,
        badges,
    )
}

pub(super) fn present_write_file(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    let lines = count_output_lines(tool);
    let mut badges = vec!["write".to_owned()];
    if lines > 0 {
        badges.push(format!("{lines} lines"));
    }
    build_standard_card(
        "write_file",
        tool,
        theme,
        &["path", "file_path", "file"],
        ToolLineKind::Added,
        badges,
    )
}

pub(super) fn present_edit_file(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    let mut card = build_standard_card(
        "edit_file",
        tool,
        theme,
        &["path", "file_path", "file"],
        ToolLineKind::Normal,
        Vec::new(),
    );
    let (added, removed) = count_diff_stats(&card.body_lines);
    if added > 0 || removed > 0 {
        card.summary_badges
            .insert(0, format!("+{added} -{removed}"));
    }
    card
}

pub(super) fn present_delete_file(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    build_standard_card(
        "delete_file",
        tool,
        theme,
        &["path", "file_path"],
        ToolLineKind::Removed,
        vec!["deleted".to_owned()],
    )
}

pub(super) fn present_shell(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    let mut badges = Vec::new();
    if let Some(exit) = detail_value(tool, &["exit_code", "exit", "status"]) {
        let clean = sanitize_single_line(exit);
        if !clean.is_empty() {
            badges.push(format!("exit {clean}"));
        }
    }
    build_standard_card(
        "shell",
        tool,
        theme,
        &["command", "cmd"],
        ToolLineKind::Code,
        badges,
    )
}

pub(super) fn present_grep(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    let hits = count_output_lines(tool);
    let badges = if hits > 0 {
        vec![format!("{hits} matches")]
    } else {
        Vec::new()
    };
    build_standard_card(
        "grep",
        tool,
        theme,
        &["pattern", "query", "regex"],
        ToolLineKind::Path,
        badges,
    )
}

pub(super) fn present_glob(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    let files = count_output_lines(tool);
    let badges = if files > 0 {
        vec![format!("{files} files")]
    } else {
        Vec::new()
    };
    build_standard_card(
        "glob",
        tool,
        theme,
        &["pattern", "glob", "path"],
        ToolLineKind::Path,
        badges,
    )
}

pub(super) fn present_tree(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    let entries = count_output_lines(tool);
    let badges = if entries > 0 {
        vec![format!("{entries} entries")]
    } else {
        Vec::new()
    };
    build_standard_card(
        "tree",
        tool,
        theme,
        &["path", "dir", "root"],
        ToolLineKind::Path,
        badges,
    )
}

pub(super) fn present_web_search(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    build_standard_card(
        "web_search",
        tool,
        theme,
        &["query", "q"],
        ToolLineKind::Normal,
        vec!["web".to_owned()],
    )
}

pub(super) fn present_fetch(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    let mut badges = Vec::new();
    if let Some(code) = detail_value(tool, &["status", "http_status"]) {
        let clean = sanitize_single_line(code);
        if !clean.is_empty() {
            badges.push(format!("HTTP {clean}"));
        }
    }
    build_standard_card(
        "fetch",
        tool,
        theme,
        &["url", "uri"],
        ToolLineKind::Normal,
        badges,
    )
}

pub(super) fn present_lsp(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    build_standard_card(
        "lsp",
        tool,
        theme,
        &["symbol", "method", "path"],
        ToolLineKind::Accent,
        vec!["LSP".to_owned()],
    )
}

pub(super) fn present_dap(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    build_standard_card(
        "dap",
        tool,
        theme,
        &["action", "expression", "file"],
        ToolLineKind::Warning,
        vec!["DAP".to_owned()],
    )
}

pub(super) fn present_ssh(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    let mut badges = Vec::new();
    if let Some(host) = detail_value(tool, &["host", "target"]) {
        badges.push(sanitize_single_line(host));
    }
    build_standard_card(
        "ssh",
        tool,
        theme,
        &["command", "host"],
        ToolLineKind::Code,
        badges,
    )
}

pub(super) fn present_mcp(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    let mut badges = vec!["MCP".to_owned()];
    if let Some(server) = detail_value(tool, &["server", "mcp_server"]) {
        badges.push(sanitize_single_line(server));
    }
    build_standard_card(
        "mcp",
        tool,
        theme,
        &["tool", "method", "server"],
        ToolLineKind::Normal,
        badges,
    )
}

pub(super) fn present_browser(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    build_standard_card(
        "browser",
        tool,
        theme,
        &["url", "action", "selector"],
        ToolLineKind::Normal,
        vec!["browser".to_owned()],
    )
}

pub(super) fn present_desktop(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    build_standard_card(
        "desktop",
        tool,
        theme,
        &["action", "window", "target"],
        ToolLineKind::Normal,
        vec!["desktop".to_owned()],
    )
}

pub(super) fn present_board(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    build_standard_card(
        "board",
        tool,
        theme,
        &["topic", "key", "turf", "action"],
        ToolLineKind::Accent,
        vec!["board".to_owned()],
    )
}

pub(super) fn present_beads(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    build_standard_card(
        "beads",
        tool,
        theme,
        &["bead_id", "action", "title"],
        ToolLineKind::Accent,
        vec!["beads".to_owned()],
    )
}

pub(super) fn present_memory(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    build_standard_card(
        "memory",
        tool,
        theme,
        &["query", "action", "scope"],
        ToolLineKind::Accent,
        vec!["memory".to_owned()],
    )
}

pub(super) fn present_mesh(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    let mut badges = vec!["agent".to_owned()];
    if let Some(role) = detail_value(tool, &["role", "peer", "agent"]) {
        badges.push(sanitize_single_line(role));
    }
    build_standard_card(
        "mesh",
        tool,
        theme,
        &["role", "task", "peer"],
        ToolLineKind::Accent,
        badges,
    )
}

pub(super) fn present_git(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    let mut card = build_standard_card(
        "git",
        tool,
        theme,
        &["subcommand", "branch", "command"],
        ToolLineKind::Normal,
        vec!["git".to_owned()],
    );
    let (added, removed) = count_diff_stats(&card.body_lines);
    if added > 0 || removed > 0 {
        card.summary_badges.push(format!("+{added} -{removed}"));
    }
    card
}

pub(super) fn present_forge(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    build_standard_card(
        "forge",
        tool,
        theme,
        &["repo", "pr", "issue", "action"],
        ToolLineKind::Accent,
        vec!["forge".to_owned()],
    )
}

pub(super) fn present_ast_grep(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    build_standard_card(
        "ast_grep",
        tool,
        theme,
        &["pattern", "language", "lang"],
        ToolLineKind::Code,
        vec!["AST".to_owned()],
    )
}

pub(super) fn present_ast_edit(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    let mut card = build_standard_card(
        "ast_edit",
        tool,
        theme,
        &["rewrite", "pattern", "path"],
        ToolLineKind::Normal,
        vec!["AST".to_owned()],
    );
    let (added, removed) = count_diff_stats(&card.body_lines);
    if added > 0 || removed > 0 {
        card.summary_badges.push(format!("+{added} -{removed}"));
    }
    card
}

pub(super) fn present_docs(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    build_standard_card(
        "docs",
        tool,
        theme,
        &["library", "query", "topic"],
        ToolLineKind::Normal,
        vec!["docs".to_owned()],
    )
}

pub(super) fn present_eval(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    build_standard_card(
        "eval",
        tool,
        theme,
        &["language", "runtime", "code"],
        ToolLineKind::Code,
        vec!["eval".to_owned()],
    )
}

pub(super) fn present_ask(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    build_standard_card(
        "ask",
        tool,
        theme,
        &["question", "prompt", "answer"],
        ToolLineKind::Accent,
        vec!["ask".to_owned()],
    )
}

pub(super) fn present_todo(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    build_standard_card(
        "todo",
        tool,
        theme,
        &["action", "summary"],
        ToolLineKind::Success,
        vec!["todo".to_owned()],
    )
}

pub(super) fn present_notes(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    build_standard_card(
        "notes",
        tool,
        theme,
        &["action", "note_id", "title"],
        ToolLineKind::Accent,
        vec!["notes".to_owned()],
    )
}

pub(super) fn present_worktree(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    build_standard_card(
        "worktree",
        tool,
        theme,
        &["branch", "path", "action"],
        ToolLineKind::Path,
        vec!["worktree".to_owned()],
    )
}

pub(super) fn present_jobs(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    build_standard_card(
        "jobs",
        tool,
        theme,
        &["unit", "job_id", "action"],
        ToolLineKind::Code,
        vec!["jobs".to_owned()],
    )
}

pub(super) fn present_schedule(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    build_standard_card(
        "schedule",
        tool,
        theme,
        &["cron", "duration", "job_id"],
        ToolLineKind::Dim,
        vec!["schedule".to_owned()],
    )
}

pub(super) fn present_irc(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    build_standard_card(
        "irc",
        tool,
        theme,
        &["channel", "recipient", "to"],
        ToolLineKind::Normal,
        vec!["irc".to_owned()],
    )
}

pub(super) fn present_forum(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    build_standard_card(
        "forum",
        tool,
        theme,
        &["topic", "action", "query"],
        ToolLineKind::Normal,
        vec!["forum".to_owned()],
    )
}

pub(super) fn present_changes(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    let mut card = build_standard_card(
        "changes",
        tool,
        theme,
        &["scope", "base", "ref"],
        ToolLineKind::Normal,
        vec!["changes".to_owned()],
    );
    let (added, removed) = count_diff_stats(&card.body_lines);
    if added > 0 || removed > 0 {
        card.summary_badges.push(format!("+{added} -{removed}"));
    }
    card
}

pub(super) fn present_objdump(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    build_standard_card(
        "objdump",
        tool,
        theme,
        &["binary", "path", "section"],
        ToolLineKind::Code,
        vec!["binary".to_owned()],
    )
}

pub(super) fn present_wait(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    build_standard_card(
        "wait",
        tool,
        theme,
        &["target", "job_id", "duration"],
        ToolLineKind::Dim,
        vec!["wait".to_owned()],
    )
}

pub(super) fn present_yield(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    build_standard_card(
        "yield",
        tool,
        theme,
        &["reason", "status"],
        ToolLineKind::Accent,
        vec!["yield".to_owned()],
    )
}

pub(super) fn present_goal(tool: &ToolExecutionView, theme: &OmsTheme) -> PresentedToolCard {
    build_standard_card(
        "goal",
        tool,
        theme,
        &["goal", "title", "status"],
        ToolLineKind::Success,
        vec!["goal".to_owned()],
    )
}

pub(super) fn present_autoresearch(
    tool: &ToolExecutionView,
    theme: &OmsTheme,
) -> PresentedToolCard {
    build_standard_card(
        "autoresearch",
        tool,
        theme,
        &["hypothesis", "metric", "experiment"],
        ToolLineKind::Accent,
        vec!["research".to_owned()],
    )
}
