//! Composable multi-slot Dock HUD (`TodoHud`, `SubagentHud`, `JobLines`, `TangentsHud`,
//! `CustomWidgetSlot`) displayed cleanly above the composer (`P1`).
//!
//! **Security Note (`R16`)**: All HUD text is sanitized of ANSI/control escapes and NEVER takes
//! precedence over an active trusted `ApprovalModalState`.

use crate::{steering::SteeringQueue, tsp::sanitize_single_line};

/// Maximum tracked todo items in [`TodoHud`] (`CS-37`).
pub const MAX_TODO_HUD_ITEMS: usize = 64;

/// Maximum tracked subagents in [`SubagentHud`] (`CS-37`).
pub const MAX_SUBAGENT_HUD_ITEMS: usize = 32;

/// Maximum background job lines in [`JobLines`] (`CS-37`).
pub const MAX_JOB_HUD_LINES: usize = 16;

/// Maximum active `/btw` tangents in [`TangentsHud`] (`CS-37`).
pub const MAX_TANGENT_HUD_ITEMS: usize = 16;

/// Maximum custom widget slots in [`DockHud`] (`CS-37`).
pub const MAX_CUSTOM_WIDGET_SLOTS: usize = 8;

/// Maximum rendered lines per [`CustomWidgetSlot`] (`CS-37`).
pub const MAX_CUSTOM_WIDGET_LINES: usize = 8;

/// Completion status of one item in [`TodoHud`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TodoStatus {
    Pending,
    InProgress,
    Completed,
    Blocked,
}

impl TodoStatus {
    pub const fn badge(self, ascii: bool) -> &'static str {
        match (self, ascii) {
            (Self::Pending, false) => "○",
            (Self::Pending, true) => "[ ]",
            (Self::InProgress, false) => "◐",
            (Self::InProgress, true) => "[~]",
            (Self::Completed, false) => "✔",
            (Self::Completed, true) => "[x]",
            (Self::Blocked, false) => "⊘",
            (Self::Blocked, true) => "[!]",
        }
    }
}

/// One todo checklist item in [`TodoHud`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TodoHudItem {
    pub id: String,
    pub label: String,
    pub status: TodoStatus,
}

/// Dock slot showing live task / todo progress above the composer.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TodoHud {
    items: Vec<TodoHudItem>,
    pub visible: bool,
}

impl TodoHud {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            visible: true,
        }
    }

    pub fn set_items(&mut self, items: Vec<TodoHudItem>) {
        self.items = items
            .into_iter()
            .take(MAX_TODO_HUD_ITEMS)
            .map(|item| TodoHudItem {
                id: sanitize_single_line(&item.id),
                label: sanitize_single_line(&item.label),
                status: item.status,
            })
            .collect();
        self.visible = !self.items.is_empty();
    }

    pub fn upsert(
        &mut self,
        id: impl AsRef<str>,
        label: impl AsRef<str>,
        status: TodoStatus,
    ) -> bool {
        let clean_id = sanitize_single_line(id.as_ref());
        let clean_label = sanitize_single_line(label.as_ref());
        if let Some(existing) = self.items.iter_mut().find(|item| item.id == clean_id) {
            existing.label = clean_label;
            existing.status = status;
            self.visible = true;
            return true;
        }
        if self.items.len() >= MAX_TODO_HUD_ITEMS {
            return false;
        }
        self.items.push(TodoHudItem {
            id: clean_id,
            label: clean_label,
            status,
        });
        self.visible = true;
        true
    }

    pub fn items(&self) -> &[TodoHudItem] {
        &self.items
    }

    pub fn completed_count(&self) -> usize {
        self.items
            .iter()
            .filter(|item| item.status == TodoStatus::Completed)
            .count()
    }

    pub fn active_item(&self) -> Option<&TodoHudItem> {
        self.items
            .iter()
            .find(|item| item.status == TodoStatus::InProgress)
            .or_else(|| {
                self.items
                    .iter()
                    .find(|item| item.status == TodoStatus::Pending)
            })
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }
}

/// Lifecycle state of a tracked subagent or mesh worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SubagentStatus {
    Running,
    Waiting,
    Completed,
    Failed,
}

/// One active or recent subagent shown in [`SubagentHud`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentHudEntry {
    pub agent_id: String,
    pub role: String,
    pub model: String,
    pub status: SubagentStatus,
    pub tokens: u64,
    pub elapsed_secs: u64,
}

/// Dock slot summarizing active subagents & mesh workers.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SubagentHud {
    entries: Vec<SubagentHudEntry>,
    pub visible: bool,
}

