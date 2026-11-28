//! `VICTORY_PIXEL_PROBE` (diagnostics; with `VICTORY_CAPTURE`): in a
//! captured frame (listed in `VICTORY_CAPTURE_FRAMES`, or asked for with the
//! bench's Ctrl+Alt+F8), texels of each draw's first render target are
//! copied just before and just after the draw; at the frame's present the
//! draws that changed one are written to `frame-<n>-probe.txt` in the
//! capture folder, in recorded order, each with the point, the bytes before
//! and after and the listing's text of the draw (kind, pipeline, targets,
//! arguments). Names the draws that paint a given spot of the screen.
//!
//! The value is `1` (the centre) or points `<x>,<y>` as shares of the
//! target's width and height, separated by `;` (`0.5,0.2;0.5,0.3`). Targets
//! of every size are probed at those shares. Both copies sit right around
//! the draw call in `draw.rs` (the target is in the render-target state
//! there), so a change is that draw's alone. Costs two copies and four
//! barriers a point and draw, in captured frames only.

use std::sync::Mutex;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

/// Copies a frame may take; a slot is 512 bytes (the placement alignment).
const SLOTS: u64 = 1 << 17;
const SLOT: u64 = 512;

struct Probe {
    frame: u64,
    buffer: ID3D12Resource,
    next: u64,
    /// Pipeline statistics per draw: the heap, its query type, the next query.
    stats: Option<(ID3D12QueryHeap, D3D12_QUERY_TYPE)>,
    query: u32,
    /// The frame's first query (queries go on from the last frame's, so a
    /// query a list still holds open is never begun again).
    start: u32,
    /// By query from `start`: the draw's text and the object records its tables name.
    asked: Vec<(std::sync::Arc<String>, String)>,
    done: Vec<Done>,
    /// By list: a draw waiting for its "after" copies.
    pending: std::collections::HashMap<usize, Pending>,
    /// The probed draws' records as the card holds them right before the
    /// draw (in place: the title's own pages), copied into cards.
    cards: Option<ID3D12Resource>,
    card_next: u64,
    /// Per copy: the draw (its index in `asked`), the slot, the title address,
    /// the offset in `cards`, the bytes; and the placed buffers kept until it runs.
    card_copies: Vec<(usize, String, u64, u64, usize)>,
    /// Per copy: the title's bytes at record time (empty: not readable).
    card_record: Vec<Vec<u8>>,
    card_keep: Vec<ID3D12Resource>,
}

/// Bytes of the buffer the records are copied into on the card.
const CARD_BYTES: u64 = 4 << 20;

struct Pending {
    texture: ID3D12Resource,
    target: usize,
    size: (u64, u32),
    format: i32,
    /// Per point: its index, the texel, the "before" slot.
    points: Vec<(usize, (u32, u32), u64)>,
    text: String,
}

struct Done {
    list: usize,
    target: usize,
    point: usize,
    at: (u32, u32),
    size: (u64, u32),
    format: i32,
    before: u64,
    after: Option<u64>,
    text: std::sync::Arc<String>,
}

// SAFETY: free-threaded D3D12 objects, used under the mutex.
unsafe impl Send for Probe {}

static PROBE: Mutex<Option<Probe>> = Mutex::new(None);

/// Where to probe, as shares of a target's size (empty: off).
fn points() -> &'static [(f32, f32)] {
    static AT: std::sync::OnceLock<Vec<(f32, f32)>> = std::sync::OnceLock::new();
    AT.get_or_init(|| {
        let Ok(v) = std::env::var("VICTORY_PIXEL_PROBE") else { return Vec::new() };
        let v = v.trim();
        if v.is_empty() || v == "0" {
            return Vec::new();
        }
        if v == "1" {
            return vec![(0.5, 0.5)];
        }
        v.split(';')
            .filter_map(|p| {
                let (x, y) = p.split_once(',')?;
                Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
            })
            .collect()
    })
}

fn readback(device: &ID3D12Device) -> Option<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_READBACK,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: SLOTS * SLOT,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: plain creation.
    unsafe {
        device
            .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut buffer)
            .ok()?;
    }
    buffer
}

