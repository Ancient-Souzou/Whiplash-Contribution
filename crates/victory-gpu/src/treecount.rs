//! Diagnostics: how much foliage the title really draws, frame by frame
//! (`VICTORY_TREE_COUNT=1`; off by default).
//!
//! Trees blink out for single frames (whole trees, trunks too, also with the
//! camera still: capture "keep\capture-2 vanishing tree (scope)"). The tree
//! culling (`CS_Tree_BatchCull`) gets the same batches in good and bad
//! frames, so the question is whether its decision changes (fewer foliage
//! meshlet groups launched in a bad frame) or the draws that use it lose
//! trees afterwards. Each foliage mesh execution (a pipeline whose shaders
//! are named `...PropFoliage...` or `...Imposter...`) has its clamped
//! record (the group counts the card really launches, in the scratch buffer
//! of `crate::indirect`) copied right after it into a CPU-readable ring; a
//! frame's records are summed once the frame has surely run, and one line a
//! frame is logged (`victory_gpu::treecount=info`): executions, groups
//! launched, empty records. A dip in the groups of a frame with a vanished
//! tree says the decision changed.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;

/// Bytes of the ring (records of 12 bytes; a frame has a few thousand).
const RING: u64 = 16 << 20;

/// Frames after which a frame's records are read (its lists have run).
const SETTLED_FRAMES: u64 = 12;

/// Whether foliage executions are counted.
pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_TREE_COUNT").is_some_and(|v| v == "1"))
}

struct Ring {
    buffer: ID3D12Resource,
    data: usize,
}

// SAFETY: a D3D12 resource (free-threaded) and its persistent mapping, read
// only for ranges whose copies have run.
unsafe impl Send for Ring {}
unsafe impl Sync for Ring {}

fn ring() -> Option<&'static Ring> {
    static RING_BUF: OnceLock<Option<Ring>> = OnceLock::new();
    RING_BUF
        .get_or_init(|| {
            let host = crate::host::host()?;
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: plain creation and mapping of a buffer of ours.
            unsafe {
                host.device
                    .CreateCommittedResource(
                        &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
                        D3D12_HEAP_FLAG_NONE,
                        &D3D12_RESOURCE_DESC {
                            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                            Width: RING,
                            Height: 1,
                            DepthOrArraySize: 1,
                            MipLevels: 1,
                            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                            ..Default::default()
                        },
                        D3D12_RESOURCE_STATE_COPY_DEST,
                        None,
                        &mut made,
                    )
                    .ok()?;
                let buffer = made?;
                let mut data = std::ptr::null_mut();
                buffer.Map(0, None, Some(&mut data)).ok()?;
                tracing::info!("tree count (VICTORY_TREE_COUNT): foliage executions' records copied back each frame");
                Some(Ring { buffer, data: data as usize })
            }
        })
        .as_ref()
}

/// The next free bytes of the ring.
static NEXT: AtomicU64 = AtomicU64::new(0);

/// Records copied and not read yet: (frame, ring offset, the record's title
/// address, its pipeline's number in [`NAMES`]), and executions of more than
/// one record (not copied) by frame.
static PENDING: Mutex<Vec<(u64, u64, u64, u32, u8)>> = Mutex::new(Vec::new());
static MULTI: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// The foliage pipelines seen: (name, impostor).
static NAMES: Mutex<Vec<(String, bool)>> = Mutex::new(Vec::new());

/// A settled frame: its records by title address -> (groups, pipeline).
type Frame = std::collections::HashMap<u64, (u32, u32)>;

/// The last settled frames (number, records), newest last, and how many bad
/// frames were told about in detail.
static HISTORY: Mutex<(std::collections::VecDeque<(u64, Frame)>, u32)> = Mutex::new((std::collections::VecDeque::new(), 0));

/// Bad frames told about in detail, at most.
const TOLD_MOST: u32 = 60;

