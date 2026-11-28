//! `VICTORY_MESH_PROBE=<hex>` (diagnostics, off; a translation switch, in the
//! shader cache's key when set): the mesh program whose BLAKE3 begins with
//! `<hex>` writes one record per group into a buffer of ours (root UAV
//! `SLOT_MESH_PROBE`; record layout in `victory-shader` `lower.rs`
//! `set_mesh_probe`). In a captured frame (with `VICTORY_PIXEL_PROBE`,
//! Ctrl+Alt+F8) each draw of that program gets a region of the buffer never
//! written before; other draws share region 0, a sink. At the frame's
//! present the frame's regions are read back and written to
//! `frame-<n>-meshprobe.txt` beside the probe's files; a region names its
//! draw by the stats line (`frame-<n>-stats.txt`, `cards.txt`).

use std::cell::Cell;
use std::sync::Mutex;

use victory_shader::emit::{
    MESH_PROBE_DWORDS, MESH_PROBE_GROUPS, MESH_PROBE_HEAD, MESH_PROBE_MARK, MESH_PROBE_REGION, MESH_PROBE_SITE,
    MESH_PROBE_SITES,
};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

/// Regions of the buffer, the sink (0) among them.
const REGIONS: u64 = 512;

struct State {
    buffer: ID3D12Resource,
    /// The next region never handed out.
    next: u64,
    /// Per region handed out: (frame, stats line of the draw, if the pixel
    /// probe numbered it).
    given: Vec<(u64, u64, Option<usize>)>,
    /// Draws of captured frames that found no region left.
    overflow: u64,
}

// SAFETY: a free-threaded D3D12 object, used under the mutex.
unsafe impl Send for State {}

static STATE: Mutex<Option<State>> = Mutex::new(None);

thread_local! {
    /// The region of the draw this thread is binding (byte offset).
    static CURRENT: Cell<(u64, u32)> = const { Cell::new((0, 0)) };
}

/// Whether the switch is set.
pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("VICTORY_MESH_PROBE").is_ok_and(|v| !v.trim().is_empty()))
}

fn state() -> Option<std::sync::MutexGuard<'static, Option<State>>> {
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if s.is_none() {
        let host = crate::host::host()?;
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: REGIONS * u64::from(MESH_PROBE_REGION),
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        };
        let mut buffer: Option<ID3D12Resource> = None;
        // SAFETY: plain creation. A committed buffer starts zeroed; buffers
        // are promoted from the common state to unordered access and to copy
        // source where used, and decay back after each submission.
        unsafe {
            host.device
                .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut buffer)
                .ok()?;
        }
        *s = Some(State { buffer: buffer?, next: 1, given: Vec::new(), overflow: 0 });
        tracing::info!(regions = REGIONS, bytes = REGIONS * u64::from(MESH_PROBE_REGION), "mesh probe buffer made");
    }
    Some(s)
}

/// A draw is being bound: one of the probed program (`probed`) gets a region
/// if its frame is captured (else the sink, as every other draw). Read back
/// with [`current`].
pub(crate) fn begin_draw(probed: bool) {
    let frame = crate::queue::presented() + 1;
    let region = if probed && crate::capture::listed(frame) {
        match state() {
            Some(mut guard) => match guard.as_mut() {
                Some(s) if s.next < REGIONS => {
                    let r = s.next;
                    s.next += 1;
                    s.given.push((frame, r, None));
                    r
                }
                Some(s) => {
                    s.overflow += 1;
                    0
                }
                None => 0,
            },
            None => 0,
        }
    } else {
        0
    };
    CURRENT.with(|c| c.set((region, (region * u64::from(MESH_PROBE_REGION)) as u32)));
}

/// The first byte of the region of the draw this thread binds.
pub(crate) fn current() -> u32 {
    CURRENT.with(Cell::get).1
}

/// The probe buffer's address, for the root UAV.
pub(crate) fn gpu() -> u64 {
    match state() {
        // SAFETY: a live buffer.
        Some(g) => g.as_ref().map_or(0, |s| unsafe { s.buffer.GetGPUVirtualAddress() }),
        None => 0,
    }
}

/// The pixel probe numbered the draw this thread just bound (its stats line).
pub(crate) fn label(line: usize) {
    let region = CURRENT.with(Cell::get).0;
    if region == 0 {
        return;
    }
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = g.as_mut()
        && let Some(e) = s.given.iter_mut().rev().find(|e| e.1 == region)
    {
        e.2 = Some(line);
    }
}

/// The region of the draw this thread binds, for the probe's text (0: none).
pub(crate) fn region() -> u64 {
    CURRENT.with(Cell::get).0
}