/// Copies the texels `at` of `texture` (in the render-target state) into
/// slots of `buffer` (`(texel, slot)`), the texture moved to copy-source
/// and back once.
fn copy_texels(list: &crate::host::HostList, texture: &ID3D12Resource, buffer: &ID3D12Resource, at: &[((u32, u32), u64)]) {
    let Some(host) = crate::host::host() else { return };
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    // SAFETY: a live texture; outputs for one subresource.
    unsafe {
        let desc = texture.GetDesc();
        host.device.GetCopyableFootprints(&desc, 0, 1, 0, Some(&mut footprint), None, None, None);
    }
    footprint.Footprint.Width = 1;
    footprint.Footprint.Height = 1;
    footprint.Footprint.Depth = 1;
    footprint.Footprint.RowPitch = 256;
    let rt = D3D12_RESOURCE_STATE_RENDER_TARGET;
    let copy = D3D12_RESOURCE_STATE_COPY_SOURCE;
    // SAFETY: an open list of ours; live resources; the boxes lie in the
    // texture (the caller clamps them).
    unsafe {
        let l = &*list.list;
        l.ResourceBarrier(&[crate::host::transition(texture, rt, copy)]);
        for &(texel, slot) in at {
            let mut f = footprint;
            f.Offset = slot * SLOT;
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(buffer),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: f },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(texture),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let b = D3D12_BOX { left: texel.0, top: texel.1, front: 0, right: texel.0 + 1, bottom: texel.1 + 1, back: 1 };
            l.CopyTextureRegion(&to, 0, 0, 0, &from, Some(&b));
        }
        l.ResourceBarrier(&[crate::host::transition(texture, copy, rt)]);
    }
}

