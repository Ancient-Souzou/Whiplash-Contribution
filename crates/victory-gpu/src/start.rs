//! The start without a button press (`VICTORY_AUTO_START=1`; off by default).
//!
//! The title's first screen ("ACCOUNT PICKER (Y) / PLAYER (A)" on an empty
//! purple picture) waits for a button before it goes on. There is one offline
//! user and no picker here, so the screen has nothing to offer: with the
//! switch on, the pads' A is pressed for the title while that screen is
//! shown, and only then (the title's cards and intro behind it are not ours
//! to press through: run 2026-11-28 17:01 pressed until the world came and
//! skipped them).
//!
//! The screen is known by its picture: the presenter samples what the title
//! presents (`host::splash`) and says whether it is one flat purple
//! ([`flat_purple`]). After `SEEN` such presents in a row the screen is on:
//! A is held `HELD` of every `EVERY`, the first time `FIRST` after. One
//! present that is not purple stops the presses; `GONE` in a row end the
//! start. It also ends when the picture is the world's (`WORLD_DRAWS` draws
//! a frame for `WORLD_FRAMES` presents), when the picture cannot be read, or
//! `VICTORY_AUTO_START_SECONDS` (90) after the first present or pad read.
//!
//! Which end it was is printed once. While the start lasts the presenter
//! shows `VICTORY_SPLASH`'s picture instead of the title's. `VICTORY_SPLASH`
//! without `VICTORY_AUTO_START`: the picture and no presses; the screen then
//! stays, with our picture, until the user presses.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// The title needs to see the button come up between two presses, and a
/// press must not last into the screen behind this one.
const FIRST: Duration = Duration::from_millis(400);
const HELD: Duration = Duration::from_millis(200);
const EVERY: Duration = Duration::from_millis(2000);

/// Presents in a row that make the screen shown, and gone.
const SEEN: u32 = 3;
const GONE: u32 = 6;
/// Presents in a row without a readable picture that end the start.
const UNREAD: u32 = 60;

/// A frame of the world draws thousands of times; the start screen, the
/// logos and loading a few dozen.
const WORLD_DRAWS: u64 = 500;
const WORLD_FRAMES: u32 = 20;

const PENDING: u8 = 0;
const OFF: u8 = 1;
const SCREEN_GONE: u8 = 2;
const WORLD: u8 = 3;
const TIME: u8 = 4;
const NO_PICTURE: u8 = 5;
const NOT_SEEN: u8 = 6;

static STATE: AtomicU8 = AtomicU8::new(PENDING);
/// The first screen is being presented.
static ON_SCREEN: AtomicBool = AtomicBool::new(false);
/// When it was first.
static SCREEN_AT: OnceLock<Instant> = OnceLock::new();

/// The start is watched: A is to be pressed, or a picture is to be shown
/// over the first screen (`VICTORY_SPLASH` alone: the picture, with the
/// screen's prompts, until the user's own press makes the screen go).
fn asked() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| presses() || std::env::var_os("VICTORY_SPLASH").is_some_and(|p| !p.is_empty()))
}

/// A is pressed for the title (`VICTORY_AUTO_START=1`).
fn presses() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("VICTORY_AUTO_START"))
}

fn limit() -> Duration {
    static LIMIT: OnceLock<Duration> = OnceLock::new();
    *LIMIT.get_or_init(|| {
        let seconds = std::env::var("VICTORY_AUTO_START_SECONDS").ok().and_then(|v| v.trim().parse::<f64>().ok());
        Duration::try_from_secs_f64(seconds.unwrap_or(90.0)).unwrap_or(Duration::from_secs(90))
    })
}

/// How long the first screen may take to come (`VICTORY_AUTO_START_WAIT`, 25 s):
/// not seen by then, the start is over, so that our picture never hides a
/// screen that waits for the user.
fn wait() -> Duration {
    static WAIT: OnceLock<Duration> = OnceLock::new();
    *WAIT.get_or_init(|| {
        let seconds = std::env::var("VICTORY_AUTO_START_WAIT").ok().and_then(|v| v.trim().parse::<f64>().ok());
        Duration::try_from_secs_f64(seconds.unwrap_or(25.0)).unwrap_or(Duration::from_secs(25))
    })
}

/// The first present or read of the pads.
fn began() -> Instant {
    static BEGAN: OnceLock<Instant> = OnceLock::new();
    *BEGAN.get_or_init(Instant::now)
}

