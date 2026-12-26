//! Messages that the user has sent with `Ctrl+Enter` or `Ctrl+Q` and that wait for their turn.
//!
//! The host runs them in the order in which they were sent. This queue only shows what waits there:
//! an entry goes when the host reports that the message has left its queue.
//!
//! **Security Note (`R16`)**: Queued prompts are sanitized user text and NEVER carry or influence
//! capability approvals.

use crate::tsp::sanitize_terminal_text;

/// Maximum queued steering + follow-up messages retained at once (`CS-37`).
pub const MAX_STEERING_QUEUE_ITEMS: usize = 64;

/// Maximum byte length accepted for a single queued message (`CS-37`).
pub const MAX_QUEUED_MESSAGE_BYTES: usize = 32 * 1024;

/// How the user has queued a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SteeringKind {
    /// Steering message (`Ctrl+Enter`), sent whether a turn runs or not.
    Steer,
    /// Follow-up message (`Ctrl+Q`), sent only while a turn runs.
    FollowUp,
}

impl SteeringKind {
    /// Short heading label shown in the dock queue widget.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Steer => "Steering after this turn",
            Self::FollowUp => "After yield",
        }
    }
}

/// One queued mid-turn message waiting above the composer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedTurnMessage {
    pub id: u64,
    pub kind: SteeringKind,
    /// For display, and cut at [`MAX_QUEUED_MESSAGE_BYTES`]. The host has the whole text.
    pub text: String,
    pub queued_at_ms: u64,
}

/// Bounded queue holding pending mid-turn steering and follow-up messages (`CS-37`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SteeringQueue {
    items: Vec<QueuedTurnMessage>,
    next_id: u64,
}

impl SteeringQueue {
    /// Create an empty steering queue.
    pub fn new() -> Self {
        Self::default()
    }

    /// Enqueue a sanitized steering or follow-up message.
    ///
    /// Returns `Some(id)` on success, or `None` when empty or the bounded capacity is full
    /// (fail-closed `CS-34`/`CS-37`).
    pub fn enqueue(
        &mut self,
        kind: SteeringKind,
        raw_text: impl AsRef<str>,
        now_ms: u64,
    ) -> Option<u64> {
        if self.items.len() >= MAX_STEERING_QUEUE_ITEMS {
            return None;
        }
        let clean = sanitize_terminal_text(raw_text.as_ref());
        let trimmed = clean.trim();
        if trimmed.is_empty() {
            return None;
        }
        let bounded = truncate_utf8_bytes(trimmed, MAX_QUEUED_MESSAGE_BYTES);
        self.next_id = self.next_id.saturating_add(1);
        let id = self.next_id;
        self.items.push(QueuedTurnMessage {
            id,
            kind,
            text: bounded,
            queued_at_ms: now_ms,
        });
        Some(id)
    }

    /// Pop the oldest queued immediate steering message (FIFO).
    pub fn pop_next_steer(&mut self) -> Option<QueuedTurnMessage> {
        let pos = self
            .items
            .iter()
            .position(|item| item.kind == SteeringKind::Steer)?;
        Some(self.items.remove(pos))
    }

    /// Pop the oldest queued follow-up message (FIFO).
    pub fn pop_next_follow_up(&mut self) -> Option<QueuedTurnMessage> {
        let pos = self
            .items
            .iter()
            .position(|item| item.kind == SteeringKind::FollowUp)?;
        Some(self.items.remove(pos))
    }

    /// Pop the next message ready for delivery, prioritizing immediate `Steer` over `FollowUp`.
    pub fn pop_next_ready(&mut self) -> Option<QueuedTurnMessage> {
        self.pop_next_steer().or_else(|| self.pop_next_follow_up())
    }

    /// Remove a specific queued message by ID. Returns `true` if found and removed.
    pub fn remove(&mut self, id: u64) -> bool {
        let before = self.items.len();
        self.items.retain(|item| item.id != id);
        self.items.len() != before
    }

    /// Clear all queued steering and follow-up messages.
    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// All currently queued items in insertion order.
    pub fn items(&self) -> &[QueuedTurnMessage] {
        &self.items
    }

    /// Count of pending immediate steering messages.
    pub fn steer_count(&self) -> usize {
        self.items
            .iter()
            .filter(|item| item.kind == SteeringKind::Steer)
            .count()
    }

    /// Count of pending post-yield follow-up messages.
    pub fn follow_up_count(&self) -> usize {
        self.items
            .iter()
            .filter(|item| item.kind == SteeringKind::FollowUp)
            .count()
    }

    /// Total queued messages across both priorities.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether no messages are currently queued.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

fn truncate_utf8_bytes(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or("").to_owned()
}