impl SubagentHud {
    pub fn upsert(&mut self, entry: &SubagentHudEntry) -> bool {
        let clean = SubagentHudEntry {
            agent_id: sanitize_single_line(&entry.agent_id),
            role: sanitize_single_line(&entry.role),
            model: sanitize_single_line(&entry.model),
            status: entry.status,
            tokens: entry.tokens,
            elapsed_secs: entry.elapsed_secs,
        };
        if let Some(existing) = self
            .entries
            .iter_mut()
            .find(|item| item.agent_id == clean.agent_id)
        {
            *existing = clean;
            self.visible = true;
            return true;
        }
        if self.entries.len() >= MAX_SUBAGENT_HUD_ITEMS {
            return false;
        }
        self.entries.push(clean);
        self.visible = true;
        true
    }

    pub fn remove(&mut self, agent_id: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|item| item.agent_id != agent_id);
        self.entries.len() != before
    }

    pub fn entries(&self) -> &[SubagentHudEntry] {
        &self.entries
    }

    pub fn running_count(&self) -> usize {
        self.entries
            .iter()
            .filter(|item| item.status == SubagentStatus::Running)
            .count()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

/// Lifecycle state of a background job or proc-unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum JobStatus {
    Running,
    Queued,
    Done,
    Failed,
}

/// One live background job row in [`JobLines`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobLineEntry {
    pub job_id: String,
    pub command: String,
    pub status: JobStatus,
    pub progress: Option<String>,
    pub elapsed_secs: u64,
}

/// Dock slot showing live background jobs and proc units.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JobLines {
    jobs: Vec<JobLineEntry>,
    pub visible: bool,
}

impl JobLines {
    pub fn upsert(&mut self, job: &JobLineEntry) -> bool {
        let clean = JobLineEntry {
            job_id: sanitize_single_line(&job.job_id),
            command: sanitize_single_line(&job.command),
            status: job.status,
            progress: job.progress.as_deref().map(sanitize_single_line),
            elapsed_secs: job.elapsed_secs,
        };
        if let Some(existing) = self
            .jobs
            .iter_mut()
            .find(|item| item.job_id == clean.job_id)
        {
            *existing = clean;
            self.visible = true;
            return true;
        }
        if self.jobs.len() >= MAX_JOB_HUD_LINES {
            return false;
        }
        self.jobs.push(clean);
        self.visible = true;
        true
    }

    pub fn remove(&mut self, job_id: &str) -> bool {
        let before = self.jobs.len();
        self.jobs.retain(|item| item.job_id != job_id);
        self.jobs.len() != before
    }

    pub fn jobs(&self) -> &[JobLineEntry] {
        &self.jobs
    }

    pub fn running_count(&self) -> usize {
        self.jobs
            .iter()
            .filter(|item| item.status == JobStatus::Running)
            .count()
    }

    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }

    pub fn clear(&mut self) {
        self.jobs.clear();
    }
}

/// One active `/btw` side tangent tracked in [`TangentsHud`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TangentEntry {
    pub id: String,
    pub question: String,
    pub status: String,
}

/// Dock slot tracking active or completed `/btw` side tangents.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TangentsHud {
    tangents: Vec<TangentEntry>,
    pub visible: bool,
}

impl TangentsHud {
    pub fn upsert(
        &mut self,
        id: impl AsRef<str>,
        question: impl AsRef<str>,
        status: impl AsRef<str>,
    ) -> bool {
        let clean_id = sanitize_single_line(id.as_ref());
        let clean_q = sanitize_single_line(question.as_ref());
        let clean_st = sanitize_single_line(status.as_ref());
        if let Some(existing) = self.tangents.iter_mut().find(|item| item.id == clean_id) {
            existing.question = clean_q;
            existing.status = clean_st;
            self.visible = true;
            return true;
        }
        if self.tangents.len() >= MAX_TANGENT_HUD_ITEMS {
            return false;
        }
        self.tangents.push(TangentEntry {
            id: clean_id,
            question: clean_q,
            status: clean_st,
        });
        self.visible = true;
        true
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.tangents.len();
        self.tangents.retain(|item| item.id != id);
        self.tangents.len() != before
    }

    pub fn entries(&self) -> &[TangentEntry] {
        &self.tangents
    }

    pub fn is_empty(&self) -> bool {
        self.tangents.is_empty()
    }

    pub fn clear(&mut self) {
        self.tangents.clear();
    }
}

/// Extension or host-registered custom widget slot inside [`DockHud`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomWidgetSlot {
    pub slot_id: String,
    pub title: String,
    pub lines: Vec<String>,
    pub priority: u8,
    pub visible: bool,
}