/// Right before a draw of `list` into `targets` (title resources; the first
/// is probed): the "before" copies. `text` names the draw.
pub(crate) fn before(
    list: &crate::host::HostList,
    targets: &[usize],
    text: impl FnOnce() -> String,
    ranges: impl FnOnce() -> Vec<(String, u64, u64)>,
) {
    let shares = points();
    if shares.is_empty() {
        return;
    }
    let frame = crate::queue::presented() + 1;
    if !crate::capture::listed(frame) {
        return;
    }
    let key = std::ptr::from_ref(list) as usize;
    let Some(&target) = targets.first() else { return };
    let Some(texture) = crate::resource::host_made(target as crate::object::This) else { return };
    // SAFETY: a live resource.
    let d = unsafe { texture.GetDesc() };
    if d.SampleDesc.Count > 1 || d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || d.Width == 0 || d.Height == 0 {
        return;
    }
    let mut probe = PROBE.lock().unwrap_or_else(|e| e.into_inner());
    if probe.as_ref().is_none_or(|p| p.frame != frame) {
        let (buffer, stats, last) = match probe.take() {
            Some(p) => (p.buffer, p.stats, p.query),
            None => {
                let Some(host) = crate::host::host() else { return };
                let Some(b) = readback(&host.device) else { return };
                (b, stats_heap(&host.device), 0)
            }
        };
        let start = if last + QUERIES / 2 > QUERIES { 0 } else { last };
        *probe = Some(Probe {
            frame,
            buffer,
            next: 0,
            stats,
            query: start,
            start,
            asked: Vec::new(),
            done: Vec::new(),
            pending: Default::default(),
            cards: None,
            card_next: 0,
            card_copies: Vec::new(),
            card_record: Vec::new(),
            card_keep: Vec::new(),
        });
    }
    let Some(p) = probe.as_mut() else { return };
    p.pending.remove(&key);
    end_open(list, p.stats.as_ref());
    if p.next + 2 * shares.len() as u64 > SLOTS {
        return;
    }
    let mut points = Vec::with_capacity(shares.len());
    let mut copies = Vec::with_capacity(shares.len());
    for (i, share) in shares.iter().enumerate() {
        let texel = (
            ((d.Width as f32 * share.0) as u32).min(d.Width as u32 - 1),
            ((d.Height as f32 * share.1) as u32).min(d.Height - 1),
        );
        let slot = p.next;
        p.next += 1;
        points.push((i, texel, slot));
        copies.push((texel, slot));
    }
    copy_texels(list, texture, &p.buffer, &copies);
    let full = text();
    let text = match full.find(" | ") {
        Some(i) => full[..i].to_string(),
        None => full.clone(),
    };
    // The per-object records the draw's tables name (`Srv s1+..`: material,
    // object, ...), to tell one object's draw from another across frames.
    let mut records = String::new();
    let mut seen = Vec::new();
    let fence = full.contains(crate::trap::program());
    // The traced material's draws: every range their stages read, typed
    // (exact view ranges and the constant buffers), at most 1 KiB each.
    let on_card: Vec<(String, u64, usize)> = if fence {
        ranges().into_iter().map(|(label, address, len)| (label, address, len.min(1024) as usize)).collect()
    } else {
        Vec::new()
    };
    let mut rest = full.as_str();
    while let Some(i) = rest.find("Srv s1+") {
        rest = &rest[i..];
        let end = rest.find('"').unwrap_or(rest.len());
        let item = &rest[..end];
        let slot = item.split(':').next().unwrap_or("");
        let at = item.rsplit(" at ").next().unwrap_or("");
        records.push_str(&format!("{} {at}; ", slot.trim_start_matches("Srv ")));
        // A buffer record (`dim 1 <bytes>x1 ... at <address>`): its bytes as
        // the title holds them now (once per address).
        if let Some(address) = at.strip_prefix("0x").and_then(|a| u64::from_str_radix(a, 16).ok())
            && let Some(bytes) = item
                .split("dim 1 ")
                .nth(1)
                .and_then(|w| w.split('x').next())
                .and_then(|w| w.parse::<usize>().ok())
            && !seen.contains(&address)
        {
            seen.push(address);
            // The instance words (`s1+48`): for the writer trap.
            if slot.trim_start_matches("Srv ") == "s1+48" && full.contains(crate::trap::program()) {
                crate::trap::note(address);
            }
            let n = bytes.min(256);
            let mut data = vec![0u8; n];
            if read_title(address, &mut data) {
                records.push_str(&format!("bytes {address:#x}:"));
                for word in data.chunks(4) {
                    let mut w = [0u8; 4];
                    w[..word.len()].copy_from_slice(word);
                    records.push_str(&format!(" {:08x}", u32::from_le_bytes(w)));
                }
                records.push_str("; ");
            }
        }
        rest = &rest[end..];
    }
    if !on_card.is_empty() && p.stats.is_some() && p.query < QUERIES {
        copy_records(list, p, &on_card);
    }
    if let Some((heap, kind)) = p.stats.as_ref()
        && p.query < QUERIES
    {
        let q = p.query;
        p.query += 1;
        // `VICTORY_MESH_PROBE`: the draw's region of the mesh probe, by stats line.
        #[cfg(feature = "diagnostics")]
        let records = if crate::meshprobe::on() && crate::meshprobe::region() != 0 {
            crate::meshprobe::label(p.asked.len());
            format!("meshprobe region {}; {records}", crate::meshprobe::region())
        } else {
            records
        };
        p.asked.push((std::sync::Arc::new(text.clone()), records));
        // SAFETY: an open list of ours; a query of our heap.
        unsafe { (*list.list).BeginQuery(heap, *kind, q) };
        OPEN.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(key, q);
    }
    p.pending.insert(
        key,
        Pending { texture: texture.clone(), target, size: (d.Width, d.Height), format: d.Format.0, points, text },
    );
}

/// The list is closed: a draw still waiting for its "after" copies (its
/// call never came: the draw was dropped after `before`) has its statistics
/// query ended, as a query left open makes the list invalid.
pub(crate) fn closing(list: &crate::host::HostList) {
    if points().is_empty() {
        return;
    }
    let key = std::ptr::from_ref(list) as usize;
    let mut probe = PROBE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(p) = probe.as_mut() else { return };
    p.pending.remove(&key);
    end_open(list, p.stats.as_ref());
}

/// Statistics queries begun and not yet ended, by list (whatever frame).
static OPEN: Mutex<Option<std::collections::HashMap<usize, u32>>> = Mutex::new(None);

/// Ends the statistics query `list` holds open, if one.
fn end_open(list: &crate::host::HostList, stats: Option<&(ID3D12QueryHeap, D3D12_QUERY_TYPE)>) {
    let key = std::ptr::from_ref(list) as usize;
    let open = OPEN.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|o| o.remove(&key));
    if let (Some(q), Some((heap, kind))) = (open, stats) {
        // SAFETY: an open list of ours; the query was begun on it.
        unsafe { (*list.list).EndQuery(heap, *kind, q) };
    }
}

