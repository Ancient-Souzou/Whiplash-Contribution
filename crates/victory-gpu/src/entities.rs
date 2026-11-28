//! Diagnostics (with the pixel probe, in a captured frame): the title's
//! per-view visible lists and its entity -> instance-slot map, read from
//! title memory at the frame's present, written to `frame-<n>-entities.txt`.
//!
//! What the title does (game_scarlett_master.exe, read 2026-11-27):
//! visibility jobs push 0x18-byte entries (+0 entity, +8 model, +0x10 LOD
//! word, +0x12 crossfade word, +0x14 list mask) into a vector per view at
//! 0x148563F08 + view * 16 (+4 count, +8 data); the fill (0x1450EB750)
//! turns each entry into an instance word whose number is the entity's slot
//! from a hash map (groups of 0x90 bytes at [0x14876FC50], [0x14876FC48]
//! groups: 16 control bytes, then 16 entries of a key dword and a slot
//! word). The key: pool = [0x14ABBE7C0 + byte [entity+0x30] * 8]; index =
//! (entity - [pool]) / [pool+8]; key = (type & 0x1f) << 17 | index & 0x1ffff
//! | ([[pool+0x28] + index * 4] << 5) & 0xffc00000.
//!
//! The fence's lists held duplicate instance numbers in frames where some
//! of its sections were missing: either an entity listed twice, or two
//! entities of one model given the same slot. This says which.

use std::collections::HashMap;
use std::fmt::Write;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Where the title's main image is mapped (0: not known).
static TITLE_BASE: AtomicUsize = AtomicUsize::new(0);

/// Where the title's main image is mapped (0: not known).
pub(crate) fn title_base() -> usize {
    TITLE_BASE.load(Ordering::Acquire)
}

/// Records where the title's main image is mapped.
pub fn set_title_base(base: usize) {
    TITLE_BASE.store(base, Ordering::Release);
}

const PREFERRED: u64 = 0x1_4000_0000;
const VIEWS: u64 = 0x1_4856_3F08;
const MAP_GROUPS: u64 = 0x1_4876_FC48;
const MAP_CONTROL: u64 = 0x1_4876_FC50;
const POOLS: u64 = 0x1_4ABB_E7C0;

fn read(address: u64, n: usize) -> Option<Vec<u8>> {
    let mut v = vec![0u8; n];
    crate::probe::read_title(address, &mut v).then_some(v)
}

fn u32_at(address: u64) -> Option<u32> {
    read(address, 4).map(|b| u32::from_le_bytes(b.try_into().unwrap_or_default()))
}

fn u64_at(address: u64) -> Option<u64> {
    read(address, 8).map(|b| u64::from_le_bytes(b.try_into().unwrap_or_default()))
}

/// The map key of `entity`, as 0x1450EB771..0x1450EB7AD makes it.
fn key_of(rebase: impl Fn(u64) -> u64, entity: u64) -> Option<u32> {
    let kind = read(entity + 0x30, 1)?[0];
    let pool = u64_at(rebase(POOLS) + u64::from(kind) * 8)?;
    let base = u64_at(pool)?;
    let size = u64::from(u32_at(pool + 8)?);
    if size == 0 || entity < base {
        return None;
    }
    let index = ((entity - base) / size) as u32 & 0x1ffff;
    let generations = u64_at(pool + 0x28)?;
    let generation = u32_at(generations + u64::from(index) * 4)?;
    Some((u32::from(kind) & 0x1f) << 17 | index | (generation << 5) & 0xffc0_0000)
}

