//! The VIper runtime.
//!
//! Everything here runs inside the game process, in an image with no imports of its own:
//!
//! * [`link`]: the link block the patcher filled (game base, import slots, embedded config).
//! * [`sys`]: the OS and CRT through the game's import slots: heap, `mem*`, a mutex, threads, a
//!   monotonic clock, files.
//! * [`log`]: `viper.log` next to the game, plus the debugger channel.
//! * [`config`]: the `viper.toml` format (a TOML subset; plain `key = value` lines work too).
//! * [`keys`]: keys, hotkey chords, the [`keys::KeyState`] source and press detection.
//! * [`hash`]: the game's name hash (joaat), usable in `const` context.
//! * [`math`]: a small `Vec3` and heading helpers.
//! * [`engine`]: raw calls into the game at the addresses in `viper_layout::game`. The `viper`
//!   SDK wraps them in typed, checked handles; mods should not need this module.
//!
//! The crate is `no_std` + `alloc`. Parsing, hashing, hotkeys and math are plain code and are
//! unit-tested on the host; the OS and engine parts only do anything inside a patched game.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod config;
pub mod engine;
pub mod hash;
pub mod keys;
pub mod link;
pub mod log;
pub mod math;
pub mod sys;
pub mod ui;
pub mod watch;

pub use viper_layout as layout;