fn over(why: u8) {
    if STATE.compare_exchange(PENDING, why, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    ON_SCREEN.store(false, Ordering::Relaxed);
    let what = match why {
        SCREEN_GONE => "the first screen is gone",
        WORLD => "the picture is the world's; the first screen was not seen to go",
        NO_PICTURE => "the title's picture cannot be read; nothing was pressed",
        NOT_SEEN => "the first screen did not come in time; nothing was pressed",
        _ => "the time limit",
    };
    let after = began().elapsed().as_secs_f64();
    let screen = SCREEN_AT.get().map(|at| at.duration_since(began()).as_secs_f64());
    match screen {
        Some(at) => println!("auto start: over after {after:.1} s ({what}); the first screen came at {at:.1} s"),
        None => println!("auto start: over after {after:.1} s ({what}); the first screen was never seen"),
    }
    tracing::info!(after, what, ?screen, "auto start: over");
}

/// The first screen is being presented (as of a few presents ago).
pub(crate) fn on_screen() -> bool {
    ON_SCREEN.load(Ordering::Relaxed)
}

/// The start is still on: the switch is on and none of the ends came.
pub fn pending() -> bool {
    match STATE.load(Ordering::Relaxed) {
        PENDING if asked() => true,
        PENDING => {
            STATE.store(OFF, Ordering::Relaxed);
            false
        }
        _ => false,
    }
}

/// Whether A is held for the title now. Asked at every read of the pads.
pub fn press() -> bool {
    if !presses() || !pending() {
        return false;
    }
    if began().elapsed() >= limit() {
        over(TIME);
        return false;
    }
    ON_SCREEN.load(Ordering::Relaxed) && SCREEN_AT.get().is_some_and(|at| held(at.elapsed()))
}

/// `since`: how long the screen has been on.
fn held(since: Duration) -> bool {
    since.checked_sub(FIRST).is_some_and(|since| since.as_millis() % EVERY.as_millis() < HELD.as_millis())
}

/// A frame is presented. `drawn`: the draws since the run began; `screen`:
/// whether the title's picture a few presents ago was the first screen's,
/// `None` when it cannot be told.
pub(crate) fn presented(drawn: u64, screen: Option<bool>) {
    static BEFORE: AtomicU64 = AtomicU64::new(0);
    static WORLD_ROW: AtomicU32 = AtomicU32::new(0);
    static PURPLE_ROW: AtomicU32 = AtomicU32::new(0);
    static OTHER_ROW: AtomicU32 = AtomicU32::new(0);
    static UNREAD_ROW: AtomicU32 = AtomicU32::new(0);
    if !pending() {
        return;
    }
    // (Without presses of ours the screen stays until the user's: no limit to that.)
    if presses() && began().elapsed() >= limit() {
        return over(TIME);
    }
    if SCREEN_AT.get().is_none() && began().elapsed() >= wait() {
        return over(NOT_SEEN);
    }
    let frame = drawn.saturating_sub(BEFORE.swap(drawn, Ordering::Relaxed));
    if frame < WORLD_DRAWS {
        WORLD_ROW.store(0, Ordering::Relaxed);
    } else if WORLD_ROW.fetch_add(1, Ordering::Relaxed) + 1 >= WORLD_FRAMES {
        return over(WORLD);
    }
    match screen {
        Some(true) => {
            UNREAD_ROW.store(0, Ordering::Relaxed);
            OTHER_ROW.store(0, Ordering::Relaxed);
            if PURPLE_ROW.fetch_add(1, Ordering::Relaxed) + 1 >= SEEN {
                SCREEN_AT.get_or_init(Instant::now);
                ON_SCREEN.store(true, Ordering::Relaxed);
            }
        }
        Some(false) => {
            UNREAD_ROW.store(0, Ordering::Relaxed);
            PURPLE_ROW.store(0, Ordering::Relaxed);
            ON_SCREEN.store(false, Ordering::Relaxed);
            if SCREEN_AT.get().is_some() && OTHER_ROW.fetch_add(1, Ordering::Relaxed) + 1 >= GONE {
                over(SCREEN_GONE);
            }
        }
        None => {
            ON_SCREEN.store(false, Ordering::Relaxed);
            if UNREAD_ROW.fetch_add(1, Ordering::Relaxed) + 1 >= UNREAD {
                over(NO_PICTURE);
            }
        }
    }
}

/// Of colours (red, green, blue) sampled from across a picture: the share
/// in a hundred that are alike (the colour most have, in steps of 16, and
/// its neighbours), and their mean.
pub(crate) fn judged(samples: &[[u8; 3]]) -> (usize, [i32; 3]) {
    if samples.is_empty() {
        return (0, [0; 3]);
    }
    let cell = |c: [u8; 3]| c.map(|v| v >> 4);
    let mut cells: Vec<[u8; 3]> = samples.iter().map(|&c| cell(c)).collect();
    cells.sort_unstable();
    let most = cells.chunk_by(|a, b| a == b).max_by_key(|run| run.len()).map_or([0; 3], |run| run[0]);
    let alike: Vec<[u8; 3]> =
        samples.iter().copied().filter(|&c| cell(c).iter().zip(most).all(|(&a, b)| a.abs_diff(b) <= 1)).collect();
    let mean = |i: usize| (alike.iter().map(|c| u32::from(c[i])).sum::<u32>() / alike.len().max(1) as u32) as i32;
    (alike.len() * 100 / samples.len(), [mean(0), mean(1), mean(2)])
}

/// The first screen's colour as the title presents it (start check
/// 2026-11-28 17:20, format R8G8B8A8: 97 in 100 samples this, the rest its
/// two lines of text; a monitor shows it purple).
pub(crate) const SCREEN: [i32; 3] = [32, 32, 44];

/// Whether the picture these colours were sampled from is the first
/// screen's: nine in ten of them alike, and that colour `SCREEN` within 10 a
/// part (a loading picture is black, a card mostly black or white).
pub(crate) fn flat_purple(samples: &[[u8; 3]]) -> bool {
    let (share, colour) = judged(samples);
    share >= 90 && colour.iter().zip(SCREEN).all(|(&is, screen)| (is - screen).abs() <= 10)
}

/// `VICTORY_AUTO_START_TRACE=1`: what the samples say, once a second.
pub(crate) fn trace() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| crate::switch::on("VICTORY_AUTO_START_TRACE"))
}