/// Reads title memory at `address` into `data`; false if a page is not
/// readable (the kernel checks it, so nothing faults).
pub(crate) fn read_title(address: u64, data: &mut [u8]) -> bool {
    use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut done = 0;
    // SAFETY: the destination is our buffer of `data.len()` bytes; the
    // kernel checks the source.
    unsafe {
        ReadProcessMemory(GetCurrentProcess(), address as *const _, data.as_mut_ptr().cast(), data.len(), &mut done) != 0
            && done == data.len()
    }
}

/// Statistics queries a frame may take.
const QUERIES: u32 = 16_384;

/// A heap of pipeline-statistics queries with the mesh-shader counts if the
/// device has them, else the plain ones.
fn stats_heap(device: &ID3D12Device) -> Option<(ID3D12QueryHeap, D3D12_QUERY_TYPE)> {
    // `VICTORY_PIXEL_PROBE_STATS=0`: the texel probe alone.
    if std::env::var_os("VICTORY_PIXEL_PROBE_STATS").is_some_and(|v| v == "0") {
        return None;
    }
    for (heap_kind, kind) in [
        (D3D12_QUERY_HEAP_TYPE_PIPELINE_STATISTICS1, D3D12_QUERY_TYPE_PIPELINE_STATISTICS1),
        (D3D12_QUERY_HEAP_TYPE_PIPELINE_STATISTICS, D3D12_QUERY_TYPE_PIPELINE_STATISTICS),
    ] {
        let desc = D3D12_QUERY_HEAP_DESC { Type: heap_kind, Count: QUERIES, NodeMask: 0 };
        let mut heap: Option<ID3D12QueryHeap> = None;
        // SAFETY: plain creation.
        if unsafe { device.CreateQueryHeap(&desc, &mut heap) }.is_ok()
            && let Some(heap) = heap
        {
            return Some((heap, kind));
        }
    }
    None
}

/// Resolves the frame's statistics queries and writes them, one line a draw.
fn write_stats(frame: u64, p: &Probe, folder: &std::path::Path) {
    let Some((heap, kind)) = p.stats.as_ref() else { return };
    let count = p.query - p.start;
    if count == 0 {
        return;
    }
    let Some(host) = crate::host::host() else { return };
    let words = if *kind == D3D12_QUERY_TYPE_PIPELINE_STATISTICS1 { 14 } else { 11 };
    let size = u64::from(count) * words * 8;
    let heap_props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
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
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: plain creation.
    if unsafe {
        host.device
            .CreateCommittedResource(&heap_props, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut buffer)
    }
    .is_err()
    {
        return;
    }
    let Some(buffer) = buffer else { return };
    let Ok(list) = host.new_list() else { return };
    // SAFETY: an open list of ours; every query ended (the frame has run).
    unsafe { list.list.ResolveQueryData(heap, *kind, p.start, count, &buffer, 0) };
    list.close();
    host.execute(&[&list]);
    let mut data = std::ptr::null_mut();
    // SAFETY: the resolve has run; the mapping spans the buffer.
    let values = unsafe {
        if buffer.Map(0, None, Some(&mut data)).is_err() {
            return;
        }
        let v = std::slice::from_raw_parts(data.cast::<u64>(), (size / 8) as usize).to_vec();
        buffer.Unmap(0, None);
        v
    };
    use std::fmt::Write;
    let mut out = format!(
        "pipeline statistics of frame {frame}, one line a probed draw in recorded order: ps = pixel-shader invocations, cprim = primitives out of the clipper{}\n",
        if words == 14 { ", as/ms = amplification/mesh-shader invocations, msprim = primitives the mesh shader put out" } else { "" }
    );
    for (q, (text, records)) in p.asked.iter().enumerate() {
        let s = &values[q * words as usize..(q + 1) * words as usize];
        // IAVertices, IAPrimitives, VSInvocations, GSInvocations,
        // GSPrimitives, CInvocations, CPrimitives, PSInvocations,
        // HSInvocations, DSInvocations, CSInvocations[, ASInvocations,
        // MSInvocations, MSPrimitives].
        let _ = write!(out, "{q} ps={} cinv={} cprim={}", s[7], s[5], s[6]);
        if words == 14 {
            let _ = write!(out, " as={} ms={} msprim={}", s[11], s[12], s[13]);
        }
        let _ = writeln!(out, " | {records}| {text}");
    }
    let _ = std::fs::write(folder.join(format!("frame-{frame}-stats.txt")), out);
}

