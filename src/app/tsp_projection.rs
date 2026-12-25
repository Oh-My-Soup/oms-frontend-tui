//! Projection of the state into Tern Surface Protocol frames.

use oms_contracts::{BranchId, LeaseEpoch, SessionId};
use serde_json::{Value, json};

use super::{TranscriptEntry, TuiAppState};
use crate::{
    overlay::Overlay,
    tsp::{
        SurfaceRegion, TspFrame, TspVerb, sanitize_approval_single_line, sanitize_approval_text,
    },
};

impl TuiAppState {
    /// Project the current TUI state into Tern Surface Protocol frames covering all
    /// 3 semantic regions (`Main`, `Dock`, and optional `Layer`).
    pub fn project_tsp_frames(&self, surface_id: &str) -> Vec<TspFrame> {
        let mut frames = Vec::with_capacity(3);

        let main_items: Vec<Value> = self
            .transcript
            .iter()
            .map(|entry| match entry {
                TranscriptEntry::User { text } => json!({ "kind": "user", "text": text }),
                TranscriptEntry::Assistant {
                    turn_id,
                    text,
                    completed,
                    finish_reason,
                } => json!({
                    "kind": "assistant",
                    "turn_id": turn_id.as_u64(),
                    "text": text,
                    "completed": completed,
                    "finish_reason": finish_reason,
                }),
                TranscriptEntry::Tool(tool) => json!({
                    "kind": "tool",
                    "logical_call_id": tool.logical_call_id.as_u64(),
                    "tool_name": tool.tool_name,
                    "state": format!("{:?}", tool.state),
                    "progress": tool.progress_messages,
                    "output": tool.output_text,
                    "details": tool.details_lines,
                    "is_error": tool.is_error,
                    "summary": tool.terminal_summary,
                }),
                TranscriptEntry::Notice {
                    level,
                    code,
                    message,
                } => json!({
                    "kind": "notice",
                    "level": format!("{level:?}"),
                    "code": code,
                    "message": message,
                }),
            })
            .collect();

        frames.push(TspFrame::for_region(
            TspVerb::Frame,
            SurfaceRegion::Main,
            json!({
                "surface_id": surface_id,
                "entries": main_items,
            }),
        ));

        frames.push(TspFrame::for_region(
            TspVerb::Frame,
            SurfaceRegion::Dock,
            json!({
                "surface_id": surface_id,
                "session_id": self.dock.session_id.map(SessionId::as_u64),
                "branch_id": self.dock.branch_id.map(BranchId::as_u64),
                "lease_epoch": self.dock.lease_epoch.map(LeaseEpoch::as_u64),
                "status": self.dock.status_label,
                "approval_mode": self.chrome.approval.label(),
                "credits": self.dock.tsp_credits_available,
            }),
        ));

        if let Some(modal) = &self.approval_modal {
            frames.push(TspFrame::for_region(
                TspVerb::Frame,
                SurfaceRegion::Layer,
                json!({
                    "surface_id": surface_id,
                    "modal": "trusted_approval",
                    "approval_id": sanitize_approval_single_line(&modal.request.approval_id),
                    "severity": modal.request.severity,
                    "summary": sanitize_approval_text(&modal.request.summary),
                    "tool_id": sanitize_approval_single_line(&modal.request.binding.tool_id),
                    "lease_epoch": modal.request.binding.lease_epoch.as_u64(),
                }),
            ));
        } else if let Some(overlay) = self.overlay().filter(|_| self.has_active_overlay()) {
            frames.push(TspFrame::for_region(
                TspVerb::Frame,
                SurfaceRegion::Layer,
                self.project_panel(surface_id, overlay),
            ));
        } else if let Some(host_req) = self
            .dock
            .pending_host_ui
            .as_ref()
            .filter(|_| !self.host_ui_dialog.is_hidden())
        {
            frames.push(TspFrame::for_region(
                TspVerb::Frame,
                SurfaceRegion::Layer,
                json!({
                    "surface_id": surface_id,
                    "modal": "host_ui",
                    "request": host_req,
                }),
            ));
        }

        frames
    }