/// Writes `frame-<frame>-entities.txt` into `folder`.
pub(crate) fn dump(frame: u64, folder: &std::path::Path) {
    let base = TITLE_BASE.load(Ordering::Acquire) as u64;
    if base == 0 || std::env::var_os("VICTORY_ENTITY_DUMP").is_some_and(|v| v == "0") {
        return;
    }
    let rebase = |a: u64| a - PREFERRED + base;
    let mut out = format!("entities of frame {frame} (title at {base:#x})\n");
    // The whole map: key -> slot.
    let mut slots: HashMap<u32, u16> = HashMap::new();
    let groups = u32_at(rebase(MAP_GROUPS)).unwrap_or(0) as u64;
    let control = u64_at(rebase(MAP_CONTROL)).unwrap_or(0);
    let mut unreadable = 0;
    if groups > 0 && groups <= 1 << 20 && control != 0 {
        for g in 0..groups {
            let Some(group) = read(control + g * 0x90, 0x90) else {
                unreadable += 1;
                continue;
            };
            for i in 0..16 {
                if group[i] & 0x80 != 0 {
                    continue;
                }
                let e = 0x10 + i * 8;
                let key = u32::from_le_bytes(group[e..e + 4].try_into().unwrap_or_default());
                let slot = u16::from_le_bytes([group[e + 4], group[e + 5]]);
                slots.insert(key, slot);
            }
        }
    }
    let _ = writeln!(out, "map: {groups} groups, {} entries, {unreadable} groups unreadable", slots.len());
    // Every view's visible list.
    let mut totals = (0usize, 0usize, 0usize, 0usize);
    // Every entry of the real views (0..31), to compare two frames.
    let mut listing = format!("visible lists of frame {frame}: view entity model lod-word crossfade-word list-mask x y z\n");
    // Entries per (view, model), to set beside the model's list stride ([model+0x228]).
    let mut per_model: HashMap<(u64, u64), usize> = HashMap::new();
    for view in 0..256u64 {
        let header = rebase(VIEWS) + view * 16;
        let (Some(count), Some(data)) = (u32_at(header + 4), u64_at(header + 8)) else { break };
        if count == 0 || data == 0 || count > 1 << 20 {
            continue;
        }
        let Some(raw) = read(data, count as usize * 0x18) else {
            let _ = writeln!(out, "view {view}: {count} entries at {data:#x}, unreadable");
            continue;
        };
        let mut seen: HashMap<u64, usize> = HashMap::new();
        let mut by_slot: HashMap<(u64, u16), Vec<u64>> = HashMap::new();
        let (mut twice, mut no_key, mut no_slot) = (0, 0, 0);
        for e in raw.chunks_exact(0x18) {
            let entity = u64::from_le_bytes(e[0..8].try_into().unwrap_or_default());
            let model = u64::from_le_bytes(e[8..16].try_into().unwrap_or_default());
            if view < 32 {
                *per_model.entry((view, model)).or_insert(0) += 1;
                let lod = u16::from_le_bytes([e[0x10], e[0x11]]);
                let fade = u16::from_le_bytes([e[0x12], e[0x13]]);
                let mut m = [0u8; 48];
                let place = if crate::probe::read_title(entity + 0x40, &mut m) {
                    let f = |i: usize| f32::from_le_bytes(m[i * 4..i * 4 + 4].try_into().unwrap_or_default());
                    format!("{:.2} {:.2} {:.2}", f(3), f(7), f(11))
                } else {
                    String::new()
                };
                let _ = writeln!(listing, "{view} {entity:#x} {model:#x} {lod:#06x} {fade:#06x} {:#04x} {place}", e[0x14]);
            }
            let n = seen.entry(entity).or_insert(0);
            *n += 1;
            if *n > 1 {
                twice += 1;
                continue;
            }
            let Some(key) = key_of(rebase, entity) else {
                no_key += 1;
                continue;
            };
            let Some(&slot) = slots.get(&key) else {
                no_slot += 1;
                continue;
            };
            by_slot.entry((model, slot)).or_default().push(entity);
        }
        let shared: Vec<_> = by_slot.iter().filter(|(_, v)| v.len() > 1).collect();
        let shared_entities: usize = shared.iter().map(|(_, v)| v.len()).sum();
        totals.0 += count as usize;
        totals.1 += twice;
        totals.2 += shared_entities;
        totals.3 += no_slot + no_key;
        let _ = writeln!(
            out,
            "view {view}: {count} entries, {} entities, {twice} entries of an entity listed before, {} slots shared by {shared_entities} entities of one model, {no_key} without a key, {no_slot} not in the map",
            seen.len(),
            shared.len()
        );
        for ((model, slot), entities) in shared.iter().take(40) {
            let mut line = format!("   model {model:#x} slot {slot}:");
            for &entity in entities.iter() {
                // The entity's place (its matrix's last column, +0x40..0x70).
                let at = read(entity + 0x40, 48).map(|m| {
                    let f = |i: usize| f32::from_le_bytes(m[i * 4..i * 4 + 4].try_into().unwrap_or_default());
                    format!("({:.1}, {:.1}, {:.1})", f(3), f(7), f(11))
                });
                let gen_key = key_of(rebase, entity).map(|k| format!("{k:#x}")).unwrap_or_default();
                let _ = write!(line, " {entity:#x} key {gen_key} at {}", at.unwrap_or_default());
            }
            let _ = writeln!(out, "{line}");
        }
        for (&entity, &n) in seen.iter().filter(|(_, n)| **n > 1).take(20) {
            let _ = writeln!(out, "   entity {entity:#x} listed {n} times");
        }
    }
    let _ = writeln!(
        out,
        "all views: {} entries, {} repeated, {} entities sharing a slot within a model, {} without a slot",
        totals.0, totals.1, totals.2, totals.3
    );
    let _ = std::fs::write(folder.join(format!("frame-{frame}-entities.txt")), out);
    // Models with many entries in one view: entries against the model's list stride.
    let mut crowded: Vec<_> = per_model.iter().filter(|(_, n)| **n >= 8).collect();
    crowded.sort_by(|a, b| b.1.cmp(a.1));
    let _ = writeln!(listing, "models with 8+ entries in a view: view model entries stride[+0x228] words[+0x220..+0x230]");
    for &(&(view, model), &n) in crowded.iter().take(60) {
        let words = read(model + 0x220, 16)
            .map(|b| b.chunks_exact(4).map(|w| format!("{:08x}", u32::from_le_bytes(w.try_into().unwrap_or_default()))).collect::<Vec<_>>().join(" "))
            .unwrap_or_default();
        let stride = u32_at(model + 0x228).unwrap_or(0);
        let mark = if n as u64 > u64::from(stride) { "  OVER" } else { "" };
        let _ = writeln!(listing, "{view} {model:#x} {n} {stride} [{words}]{mark}");
    }
    // The CPU occlusion system the scan's hand-off test reads: the per-frame block
    // at 0x147528E90 (two matrices, camera vectors, scalars), the occlusion camera
    // records at 0x1483BB610 (2 x 0x90), and the two occlusion objects
    // [0x14928E5E0 + i*8] (+0x1D20 position, +0x1D30 scalar, +0x1D50 depth grid):
    // the grids (128 x 72 floats assumed) go to frame-<n>-grid<i>.bin.
    let mut occ = format!("cpu occlusion of frame {frame}\n");
    let floats = |out: &mut String, name: &str, at: u64, n: usize| {
        let _ = writeln!(out, "{name} ({at:#x}):");
        if let Some(b) = read(at, n) {
            for (i, w) in b.chunks_exact(4).enumerate() {
                let v = u32::from_le_bytes(w.try_into().unwrap_or_default());
                let _ = write!(out, " +{:#05x}={:.4}/{v:08x}", i * 4, f32::from_bits(v));
                if i % 8 == 7 {
                    out.push('\n');
                }
            }
            out.push('\n');
        } else {
            let _ = writeln!(out, " (not readable)");
        }
    };
    floats(&mut occ, "block 0x147528E90", rebase(0x1_4752_8E90), 0xE0);
    floats(&mut occ, "camera records 0x1483BB610", rebase(0x1_483B_B610), 0x120);
    for i in 0..2u64 {
        let Some(object) = u64_at(rebase(0x1_4928_E5E0) + i * 8) else { continue };
        floats(&mut occ, &format!("occlusion object {i} +0x1D00"), object + 0x1D00, 0x80);
        if let Some(grid) = u64_at(object + 0x1D50)
            && grid != 0
            && let Some(b) = read(grid, 128 * 72 * 4)
        {
            let v: Vec<f32> = b.chunks_exact(4).map(|w| f32::from_le_bytes(w.try_into().unwrap_or_default())).collect();
            let finite: Vec<f32> = v.iter().copied().filter(|x| x.is_finite()).collect();
            let (lo, hi) = finite.iter().fold((f32::MAX, f32::MIN), |(a, b), &x| (a.min(x), b.max(x)));
            let zeros = v.iter().filter(|x| **x == 0.0).count();
            let _ = writeln!(occ, "grid {i} at {grid:#x}: {} floats, {} not finite, {zeros} zero, min {lo} max {hi}", v.len(), v.len() - finite.len());
            let _ = std::fs::write(folder.join(format!("frame-{frame}-grid{i}.bin")), &b);
        }
    }
    let _ = std::fs::write(folder.join(format!("frame-{frame}-occlusion.txt")), occ);
    // The scan's copy of the view parameters and the scan context's camera,
    // as floats (and hex), to compare two frames.
    for (name, at, n) in [("view parameters (0x14854FE90)", 0x1_4854_FE90u64, 0x370usize), ("scan context +0x200 (0x148528700)", 0x1_4852_8700, 0x100)] {
        let _ = writeln!(listing, "{name}:");
        if let Some(b) = read(rebase(at), n) {
            for (i, w) in b.chunks_exact(4).enumerate() {
                let v = u32::from_le_bytes(w.try_into().unwrap_or_default());
                let _ = write!(listing, " +{:#05x}={:.3}/{v:08x}", i * 4, f32::from_bits(v));
                if i % 8 == 7 {
                    listing.push('\n');
                }
            }
            listing.push('\n');
        }
    }
    let _ = std::fs::write(folder.join(format!("frame-{frame}-visible.txt")), listing);
    // The scan's array the visible lists are filtered from (0x20-byte entries
    // from 0x14940BFF0 to the end pointer at 0x14957F170: +0 entity, +8 distance,
    // +0xC valid bits, +0x10 view mask << 8 | fade, +0x18 flags).
    let mut scan = format!("scan array of frame {frame}: entity distance valid mask-and-fade flags\n");
    let start = rebase(0x1_4940_BFF0);
    if let Some(end) = u64_at(rebase(0x1_4957_F170))
        && end > start
        && end - start <= 0x20 * 200_000
        && let Some(raw) = read(start, (end - start) as usize)
    {
        for e in raw.chunks_exact(0x20) {
            let q = |i: usize| u64::from_le_bytes(e[i..i + 8].try_into().unwrap_or_default());
            let d = f32::from_le_bytes(e[8..12].try_into().unwrap_or_default());
            let valid = u32::from_le_bytes(e[12..16].try_into().unwrap_or_default());
            let _ = writeln!(scan, "{:#x} {d:.2} {valid:#x} {:#x} {:#x}", q(0), q(0x10), q(0x18));
        }
    } else {
        let _ = writeln!(scan, "(not readable)");
    }
    let _ = std::fs::write(folder.join(format!("frame-{frame}-scan.txt")), scan);
    tracing::info!(frame, entries = totals.0, repeated = totals.1, shared = totals.2, missing = totals.3, "title entities written");
}