/// Right after a counted mesh execution (`class` 1 foliage, 2 the world's plain objects) of `max` records from `args` at
/// `at` (the clamped scratch, in the indirect-argument state): its record
/// copied into the ring (one record executions only; others are counted).
pub(crate) fn note(list: &crate::host::HostList, args: &ID3D12Resource, at: u64, max: u32, arguments: u64, name: &str, imposter: bool, class: u8) {
    let frame = crate::frame::current();
    if max != 1 && class == 1 {
        MULTI.lock().unwrap_or_else(|e| e.into_inner()).push(frame);
        return;
    }
    if max != 1 {
        return;
    }
    let Some(ring) = ring() else { return };
    let mut off = NEXT.fetch_add(16, Ordering::Relaxed) % RING;
    if off + 16 > RING {
        off = 0;
    }
    use crate::host::transition;
    // SAFETY: an open list; the scratch is kept alive by the list, the ring is ours.
    unsafe {
        list.list.ResourceBarrier(&[transition(args, D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        list.list.CopyBufferRegion(&ring.buffer, off, args, at, 12);
        list.list.ResourceBarrier(&[transition(args, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_INDIRECT_ARGUMENT)]);
    }
    let pipeline = {
        let mut names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
        match names.iter().position(|(n, _)| n == name) {
            Some(i) => i as u32,
            None => {
                names.push((name.to_string(), imposter));
                (names.len() - 1) as u32
            }
        }
    };
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).push((frame, off, arguments, pipeline, class));
    settle(frame);
}

/// Frames whose lists have surely run: summed and logged, one line each.
fn settle(now: u64) {
    let Some(ring) = ring() else { return };
    let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    if pending.first().is_none_or(|&(f, ..)| f + SETTLED_FRAMES > now) {
        return;
    }
    let mut multi = MULTI.lock().unwrap_or_else(|e| e.into_inner());
    // (frame -> executions, groups, empty records)
    let mut frames: std::collections::BTreeMap<u64, (u64, u64, u64, Frame)> = std::collections::BTreeMap::new();
    // (frame -> the world's plain objects: executions, groups, empty records)
    let mut world: std::collections::BTreeMap<u64, (u64, u64, u64)> = std::collections::BTreeMap::new();
    pending.retain(|&(f, off, address, pipeline, class)| {
        if f + SETTLED_FRAMES > now {
            return true;
        }
        // SAFETY: inside the mapping; the copy into it has run (frames ago).
        let x = unsafe { ((ring.data + off as usize) as *const u32).read_volatile() };
        if class == 2 {
            let w = world.entry(f).or_default();
            w.0 += 1;
            w.1 += u64::from(x);
            w.2 += u64::from(x == 0);
            frames.entry(f).or_default();
            return false;
        }
        let e = frames.entry(f).or_default();
        e.0 += 1;
        e.1 += u64::from(x);
        e.2 += u64::from(x == 0);
        e.3.insert(address, (x, pipeline));
        false
    });
    let mut history = HISTORY.lock().unwrap_or_else(|e| e.into_inner());
    for (f, (executions, groups, empty, records)) in frames {
        let many = multi.iter().filter(|&&m| m == f).count();
        let (world_executions, world_groups, world_empty) = world.remove(&f).unwrap_or_default();
        tracing::info!(
            frame = f,
            executions,
            groups,
            empty,
            many,
            world_executions,
            world_groups,
            world_empty,
            "tree count: foliage mesh executions of one record this frame, meshlet groups launched, records that ran empty; executions of several records (not counted); the same for the world's plain objects (MS_VS_Transform: poles, props, buildings)"
        );
        detail(&mut history, f, groups, records);
    }
    multi.retain(|&m| m + SETTLED_FRAMES > now);
}

/// A frame with far fewer groups than both frames before it, at much the same
/// executions (a still camera): told per pipeline against the frame two
/// before (the title's records alternate between two buffers frame by frame,
/// so that one has the same addresses), with the records that had groups
/// there and none now, and where they lie.
fn detail(history: &mut (std::collections::VecDeque<(u64, Frame)>, u32), f: u64, groups: u64, records: Frame) {
    let sum = |r: &Frame| r.values().map(|&(g, _)| u64::from(g)).sum::<u64>();
    let len = history.0.len();
    let bad = len >= 2
        && history.1 < TOLD_MOST
        && history.0[len - 1].0 + 1 == f
        && history.0[len - 2].0 + 2 == f
        && {
            let (a, b) = (sum(&history.0[len - 1].1), sum(&history.0[len - 2].1));
            let n = records.len() as f64;
            let near = |r: &Frame| (r.len() as f64 - n).abs() <= n * 0.03 + 2.0;
            groups * 10 < a.min(b) * 7 && near(&history.0[len - 1].1) && near(&history.0[len - 2].1)
        };
    if bad {
        history.1 += 1;
        let before = &history.0[len - 2].1;
        let names = NAMES.lock().unwrap_or_else(|e| e.into_inner());
        // pipeline -> (records now, groups now, groups two before at the same addresses, lost, lost addresses)
        let mut by: std::collections::BTreeMap<u32, (u32, u64, u64, u32, Vec<u64>)> = std::collections::BTreeMap::new();
        let mut unmatched = 0u32;
        for (&address, &(g, p)) in &records {
            let e = by.entry(p).or_default();
            e.0 += 1;
            e.1 += u64::from(g);
            match before.get(&address) {
                Some(&(was, _)) => {
                    e.2 += u64::from(was);
                    if g == 0 && was > 0 {
                        e.3 += 1;
                        e.4.push(address);
                    }
                }
                None => unmatched += 1,
            }
        }
        let mut text = String::new();
        for (p, (n, now, was, lost, mut at)) in by {
            let (name, imposter) = names.get(p as usize).map_or(("?", false), |(n, i)| (n.as_str(), *i));
            at.sort_unstable();
            let span = match (at.first(), at.last()) {
                (Some(a), Some(b)) => format!(" lost at {a:#x}..{b:#x}"),
                _ => String::new(),
            };
            text += &format!(
                "\n    {} {name}: {n} records, groups {now} (two frames before, same records: {was}), {lost} gone empty{span}",
                if imposter { "impostor" } else { "foliage " },
            );
        }
        tracing::info!(
            frame = f,
            groups,
            before = sum(before),
            unmatched,
            "tree count: a frame with far fewer groups, per pipeline:{text}"
        );
    }
    history.0.push_back((f, records));
    while history.0.len() > 3 {
        history.0.pop_front();
    }
}
