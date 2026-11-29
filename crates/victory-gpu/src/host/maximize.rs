//! `VICTORY_MAXIMIZED=1` (off; not with `VICTORY_FULLSCREEN`): the window the
//! picture is shown in is maximized, with its caption and borders. As it
//! comes it is about the work area's size but not maximized (a little off
//! the screen's edges; the user maximized it by hand every run).
//!
//! Asked for from the presenter, of the window the swap chain is on: that is
//! the one the picture is in, whichever of the process's it is (an attempt
//! from the title's window creation, 2026-11-28, acted on another, seconds
//! late). For the first `WATCH` of a run it is looked at every `EVERY`
//! presents and asked again if something made it a plain window again; after
//! that it is the user's. What came of it is printed once.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{IsIconic, IsZoomed, SW_MAXIMIZE, ShowWindowAsync};

const WATCH: Duration = Duration::from_secs(12);
const EVERY: u32 = 20;

fn asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let fullscreen = std::env::var_os("VICTORY_FULLSCREEN").is_some_and(|v| v == "1" || v == "stretch");
        !fullscreen && std::env::var_os("VICTORY_MAXIMIZED").is_some_and(|v| v == "1")
    })
}

/// A frame was presented in `hwnd`.
pub(super) fn presented(hwnd: HWND) {
    static SINCE: OnceLock<Instant> = OnceLock::new();
    static PRESENTS: AtomicU32 = AtomicU32::new(0);
    static ASKS: AtomicU32 = AtomicU32::new(0);
    static OVER: AtomicBool = AtomicBool::new(false);
    if !asked() || OVER.load(Ordering::Relaxed) {
        return;
    }
    let since = SINCE.get_or_init(Instant::now).elapsed();
    // SAFETY: plain queries of a window of this process, and a request posted to it.
    unsafe {
        if since >= WATCH {
            OVER.store(true, Ordering::Relaxed);
            let is = if IsZoomed(hwnd).as_bool() { "maximized" } else { "NOT maximized" };
            println!("window: asked to be maximized {} time(s) in the first {} s; it is {is}", ASKS.load(Ordering::Relaxed), WATCH.as_secs());
            return;
        }
        if PRESENTS.fetch_add(1, Ordering::Relaxed) % EVERY == 0 && !IsZoomed(hwnd).as_bool() && !IsIconic(hwnd).as_bool() {
            let _ = ShowWindowAsync(hwnd, SW_MAXIMIZE);
            let asks = ASKS.fetch_add(1, Ordering::Relaxed) + 1;
            if asks == 1 {
                println!("window: asked to be maximized {:.1} s after its first picture", since.as_secs_f64());
            }
        }
    }
}
