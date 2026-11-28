//! Descriptor tables kept across lists and frames (`VICTORY_TABLE_CACHE=1`;
//! off by default; A/B-able with `VICTORY_AB`).
//!
//! A list makes each descriptor table it binds afresh in dynamic slots
//! (`crate::draw::State::tables`) and gives the slots back once it has run,
//! so the next frame's lists make the same tables again: at the usual spot
//! (2026-11-28, run 10:36) ~21,700 tables a frame, ~170,000 descriptors,
//! 95 ms or more of the list threads' time a frame. Here a table made by
//! one list is kept, keyed by its heap, address, slot count and the hash of
//! its records, and another list (this frame or a later one) that binds the
//! same table (the same records, wherever they lie) takes its slots as it would a table it made itself: what it
//! reads is brought up to date for that list (`readable`), the title slots'
//! bookkeeping is done again, nothing is made.
//!
//! Limits: a table is made anew after [`max_age`] frames (a view whose
//! host copy changed under the same record words is then made again);
//! one unused for [`IDLE_FRAMES`] frames gives its slots back, as does a
//! replaced one, [`IDLE_FRAMES`] frames after its last use; the slots kept
//! are capped ([`CAP`]). Tables holding a constant buffer copied for the
//! list, or a slot that could not be made, are not kept (the caller
//! decides).

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

/// (title heap, table address (0: by contents alone), slot count, records' hash).
pub(crate) type Key = (usize, u64, u32, u64);

struct Entry {
    first: u32,
    n: u32,
    built: u64,
    used: u64,
    /// Per slot of the table: whether it holds a view of a texture.
    textures: Arc<[bool]>,
}

const SHARDS: usize = 32;

/// Frames without use after which a table's slots are given back (past any
/// list still in flight).
const IDLE_FRAMES: u64 = 8;

/// Dynamic slots kept at most (of 262,144).
const CAP: u64 = 98_304;

static SHARD: [Mutex<Option<HashMap<Key, Entry>>>; SHARDS] = [const { Mutex::new(None) }; SHARDS];

/// Slots given up by replaced or idle tables: (heap, first, n, last use).
static RETIRED: Mutex<Vec<(usize, u32, u32, u64)>> = Mutex::new(Vec::new());

/// Slots held by kept tables (retired ones included until given back).
static HELD: AtomicU64 = AtomicU64::new(0);

static SWEPT: AtomicU64 = AtomicU64::new(0);

/// Hits, tables kept, tables refused (cap), tables made anew for age.
pub(crate) static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Whether tables are kept across lists now.
pub(crate) fn on() -> bool {
    #[cfg(feature = "diagnostics")]
    if let Some(on) = crate::ab::pick("VICTORY_TABLE_CACHE") {
        return on;
    }
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_TABLE_CACHE").is_some_and(|v| v == "1"))
}

/// Frames a kept table is used before it is made anew
/// (`VICTORY_TABLE_CACHE_AGE`, default 4).
fn max_age() -> u64 {
    static AGE: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *AGE.get_or_init(|| {
        std::env::var("VICTORY_TABLE_CACHE_AGE")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .filter(|&a| a >= 1)
            .unwrap_or(4)
    })
}