    fn project_panel(&self, surface_id: &str, overlay: &Overlay) -> Value {
        match overlay {
            Overlay::Sessions(picker) => {
                let sessions: Vec<Value> = picker
                    .visible()
                    .into_iter()
                    .map(|session| {
                        json!({
                            "session_id": session.session_id.as_u64(),
                            "branch_id": session.branch_id.as_u64(),
                            "headline": session.headline(),
                            "turns": session.turn_count,
                            "is_current": session.is_current,
                        })
                    })
                    .collect();
                json!({
                    "surface_id": surface_id,
                    "modal": "session_picker",
                    "filter": picker.filter().text(),
                    "selected": picker.selected_index(),
                    "sessions": sessions,
                })
            }
            Overlay::Settings(panel) => {
                let rows = self.settings_rows();
                let settings: Vec<Value> = panel
                    .visible(&rows)
                    .into_iter()
                    .map(|row| {
                        json!({
                            "name": row.key.name(),
                            "value": self.pending_settings().shown_value(row),
                            "is_editable": row.is_editable(),
                            "is_pending": self.pending_settings().value(row.key).is_some(),
                        })
                    })
                    .collect();
                json!({
                    "surface_id": surface_id,
                    "modal": "settings",
                    "filter": panel.filter().text(),
                    "selected": panel.clamped_selected_index(settings.len()),
                    "settings": settings,
                })
            }
            Overlay::ModelPicker(picker) => json!({
                "surface_id": surface_id,
                "modal": "model_picker",
                "persistent": picker.is_persistent(),
                "filter": picker.filter().text(),
                "selected": picker.selected_index(),
                "count": picker.visible().len(),
            }),
            Overlay::Thinking(selector) => json!({
                "surface_id": surface_id,
                "modal": "thinking_selector",
                "current": selector.current().as_str(),
                "selected": selector.selected_index(),
            }),
            Overlay::Tree(tree) => json!({
                "surface_id": surface_id,
                "modal": "tree",
                "mode": tree.mode().as_str(),
                "filter": tree.filter().text(),
                "selected": tree.selected_index(),
                "count": tree.visible().len(),
            }),
            Overlay::Rewind(rewind) => json!({
                "surface_id": surface_id,
                "modal": "rewind",
                "filter": rewind.filter().text(),
                "selected": rewind.selected_index(),
                "count": rewind.visible().len(),
            }),
            Overlay::HistorySearch(history) => json!({
                "surface_id": surface_id,
                "modal": "history_search",
                "filter": history.filter().text(),
                "selected": history.selected_index(),
            }),
            Overlay::TranscriptSearch(search) => json!({
                "surface_id": surface_id,
                "modal": "transcript_search",
                "filter": search.filter().text(),
                "selected": search.selected_index(),
            }),
            Overlay::PtyConsole(pty) => json!({
                "surface_id": surface_id,
                "modal": "pty_console",
                "pty_id": pty.pty_id(),
                "title": pty.title(),
                "minimized": pty.is_minimized(),
                "exited": pty.exited(),
            }),
            Overlay::SecretPaste(prompt) => json!({
                "surface_id": surface_id,
                "modal": "secret_paste_prompt",
                "detected_kinds": prompt.pending().detected_kinds(),
                "byte_len": prompt.pending().byte_len(),
                "selected": prompt.selected_index(),
            }),
            Overlay::Hotkeys(hotkeys) => json!({
                "surface_id": surface_id,
                "modal": "hotkeys",
                "filter": hotkeys.filter().text(),
                "selected": hotkeys.selected_index(),
                "conflicts": hotkeys.conflicts().len(),
            }),
            Overlay::Context(ctx) => json!({
                "surface_id": surface_id,
                "modal": "context",
                "tab": ctx.active_tab().label(),
                "used_tokens": ctx.used_tokens(),
                "window_tokens": ctx.window_tokens(),
                "occupancy_percent": ctx.occupancy_percent(),
            }),
            Overlay::BranchGraph(graph) => json!({
                "surface_id": surface_id,
                "modal": "branch_graph",
                "filter": graph.filter().text(),
                "selected": graph.selected_index(),
                "count": graph.visible().len(),
            }),
            Overlay::Btw(btw) => json!({
                "surface_id": surface_id,
                "modal": "btw",
                "question": btw.question(),
                "status": format!("{:?}", btw.status()),
                "copied": btw.is_copied(),
                "injected": btw.is_injected(),
            }),
            Overlay::CopyExtractor(extractor) => json!({
                "surface_id": surface_id,
                "modal": "copy_extractor",
                "kind": extractor.kind_filter().label(),
                "filter": extractor.filter().text(),
                "selected": extractor.selected_index(),
                "count": extractor.visible().len(),
            }),
            Overlay::LinkBrowser(browser) => json!({
                "surface_id": surface_id,
                "modal": "link_browser",
                "filter": browser.filter().text(),
                "selected": browser.selected_index(),
                "count": browser.visible().len(),
            }),
            Overlay::SetupWizard(wizard) => json!({
                "surface_id": surface_id,
                "modal": "setup_wizard",
                "scene": wizard.scene().step_label(),
                "scene_index": wizard.scene_index(),
                "total_scenes": wizard.total_scenes(),
            }),
        }
    }
}
