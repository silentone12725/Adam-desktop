//! Leaving, whatever way it happens. A quit from the app and a signal (Ctrl-C, `kill`, logout, the terminal closing) both
//! end the event loop; [`Closing`] then gives everything back, and does so too when a panic unwinds out of `main`. What a
//! force kill leaves behind is swept at the next start.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

static ASKED: AtomicBool = AtomicBool::new(false);

/// Whether the system asked the process to end. The desk loop quits the app on it.
pub(crate) fn asked() -> bool {
    ASKED.load(Ordering::Relaxed)
}

/// SIGINT, SIGTERM and SIGHUP ask for a quit; a second one ends the process at once.
pub(crate) fn watch_signals() {
    #[cfg(unix)]
    {
        extern "C" fn on_signal(_: libc::c_int) {
            // Only async-signal-safe calls here.
            if ASKED.swap(true, Ordering::Relaxed) {
                unsafe { libc::_exit(1) };
            }
        }
        let handler: extern "C" fn(libc::c_int) = on_signal;
        for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            unsafe { libc::signal(signal, handler as libc::sighandler_t) };
        }
        // For an event loop that is stuck or gone: the engine is stopped from here and the process ended.
        std::thread::spawn(|| {
            while !asked() {
                std::thread::sleep(Duration::from_millis(200));
            }
            std::thread::sleep(Duration::from_secs(8));
            end_after(Duration::from_secs(10), false);
            crate::engine::shutdown();
            crate::web_signin::clean_up();
            end_now(1);
        });
    }
}

/// Ends the process once our own cleanup is done. On Unix `_exit`: `exit` also runs the exit handlers of the libraries
/// loaded here, and one of them waits for a thread that never stops, so the process stayed for good.
fn end_now(code: i32) -> ! {
    let _ = std::io::Write::flush(&mut std::io::stdout());
    #[cfg(unix)]
    unsafe {
        libc::_exit(code)
    }
    #[cfg(not(unix))]
    std::process::exit(code)
}

/// An engine stuck inside Apple's libraries must not hold the exit, or a restart, back for good.
fn end_after(wait: Duration, restart: bool) {
    std::thread::spawn(move || {
        std::thread::sleep(wait);
        if restart {
            crate::relaunch();
        }
        end_now(1);
    });
}

/// Dropped on the way out of `main`: the sound card and the Apple session's lock go back before the process ends.
pub(crate) struct Closing;

impl Drop for Closing {
    fn drop(&mut self) {
        let restart = crate::engine::restart_requested();
        crate::tray::remove_icon();
        crate::instance::cleanup();
        end_after(Duration::from_secs(10), restart);
        crate::engine::shutdown();
        crate::web_signin::clean_up();
        if restart {
            crate::relaunch();
        }
        // Not left to a return from `main`, which ends in `exit`. A panic keeps its failing status.
        end_now(if std::thread::panicking() { 101 } else { 0 });
    }
}