fn shard(key: &Key) -> usize {
    let h = (key.1 ^ key.3.rotate_left(17) ^ (key.0 as u64).rotate_left(41) ^ u64::from(key.2)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    (h >> 59) as usize % SHARDS
}

/// The kept table `key` if it is young enough: its first slot and which of
/// its slots hold texture views. Marks it used this frame.
pub(crate) fn find(key: &Key) -> Option<(u32, Arc<[bool]>)> {
    let frame = crate::frame::current();
    let mut guard = SHARD[shard(key)].lock().unwrap_or_else(|e| e.into_inner());
    let entry = guard.as_mut()?.get_mut(key)?;
    if frame >= entry.built + max_age() {
        COUNTS[3].fetch_add(1, Relaxed);
        return None;
    }
    entry.used = frame;
    COUNTS[0].fetch_add(1, Relaxed);
    Some((entry.first, entry.textures.clone()))
}

/// Offers a table a list just made (its slots `first..first + n`) to be
/// kept. True: kept, the slots are no longer the list's to give back.
pub(crate) fn offer(key: Key, first: u32, n: u32, textures: Vec<bool>) -> bool {
    if HELD.load(Relaxed) + u64::from(n) > CAP {
        COUNTS[2].fetch_add(1, Relaxed);
        return false;
    }
    let frame = crate::frame::current();
    let entry = Entry { first, n, built: frame, used: frame, textures: textures.into() };
    HELD.fetch_add(u64::from(n), Relaxed);
    let old = {
        let mut guard = SHARD[shard(&key)].lock().unwrap_or_else(|e| e.into_inner());
        guard.get_or_insert_with(HashMap::new).insert(key, entry)
    };
    if let Some(old) = old {
        RETIRED.lock().unwrap_or_else(|e| e.into_inner()).push((key.0, old.first, old.n, old.used));
    }
    COUNTS[1].fetch_add(1, Relaxed);
    true
}

/// Once a frame: tables unused for [`IDLE_FRAMES`] are retired, and retired
/// slots whose last use is that long ago are given back.
pub(crate) fn sweep() {
    let frame = crate::frame::current();
    let last = SWEPT.load(Relaxed);
    if frame == last || SWEPT.compare_exchange(last, frame, Relaxed, Relaxed).is_err() {
        return;
    }
    let mut retired = RETIRED.lock().unwrap_or_else(|e| e.into_inner());
    for shard in &SHARD {
        let mut guard = shard.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(map) = guard.as_mut() {
            map.retain(|key, e| {
                let keep = e.used + IDLE_FRAMES > frame;
                if !keep {
                    retired.push((key.0, e.first, e.n, e.used));
                }
                keep
            });
        }
    }
    retired.retain(|&(heap, first, n, used)| {
        if used + IDLE_FRAMES > frame {
            return true;
        }
        crate::descriptor::release_dynamic(heap, first, n);
        HELD.fetch_sub(u64::from(n), Relaxed);
        false
    });
}

/// Hits, kept, refused, made anew for age since the last call; slots held.
pub(crate) fn take_counts() -> ([u64; 4], u64) {
    (std::array::from_fn(|i| COUNTS[i].swap(0, Relaxed)), HELD.load(Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Kept, taken, made anew past its age, and given back when idle.
    /// (Other tests may advance the frame too: only "at least" is checked
    /// where that matters.)
    #[test]
    fn kept_taken_aged_and_given_back() {
        // A heap no one registered: giving its slots back does nothing.
        let key: Key = (0xdead_0000, 0x1000, 8, 0x1234);
        let held = HELD.load(Relaxed);
        assert!(find(&key).is_none());
        assert!(offer(key, 100, 8, vec![false, true, false, false, false, false, false, true]));
        assert_eq!(HELD.load(Relaxed), held + 8);
        let (first, textures) = find(&key).expect("kept");
        assert_eq!(first, 100);
        assert!(textures[1] && textures[7] && !textures[0]);
        // Past its age: not taken (the caller makes it anew and offers it).
        for _ in 0..max_age() {
            crate::frame::test_advance();
        }
        assert!(find(&key).is_none());
        assert!(offer(key, 200, 8, vec![false; 8]));
        assert_eq!(find(&key).map(|f| f.0), Some(200));
        // The replaced one's slots are held until it has been idle long enough.
        assert!(HELD.load(Relaxed) >= held + 16);
        for _ in 0..=IDLE_FRAMES {
            crate::frame::test_advance();
        }
        sweep();
        for _ in 0..=IDLE_FRAMES {
            crate::frame::test_advance();
        }
        sweep();
        assert!(find(&key).is_none());
        assert_eq!(HELD.load(Relaxed), held);
    }
}