/// Right after the draw call: the "after" copies of the list's pending draw.
pub(crate) fn after(list: &crate::host::HostList) {
    if points().is_empty() {
        return;
    }
    let key = std::ptr::from_ref(list) as usize;
    let mut probe = PROBE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(p) = probe.as_mut() else { return };
    // Whatever frame it is now: a query begun before is ended.
    end_open(list, p.stats.as_ref());
    if p.frame != crate::queue::presented() + 1 {
        return;
    }
    let Some(w) = p.pending.remove(&key) else { return };
    let mut copies = Vec::with_capacity(w.points.len());
    let text = std::sync::Arc::new(w.text);
    for &(point, texel, before) in &w.points {
        let after = (p.next < SLOTS).then(|| {
            let slot = p.next;
            p.next += 1;
            copies.push((texel, slot));
            slot
        });
        p.done.push(Done {
            list: key,
            target: w.target,
            point,
            at: texel,
            size: w.size,
            format: w.format,
            before,
            after,
            text: text.clone(),
        });
    }
    copy_texels(list, &w.texture, &p.buffer, &copies);
}

/// At the present of `frame`, every submission run: writes the draws that
/// changed a texel.
pub(crate) fn report(frame: u64) {
    let shares = points();
    if shares.is_empty() {
        return;
    }
    let Some(p) = PROBE.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    if p.frame != frame {
        *PROBE.lock().unwrap_or_else(|e| e.into_inner()) = Some(p);
        return;
    }
    let unfinished = p.pending.len();
    let Some(folder) = crate::capture::folder() else { return };
    let mut data = std::ptr::null_mut();
    // SAFETY: every submission has run (the frame was settled); the
    // mapping spans the buffer.
    let bytes = unsafe {
        if p.buffer.Map(0, None, Some(&mut data)).is_err() {
            return;
        }
        let v = std::slice::from_raw_parts(data.cast::<u8>(), (p.next * SLOT) as usize).to_vec();
        p.buffer.Unmap(0, None);
        v
    };
    // Bytes of one texel by DXGI format (the copy writes only those).
    let size = |format: i32| match format {
        1..=4 => 16,
        5..=8 => 12,
        9..=18 => 8,
        _ => 4,
    };
    let texel = |slot: u64, n: usize| {
        let at = (slot * SLOT) as usize;
        let mut s = String::new();
        for b in &bytes[at..at + n] {
            s.push_str(&format!("{b:02x}"));
        }
        s
    };
    use std::fmt::Write;
    let mut out = String::new();
    let mut changed = 0;
    for (i, d) in p.done.iter().enumerate() {
        let n = size(d.format);
        let Some(after) = d.after.map(|s| texel(s, n)) else { continue };
        let before = texel(d.before, n);
        if before == after {
            continue;
        }
        changed += 1;
        let _ = writeln!(
            out,
            "{i} p{} list {:#x} target {:#x} {}x{} f{} at {},{}: {before} -> {after} | {}",
            d.point, d.list, d.target, d.size.0, d.size.1, d.format, d.at.0, d.at.1, d.text
        );
    }
    let mut head = format!(
        "pixel probe of frame {frame}: {} point-draws probed, {changed} changed their texel, {unfinished} draws without an after copy; texels as raw bytes (the format's size)\npoints:",
        p.done.len()
    );
    for (i, s) in shares.iter().enumerate() {
        let _ = write!(head, " p{i}={},{}", s.0, s.1);
    }
    head.push('\n');
    let _ = std::fs::write(folder.join(format!("frame-{frame}-probe.txt")), head + &out);
    tracing::info!(frame, probed = p.done.len(), changed, unfinished, "pixel probe written");
    write_stats(frame, &p, folder);
    write_cards(frame, &p, folder);
    crate::meshprobe::report(frame, folder);
    crate::entities::dump(frame, folder);
    crate::trap::arm(frame, folder);
    // The buffer and the query heap are kept for the next captured frame.
    *PROBE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Probe {
        frame: 0,
        buffer: p.buffer,
        next: 0,
        stats: p.stats,
        query: p.query,
        start: p.query,
        asked: Vec::new(),
        done: Vec::new(),
        pending: Default::default(),
        cards: p.cards,
        card_next: 0,
        card_copies: Vec::new(),
        card_record: Vec::new(),
        card_keep: Vec::new(),
    });
}