/// Music while the start lasts (`VICTORY_SPLASH_MUSIC=<file>`: an mp3 or wav,
/// played again and again; `VICTORY_SPLASH_MUSIC_VOLUME` 0 to 100, 60): the
/// title's first screen is silent. Begun at the first present that shows
/// our picture; faded out over half a second when the start is over.
///
/// Played through the system's media control interface on a thread of its
/// own: its commands must all come from the thread that opened the file.
#[cfg(windows)]
pub(crate) fn music() {
    #[link(name = "winmm")]
    unsafe extern "system" {
        fn mciSendStringW(command: *const u16, answer: *mut u16, room: u32, window: *mut std::ffi::c_void) -> u32;
    }
    /// The command's error code, 0 for none.
    fn say(command: &str) -> u32 {
        let wide: Vec<u16> = command.encode_utf16().chain([0]).collect();
        // SAFETY: a command that ends in 0; no answer and no window asked.
        unsafe { mciSendStringW(wide.as_ptr(), std::ptr::null_mut(), 0, std::ptr::null_mut()) }
    }
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let Some(file) = std::env::var("VICTORY_SPLASH_MUSIC").ok().filter(|f| !f.trim().is_empty()) else { return };
        let volume = std::env::var("VICTORY_SPLASH_MUSIC_VOLUME").ok().and_then(|v| v.trim().parse::<u32>().ok());
        let volume = volume.unwrap_or(60).min(100) * 10;
        let play = move || {
            // (A wav too is opened as this kind: the wave kind does not play again by itself.)
            let opened = say(&format!("open \"{}\" type mpegvideo alias victory_start", file.replace('"', "")));
            if opened != 0 {
                println!("start music: {file} cannot be opened (error {opened}); none");
                return;
            }
            say(&format!("setaudio victory_start volume to {volume}"));
            let played = say("play victory_start repeat");
            println!("start music: {file}, volume {} (error {played})", volume / 10);
            while pending() {
                std::thread::sleep(Duration::from_millis(40));
            }
            for step in (0..10).rev() {
                say(&format!("setaudio victory_start volume to {}", volume * step / 10));
                std::thread::sleep(Duration::from_millis(50));
            }
            say("stop victory_start");
            say("close victory_start");
        };
        if std::thread::Builder::new().name("start music".into()).spawn(play).is_err() {
            tracing::warn!("no thread for the start's music");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_comes_up_between_two_and_waits_for_the_screen() {
        let at = |ms| held(Duration::from_millis(ms));
        assert!(!at(0) && !at(399) && at(400) && at(599) && !at(600) && !at(2399) && at(2400));
    }

    #[test]
    fn the_first_screen_is_a_flat_purple_one() {
        let mut screen = vec![[32u8, 32, 44]; 144];
        assert!(flat_purple(&screen));
        // Its text (the start check: 3 in 100 samples).
        screen[..5].fill([240, 240, 240]);
        assert!(flat_purple(&screen));
        // Slight noise.
        screen[40..80].fill([36, 30, 48]);
        assert!(flat_purple(&screen));
        // Half of it something else: a fade, a card.
        screen[..80].fill([0, 0, 0]);
        assert!(!flat_purple(&screen));
        // Black, white, a blue sky, a real purple, the screen half faded out: not it.
        assert!(!flat_purple(&[[0, 0, 0]; 144]));
        assert!(!flat_purple(&[[250, 250, 250]; 144]));
        assert!(!flat_purple(&[[60, 120, 220]; 144]));
        assert!(!flat_purple(&[[88, 40, 150]; 144]));
        assert!(!flat_purple(&[[16, 16, 22]; 144]));
        assert!(!flat_purple(&[]));
    }
}
