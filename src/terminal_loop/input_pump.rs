//! Reads terminal input on a blocking thread.

use std::{
    io,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use crossterm::event;
use tokio::sync::mpsc;

use super::{
    messages::TerminalInputEvent,
    paste_detection::{BurstDetector, InputDetector, PasteDetector},
};

/// Whether the console reports pasted text as key presses.
const PASTE_ARRIVES_AS_KEYS: bool = cfg!(windows);

/// Send all terminal input to `input_tx` until `stop` is set, the receiver is gone or reading
/// fails. The error is the last item sent.
pub(super) fn pump_terminal_input(
    stop: &AtomicBool,
    poll_timeout: Duration,
    input_tx: &mpsc::Sender<io::Result<TerminalInputEvent>>,
) {
    if PASTE_ARRIVES_AS_KEYS {
        pump_through(PasteDetector::default(), stop, poll_timeout, input_tx);
    } else {
        pump_through(BurstDetector::default(), stop, poll_timeout, input_tx);
    }
}

fn pump_through(
    mut detector: impl InputDetector,
    stop: &AtomicBool,
    poll_timeout: Duration,
    input_tx: &mpsc::Sender<io::Result<TerminalInputEvent>>,
) {
    let mut ready = Vec::new();
    while !stop.load(Ordering::Relaxed) {
        if let Err(error) = read_events(&mut detector, poll_timeout, &mut ready) {
            #[expect(
                clippy::let_underscore_must_use,
                reason = "the receiver is gone only when the session is shutting down"
            )]
            let _ = input_tx.blocking_send(Err(error));
            return;
        }
        for event in ready.drain(..) {
            if input_tx.blocking_send(Ok(event)).is_err() {
                return;
            }
        }
    }
}

/// Wait for one event, or for the pause that completes the waiting keys of `detector`.
fn read_events(
    detector: &mut impl InputDetector,
    poll_timeout: Duration,
    out: &mut Vec<TerminalInputEvent>,
) -> io::Result<()> {
    let pending_gap = detector.pending_gap();
    // If this thread was held up, input can be waiting although the time is over.
    if event::poll(pending_gap.unwrap_or(poll_timeout))?
        || (pending_gap.is_some() && event::poll(Duration::ZERO)?)
    {
        detector.push(event::read()?, out);
    } else {
        detector.finish(out);
    }
    Ok(())
}
