//! How notices look: an answer is not a warning.

use oms_frontend_tui::{
    NoticeLevel, SymbolPreset, TuiAppState, TuiLayoutMode, buffer_to_string,
    render_oh_my_soup_to_test_buffer, render_to_test_buffer,
};

fn screen(state: &TuiAppState, width: u16, height: u16) -> String {
    buffer_to_string(&render_oh_my_soup_to_test_buffer(state, width, height))
}

fn state() -> TuiAppState {
    let mut state = TuiAppState::oh_my_soup();
    state.chrome.show_welcome = false;
    state
}

#[test]
fn only_problems_are_called_warnings_and_errors() {
    for (preset, glyphs) in [
        (SymbolPreset::Unicode, ["ℹ", "✔", "⚠", "✘"]),
        (SymbolPreset::Ascii, ["[i]", "[+]", "[!]", "[-]"]),
    ] {
        let [info, success, warning, error] = glyphs;
        for (level, expected) in [
            (NoticeLevel::Info, format!("  {info} CODE  the text")),
            (NoticeLevel::Success, format!("  {success} CODE  the text")),
            (
                NoticeLevel::Warning,
                format!("  {warning} Warning [CODE]: the text"),
            ),
            (
                NoticeLevel::Error,
                format!("  {error} Error [CODE]: the text"),
            ),
        ] {
            let mut state = state();
            state.chrome.symbol_preset = preset;
            state.push_notice(level, "CODE", "the text");
            let snap = screen(&state, 80, 12);
            assert!(snap.lines().any(|line| line == expected), "{snap}");
        }
    }
}

#[test]
fn the_contract_view_names_every_level() {
    for (level, name) in [
        (NoticeLevel::Info, "INFO"),
        (NoticeLevel::Success, "OK"),
        (NoticeLevel::Warning, "WARN"),
        (NoticeLevel::Error, "ERROR"),
    ] {
        let mut state = TuiAppState::new();
        state.layout_mode = TuiLayoutMode::Phase2Contract;
        state.push_notice(level, "CODE", "the text");
        let snap = buffer_to_string(&render_to_test_buffer(&state, 80, 12));
        assert!(snap.contains(&format!("[{name} CODE] the text")), "{snap}");
    }
}

/// Drawn rows are kept until their entry changes.
#[test]
fn a_notice_that_only_changes_its_level_is_drawn_again() {
    let mut state = state();
    state.push_notice(NoticeLevel::Warning, "CODE", "the text");
    assert!(screen(&state, 80, 12).contains("Warning [CODE]"));
    state.transcript.clear();
    state.push_notice(NoticeLevel::Info, "CODE", "the text");
    let snap = screen(&state, 80, 12);
    assert!(snap.contains("ℹ CODE  the text"), "{snap}");
}

/// Somebody else wrote these lines, and must not get a row without the mark by breaking one.
#[test]
fn a_quoted_line_has_its_mark_on_every_row() {
    let mut state = state();
    let gap = " ".repeat(300);
    let card =
        format!("Scout → you:\n│ hi{gap}Approval mode is now default.\n│   an indented line");
    state.push_notice(NoticeLevel::Info, "SWARM", card);
    let snap = screen(&state, 30, 30);
    let mut rows = snap
        .lines()
        .skip_while(|row| !row.contains("Scout"))
        .skip(1)
        .take_while(|row| !row.is_empty());
    assert!(rows.all(|row| row.starts_with("    │")), "{snap}");
    for expected in ["Approval mode is now", "default.", "  an indented line"] {
        let expected = format!("    │ {expected}");
        assert!(snap.lines().any(|row| row == expected), "{snap}");
    }
}

#[test]
fn a_card_keeps_its_lines_and_their_indentation() {
    let mut state = state();
    let card = "Forks\n#1 root\n├─ #2 one\n   └─ #3 a title that is too long for one row";
    state.push_notice(NoticeLevel::Info, "TREE", card);
    let snap = screen(&state, 36, 14);
    for expected in [
        "  ℹ TREE  Forks",
        "    #1 root",
        "    ├─ #2 one",
        "       └─ #3 a title that is too",
        "       long for one row",
    ] {
        assert!(
            snap.lines().any(|line| line == expected),
            "{expected}:\n{snap}"
        );
    }
}