/// At the present of `frame` (every submission run): reads the frame's
/// regions back and writes `frame-<frame>-meshprobe.txt`.
pub(crate) fn report(frame: u64, folder: &std::path::Path) {
    if !on() {
        return;
    }
    let (buffer, mine, overflow) = {
        let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(s) = g.as_mut() else {
            let _ = std::fs::write(
                folder.join(format!("frame-{frame}-meshprobe.txt")),
                "mesh probe: no draw of the probed program was bound in a captured frame (is VICTORY_MESH_PROBE the program's hash?)\n",
            );
            return;
        };
        let mine: Vec<(u64, Option<usize>)> = s.given.iter().filter(|e| e.0 == frame).map(|e| (e.1, e.2)).collect();
        s.given.retain(|e| e.0 > frame);
        (s.buffer.clone(), mine, std::mem::take(&mut s.overflow))
    };
    let Some(host) = crate::host::host() else { return };
    let region = u64::from(MESH_PROBE_REGION);
    let size = (mine.len() as u64).max(1) * region;
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut back: Option<ID3D12Resource> = None;
    // SAFETY: plain creation.
    if unsafe { host.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut back) }
        .is_err()
    {
        return;
    }
    let Some(back) = back else { return };
    let Ok(list) = host.new_list() else { return };
    for (k, &(r, _)) in mine.iter().enumerate() {
        // SAFETY: an open list of ours; both ranges lie in their buffers.
        unsafe { list.list.CopyBufferRegion(&back, k as u64 * region, &buffer, r * region, region) };
    }
    list.close();
    // (Run and waited for, as the probe's statistics are.)
    host.execute(&[&list]);
    let mut data = std::ptr::null_mut();
    // SAFETY: the copy has run; the mapping spans the buffer.
    let words: Vec<u32> = unsafe {
        if back.Map(0, None, Some(&mut data)).is_err() {
            return;
        }
        let v = std::slice::from_raw_parts(data.cast::<u32>(), (size / 4) as usize).to_vec();
        back.Unmap(0, None);
        v
    };
    let _ = std::fs::write(folder.join(format!("frame-{frame}-meshprobe.txt")), text(frame, &mine, overflow, &words));
    tracing::info!(frame, draws = mine.len(), overflow, "mesh probe written");
}

/// Float bits back from the unsigned order the program kept them in.
fn unordered(key: u32) -> f32 {
    let bits = if key & 0x8000_0000 != 0 { key ^ 0x8000_0000 } else { !key };
    f32::from_bits(bits)
}

fn text(frame: u64, mine: &[(u64, Option<usize>)], overflow: u64, words: &[u32]) -> String {
    use std::fmt::Write;
    let mut out = format!(
        "mesh probe of frame {frame}: {} draws of the probed program had a region, {overflow} found none left.\n\
         Per draw (stats line = line in frame-{frame}-stats.txt / cards.txt) and group that ran (record 63 also holds every group past it):\n\
         prims = primitives exported (culled/degenerate), verts = positions exported: nonfinite, w<=0, x<-w, x>w, y<-w, y>w;\n\
         ndc = x/w and y/w ranges over positions with w>0; v0..v2 = lanes 0-2 positions (x y z w); tri0 = lane 0's indices;\n\
         loads (thread 0, program order): #site off index first last size what (2=table entry p<param>+<byte>, 1=root view, 0=heap/other; t=typed).\n",
        mine.len()
    );
    let dwords = MESH_PROBE_DWORDS as usize;
    let f = |w: u32| f32::from_bits(w);
    for (k, &(region, line)) in mine.iter().enumerate() {
        let base = k * MESH_PROBE_GROUPS as usize * dwords;
        let line = line.map_or("?".to_string(), |l| l.to_string());
        let ran = (0..MESH_PROBE_GROUPS as usize).filter(|&g| words[base + g * dwords] & 0xFFFF_0000 == MESH_PROBE_MARK).count();
        let _ = writeln!(out, "\ndraw (stats line) {line}, region {region}: {ran} records written");
        for g in 0..MESH_PROBE_GROUPS as usize {
            let r = &words[base + g * dwords..base + (g + 1) * dwords];
            if r[0] & 0xFFFF_0000 != MESH_PROBE_MARK {
                continue;
            }
            let ndc = |hi: u32, lo: u32| {
                if hi == 0 { "none".to_string() } else { format!("{:.3}..{:.3}", unordered(!lo), unordered(hi)) }
            };
            let _ = writeln!(
                out,
                "  g{} (last {}) prims {} ({}) verts {}: {} {} {} {} {} {} | ndc x {} y {} | v0 {:.3} {:.3} {:.3} {:.3} v1 {:.3} {:.3} {:.3} {:.3} v2 {:.3} {:.3} {:.3} {:.3} | tri0 {} {} {}",
                r[0] & 0xFFFF,
                r[1],
                r[2],
                r[3],
                r[4],
                r[5],
                r[6],
                r[7],
                r[8],
                r[9],
                r[10],
                ndc(r[11], r[12]),
                ndc(r[13], r[14]),
                f(r[16]),
                f(r[17]),
                f(r[18]),
                f(r[19]),
                f(r[20]),
                f(r[21]),
                f(r[22]),
                f(r[23]),
                f(r[24]),
                f(r[25]),
                f(r[26]),
                f(r[27]),
                r[15] & 0x3FF,
                (r[15] >> 10) & 0x3FF,
                (r[15] >> 20) & 0x3FF,
            );
            let mut loads = String::new();
            for s in 0..MESH_PROBE_SITES as usize {
                let at = MESH_PROBE_HEAD as usize + s * MESH_PROBE_SITE as usize;
                let x = &r[at..at + MESH_PROBE_SITE as usize];
                if x.iter().all(|&w| w == 0) {
                    continue;
                }
                let what = x[5];
                let kind = match what >> 30 {
                    2 => format!("p{}+{}", (what >> 24) & 31, what & 0xFF_FFFF),
                    1 => format!("root p{}+{}", (what >> 24) & 31, what & 0xFF_FFFF),
                    _ => "heap".to_string(),
                };
                let typed = if what & (1 << 29) != 0 { "t" } else { "" };
                let index = if x[1] == u32::MAX { "-".to_string() } else { x[1].to_string() };
                let _ = write!(loads, " #{s} {} {index} {:08x} {:08x} {} {kind}{typed};", x[0], x[2], x[3], x[4]);
            }
            let _ = writeln!(out, "     loads:{loads}");
        }
    }
    out
}