impl CustomWidgetSlot {
    /// Construct a sanitized, line-bounded custom dock widget slot.
    pub fn new(
        slot_id: impl AsRef<str>,
        title: impl AsRef<str>,
        lines: Vec<String>,
        priority: u8,
    ) -> Self {
        Self {
            slot_id: sanitize_single_line(slot_id.as_ref()),
            title: sanitize_single_line(title.as_ref()),
            lines: lines
                .into_iter()
                .take(MAX_CUSTOM_WIDGET_LINES)
                .map(|line| sanitize_single_line(&line))
                .collect(),
            priority,
            visible: true,
        }
    }
}

/// Slot identifier controlling composition order in [`DockHud`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DockSlotKind {
    Todo,
    Subagents,
    Jobs,
    Tangents,
    Custom(String),
    SteeringQueue,
}

/// Composable multi-slot dock HUD state attached to [`crate::TuiAppState`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockHud {
    pub todos: TodoHud,
    pub subagents: SubagentHud,
    pub jobs: JobLines,
    pub tangents: TangentsHud,
    custom_slots: Vec<CustomWidgetSlot>,
    slot_order: Vec<DockSlotKind>,
    pub collapsed: bool,
}

impl Default for DockHud {
    fn default() -> Self {
        Self {
            todos: TodoHud::default(),
            subagents: SubagentHud::default(),
            jobs: JobLines::default(),
            tangents: TangentsHud::default(),
            custom_slots: Vec::new(),
            slot_order: vec![
                DockSlotKind::Todo,
                DockSlotKind::Subagents,
                DockSlotKind::Jobs,
                DockSlotKind::Tangents,
                DockSlotKind::SteeringQueue,
            ],
            collapsed: false,
        }
    }
}

impl DockHud {
    /// Register or update a [`CustomWidgetSlot`], sanitizing all text fields (`R16`) and
    /// keeping bounded slot and line counts (`CS-37`).
    pub fn upsert_custom_slot(&mut self, slot: CustomWidgetSlot) -> bool {
        let clean = CustomWidgetSlot {
            slot_id: sanitize_single_line(&slot.slot_id),
            title: sanitize_single_line(&slot.title),
            lines: slot
                .lines
                .into_iter()
                .take(MAX_CUSTOM_WIDGET_LINES)
                .map(|line| sanitize_single_line(&line))
                .collect(),
            priority: slot.priority,
            visible: slot.visible,
        };
        if clean.slot_id.is_empty() {
            return false;
        }
        let slot_id = clean.slot_id.clone();
        if let Some(existing) = self
            .custom_slots
            .iter_mut()
            .find(|item| item.slot_id == slot_id)
        {
            *existing = clean;
            self.custom_slots
                .sort_by_key(|item| std::cmp::Reverse(item.priority));
            return true;
        }
        if self.custom_slots.len() >= MAX_CUSTOM_WIDGET_SLOTS {
            return false;
        }
        self.custom_slots.push(clean);
        self.custom_slots
            .sort_by_key(|item| std::cmp::Reverse(item.priority));
        let kind = DockSlotKind::Custom(slot_id);
        if !self.slot_order.contains(&kind) {
            let insert_pos = self
                .slot_order
                .iter()
                .position(|slot_kind| *slot_kind == DockSlotKind::SteeringQueue)
                .unwrap_or(self.slot_order.len());
            self.slot_order.insert(insert_pos, kind);
        }
        true
    }

    /// Remove a custom widget slot by ID.
    pub fn remove_custom_slot(&mut self, slot_id: &str) -> bool {
        let before = self.custom_slots.len();
        self.custom_slots.retain(|slot| slot.slot_id != slot_id);
        self.slot_order
            .retain(|kind| !matches!(kind, DockSlotKind::Custom(id) if id == slot_id));
        self.custom_slots.len() != before
    }

    pub fn custom_slots(&self) -> &[CustomWidgetSlot] {
        &self.custom_slots
    }

    pub fn slot_order(&self) -> &[DockSlotKind] {
        &self.slot_order
    }

    pub fn set_slot_order(&mut self, order: Vec<DockSlotKind>) {
        self.slot_order = order;
    }

    /// Whether any slot (or the pending steering queue) has visible rows to render.
    pub fn has_visible_content(&self, queue: &SteeringQueue) -> bool {
        if self.collapsed {
            return !queue.is_empty();
        }
        !queue.is_empty()
            || (self.todos.visible && !self.todos.is_empty())
            || (self.subagents.visible && !self.subagents.is_empty())
            || (self.jobs.visible && !self.jobs.is_empty())
            || (self.tangents.visible && !self.tangents.is_empty())
            || self
                .custom_slots
                .iter()
                .any(|slot| slot.visible && !slot.lines.is_empty())
    }
}
