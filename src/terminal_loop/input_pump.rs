//! Reads terminal input on a blocking thread.

use std::{
    io,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use crossterm::event::{self, Event};
use tokio::sync::mpsc;

use super::{messages::TerminalInputEvent, paste_detection::PasteDetector};

/// Whether the console reports pasted text as key presses.
const PASTE_ARRIVES_AS_KEYS: bool = cfg!(windows);

/// Send all terminal input to `input_tx` until `stop` is set, the receiver is gone or reading
/// fails. The error is the last item sent.
pub(super) fn pump_terminal_input(
    stop: &AtomicBool,
    poll_timeout: Duration,
    input_tx: &mpsc::Sender<io::Result<TerminalInputEvent>>,
) {
    let mut detector = PASTE_ARRIVES_AS_KEYS.then(PasteDetector::default);
    let mut ready = Vec::new();
    while !stop.load(Ordering::Relaxed) {
        if let Err(error) = read_events(detector.as_mut(), poll_timeout, &mut ready) {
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
    detector: Option<&mut PasteDetector>,
    poll_timeout: Duration,
    out: &mut Vec<TerminalInputEvent>,
) -> io::Result<()> {
    let Some(detector) = detector else {
        if event::poll(poll_timeout)? {
            match event::read()? {
                Event::Key(key) => out.push(TerminalInputEvent::Key(key)),
                Event::Paste(text) => out.push(TerminalInputEvent::Paste(text)),
                Event::Resize(width, height) => {
                    out.push(TerminalInputEvent::Resize(width, height));
                }
                Event::FocusGained | Event::FocusLost | Event::Mouse(_) => {}
            }
        }
        return Ok(());
    };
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
