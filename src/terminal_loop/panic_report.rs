//! Keeps panic messages off the screen while the interface owns it.
//!
//! A panic does not have to end the program: the runtime turns one inside a tool into a failed call.
//! Its message would be written over the interface, which draws only what has changed and so never
//! removes it. The message of a panic that does end the program would vanish with the screen of the
//! interface.

use std::{
    backtrace::{Backtrace, BacktraceStatus},
    io::{self, Write},
    panic::{self, PanicHookInfo},
    sync::{Mutex, Once, PoisonError},
    thread,
};

/// Messages kept for the end of the session. The first ones tell the most.
const MAX_HELD: usize = 16;

/// `Some` while the interface owns the screen. A process has one panic hook and one terminal.
static HELD: Mutex<Option<Vec<String>>> = Mutex::new(None);

/// Keep panic messages from now on, until [`print_held`].
pub(super) fn hold() {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let print = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            if !keep(info) {
                print(info);
            }
        }));
    });
    *HELD.lock().unwrap_or_else(PoisonError::into_inner) = Some(Vec::new());
}

/// Print the messages kept since [`hold`]. The screen must be restored.
pub(super) fn print_held() {
    for message in take_held() {
        #[expect(
            clippy::let_underscore_must_use,
            reason = "there is no other place to report to if stderr is gone"
        )]
        let _ = writeln!(io::stderr(), "\n{message}");
    }
}

fn take_held() -> Vec<String> {
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    held.take().unwrap_or_default()
}

/// Returns whether the interface owns the screen, so that the message must not be printed now.
fn keep(info: &PanicHookInfo<'_>) -> bool {
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(messages) = held.as_mut() else {
        return false;
    };
    if messages.len() < MAX_HELD {
        let current = thread::current();
        let mut message = format!("thread '{}' {info}", current.name().unwrap_or("<unnamed>"));
        // Empty unless `RUST_BACKTRACE` asks for it.
        let backtrace = Backtrace::capture();
        if backtrace.status() == BacktraceStatus::Captured {
            message = format!("{message}\nstack backtrace:\n{backtrace}");
        }
        messages.push(message);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panic_is_reported_after_the_interface_has_left_the_screen() {
        hold();
        for _ in 0..=MAX_HELD {
            let panicking = thread::Builder::new()
                .name("worker".to_owned())
                .spawn(|| panic!("tool broke"));
            assert!(panicking.unwrap().join().is_err());
        }
        let held = take_held();
        assert_eq!(held.len(), MAX_HELD);
        assert!(
            held[0].starts_with("thread 'worker' panicked at ") && held[0].contains("\ntool broke"),
            "{}",
            held[0]
        );
        assert_eq!(take_held(), [] as [String; 0]);
    }
}