/// `records` of a probed draw of the traced material (`VICTORY_WRITER_TRAP_PIXEL`,
/// the fence's by default): copied on the card from where the card reads
/// them (title memory in place, renderer port 1), right before the draw.
fn copy_records(list: &crate::host::HostList, p: &mut Probe, records: &[(String, u64, usize)]) {
    let Some(host) = crate::host::host() else { return };
    if p.cards.is_none() {
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: CARD_BYTES,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut b: Option<ID3D12Resource> = None;
        // SAFETY: plain creation.
        if unsafe { host.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut b) }.is_err() {
            return;
        }
        p.cards = b;
    }
    let Some(cards) = p.cards.clone() else { return };
    let draw = p.asked.len();
    for (slot, address, n) in records {
        let n = (*n).max(4);
        if p.card_next + n as u64 > CARD_BYTES {
            continue;
        }
        // The copy the card reads for that range (a host copy, or the title's
        // pages in place), at the range's own offset in it.
        let Some(shadow) = crate::shadow::find(*address, n as u64) else { continue };
        let n = (n as u64).min(shadow.left(*address)) as usize;
        if n == 0 {
            continue;
        }
        let at = p.card_next;
        p.card_next = (p.card_next + n as u64).next_multiple_of(16);
        let mut record = vec![0u8; n];
        if !read_title(*address, &mut record) {
            record.clear();
        }
        // SAFETY: an open list of ours; the copy holds the range from
        // `offset`; buffers in the common state are promoted to copy source.
        unsafe { (*list.list).CopyBufferRegion(&cards, at, &shadow.buffer, shadow.offset(*address), n as u64) };
        p.card_record.push(record);
        p.card_copies.push((draw, slot.clone(), *address, at, n));
        p.card_keep.push(shadow.buffer.clone());
    }
}

/// `frame-<n>-cards.txt`: per traced draw (its line number in the stats
/// file) and record, the words the card read right before the draw, and
/// the words title memory holds now (at the present).
fn write_cards(frame: u64, p: &Probe, folder: &std::path::Path) {
    let Some(cards) = p.cards.as_ref() else { return };
    if p.card_copies.is_empty() {
        return;
    }
    let mut data = std::ptr::null_mut();
    // SAFETY: every submission has run (the frame was settled); the mapping
    // spans the buffer.
    let bytes = unsafe {
        if cards.Map(0, None, Some(&mut data)).is_err() {
            return;
        }
        let v = std::slice::from_raw_parts(data.cast::<u8>(), p.card_next as usize).to_vec();
        cards.Unmap(0, None);
        v
    };
    let words = |b: &[u8]| {
        let mut s = String::new();
        for w in b.chunks(4) {
            let mut x = [0u8; 4];
            x[..w.len()].copy_from_slice(w);
            s.push_str(&format!(" {:08x}", u32::from_le_bytes(x)));
        }
        s
    };
    use std::fmt::Write;
    let mut out = format!(
        "ranges the traced material's draws read in frame {frame} (exact view ranges, constant buffers, root views): draw (stats line), stage+kind+binding, title address, bytes | card = the host copy the card reads, copied right before the draw | rec = title memory when the draw was recorded (only when it differs from card) | now = title memory at the present (only when it differs from card)\n"
    );
    for (i, (draw, slot, address, at, n)) in p.card_copies.iter().enumerate() {
        let card = &bytes[*at as usize..*at as usize + n];
        let rec = p.card_record.get(i).map(Vec::as_slice).unwrap_or(&[]);
        let at_record = if rec.is_empty() {
            " | rec unreadable".to_string()
        } else if rec == card {
            " | rec same".to_string()
        } else {
            format!(" | rec{}", words(rec))
        };
        let mut now = vec![0u8; *n];
        let later = if read_title(*address, &mut now) {
            if now == card { " | now same".to_string() } else { format!(" | now{}", words(&now)) }
        } else {
            " | now unreadable".to_string()
        };
        let _ = writeln!(out, "{draw} {slot} {address:#x} {n} | card{}{at_record}{later}", words(card));
    }
    let _ = std::fs::write(folder.join(format!("frame-{frame}-cards.txt")), out);
}