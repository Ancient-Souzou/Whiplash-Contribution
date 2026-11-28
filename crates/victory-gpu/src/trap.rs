//! `VICTORY_WRITER_TRAP=1` (diagnostics; with `VICTORY_PIXEL_PROBE` and
//! `VICTORY_CAPTURE`): finds the title code that writes the per-draw
//! instance words (`s1+48` of the material programs: bits 0-15 instance,
//! 16-23 the fade's dither byte, 24-31 alpha), with the CPU's hardware
//! watchpoints. In a captured frame the probe notes those records'
//! addresses ([`note`]); at the frame's present ([`arm`]) four of them (on
//! different pages) are put in debug registers 0-3 of every other thread of
//! the process, as 4-byte write watchpoints. Those records sit in rings the
//! title fills anew every frame or few, so the same code writes them again;
//! the CPU then raises a single-step exception after the writing
//! instruction; our vectored handler keeps that instruction's end address
//! (the exception's rip) and which watchpoint, clears the status and goes
//! on. No memory protection changes (a first version with guard pages hung
//! the title, 2026-11-27 16:52). The next captured frame writes what was
//! caught to `frame-<n>-writers.txt`, by instruction; `rip - <the title
//! image's mapped base>` is its offset (the run's stdout says the base).
//! Threads started after arming are not watched.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};

/// Hits kept.
const HITS: usize = 4096;

static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

pub(crate) fn on() -> bool {
    *ON.get_or_init(|| std::env::var_os("VICTORY_WRITER_TRAP").is_some_and(|v| v == "1"))
}

/// The pixel program whose draws' `s1+48` records are instance words
/// (`VICTORY_WRITER_TRAP_PIXEL`, a hash prefix; default the fence's material,
/// `PS_DeferredTextured_942fcba4`): in other programs that slot holds other
/// records (a first try watched those, 2026-11-27 17:09).
pub(crate) fn program() -> &'static str {
    static PIXEL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    PIXEL.get_or_init(|| {
        let hash = std::env::var("VICTORY_WRITER_TRAP_PIXEL").unwrap_or_else(|_| "b5640b1075483a54".into());
        format!("pixel {hash}")
    })
}

/// Addresses of instance-word records seen in the captured frame.
static NOTED: Mutex<Vec<u64>> = Mutex::new(Vec::new());
/// The watched addresses (debug registers 0-3).
static WATCHED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// Hits: rip after the writing instruction, the watchpoints that fired.
static HIT_RIP: [AtomicU64; HITS] = [const { AtomicU64::new(0) }; HITS];
static HIT_WHICH: [AtomicU64; HITS] = [const { AtomicU64::new(0) }; HITS];
/// The 4-byte value at the watched address right after the write.
static HIT_VALUE: [AtomicU64; HITS] = [const { AtomicU64::new(0) }; HITS];
static HIT_COUNT: AtomicUsize = AtomicUsize::new(0);
static INSTALLED: AtomicBool = AtomicBool::new(false);

/// The probe met an instance-word record at `address`.
pub(crate) fn note(address: u64) {
    if !on() {
        return;
    }
    let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
    if noted.len() < 4096 {
        noted.push(address);
    }
}

const STATUS_SINGLE_STEP: i32 = 0x8000_0004_u32 as i32;

unsafe extern "system" fn handler(info: *mut windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS) -> i32 {
    const CONTINUE_EXECUTION: i32 = -1;
    const CONTINUE_SEARCH: i32 = 0;
    // SAFETY: the system passes valid pointers.
    let (record, context) = unsafe { (&*(*info).ExceptionRecord, &mut *(*info).ContextRecord) };
    if record.ExceptionCode != STATUS_SINGLE_STEP {
        return CONTINUE_SEARCH;
    }
    if SKIP_ARMED.load(Relaxed) {
        return skip_hit(context);
    }
    // Bits 0-3 of DR6: which watchpoint fired; ours only if it is armed.
    let which = context.Dr6 & 0xf;
    let ours = (0..4).any(|i| which & (1 << i) != 0 && WATCHED[i].load(Relaxed) != 0);
    if !ours {
        return CONTINUE_SEARCH;
    }
    let i = HIT_COUNT.fetch_add(1, Relaxed);
    if i < HITS {
        HIT_RIP[i].store(context.Rip, Relaxed);
        HIT_WHICH[i].store(which, Relaxed);
        // The value written (the lowest watchpoint that fired; its address
        // was just written, so it is mapped).
        if let Some(w) = (0..4).find(|w| which & (1 << w) != 0) {
            let at = WATCHED[w].load(Relaxed);
            if at != 0 {
                // SAFETY: a 4-byte aligned address the faulting thread just wrote.
                let v = unsafe { std::ptr::read_volatile(at as *const u32) };
                HIT_VALUE[i].store(u64::from(v), Relaxed);
            }
        }
    }
    context.Dr6 &= !0xf;
    CONTINUE_EXECUTION
}

/// `GetThreadContext` wants a 16-byte aligned context.
#[repr(C, align(16))]
struct Aligned(windows_sys::Win32::System::Diagnostics::Debug::CONTEXT);

/// Puts `addresses` (up to 4) into debug registers 0-3 of every other thread
/// of the process, as 4-byte write watchpoints; none: clears them. Returns
/// the threads set.
fn set_watchpoints(addresses: &[u64]) -> usize {
    let mut dr = [0u64; 4];
    let mut dr7 = 0u64;
    for (i, &a) in addresses.iter().take(4).enumerate() {
        dr[i] = a & !3;
        // Local enable (bit 2i), on writes (RW = 01 at bit 16 + 4i), 4 bytes
        // (LEN = 11 at bit 18 + 4i).
        dr7 |= 1 << (2 * i);
        dr7 |= 0b01 << (16 + 4 * i);
        dr7 |= 0b11 << (18 + 4 * i);
    }
    set_debug(dr, dr7)
}

/// Puts `dr` and `dr7` into the debug registers of every other thread of
/// the process. Returns the threads set.
pub(crate) fn set_debug(dr: [u64; 4], dr7: u64) -> usize {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::Debug::{
        CONTEXT_DEBUG_REGISTERS_AMD64, GetThreadContext, SetThreadContext,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcessId, GetCurrentThreadId, OpenThread, ResumeThread, SuspendThread, THREAD_GET_CONTEXT,
        THREAD_SET_CONTEXT, THREAD_SUSPEND_RESUME,
    };
    // The ids first (the snapshot allocates; nothing is suspended yet).
    // SAFETY: plain queries and a snapshot of this process's threads.
    let (me, process, snapshot) =
        unsafe { (GetCurrentThreadId(), GetCurrentProcessId(), CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0)) };
    if snapshot == INVALID_HANDLE_VALUE {
        return 0;
    }
    let mut ids = Vec::with_capacity(512);
    // SAFETY: zeroed is a valid THREADENTRY32; its size is set before use.
    let mut entry: THREADENTRY32 = unsafe { std::mem::zeroed() };
    entry.dwSize = size_of::<THREADENTRY32>() as u32;
    // SAFETY: `snapshot` is open; `entry` is sized.
    let mut more = unsafe { Thread32First(snapshot, &mut entry) } != 0;
    while more {
        if entry.th32OwnerProcessID == process && entry.th32ThreadID != me {
            ids.push(entry.th32ThreadID);
        }
        // SAFETY: as above.
        more = unsafe { Thread32Next(snapshot, &mut entry) } != 0;
    }
    // SAFETY: we opened it.
    unsafe { CloseHandle(snapshot) };
    let mut set = 0;
    // SAFETY: zeroed is a valid context to fill.
    let mut context: Aligned = unsafe { std::mem::zeroed() };
    for id in ids {
        // SAFETY: a thread of our own process. Nothing below allocates while
        // it is suspended (it may hold the heap's lock).
        unsafe {
            let thread = OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_SET_CONTEXT, 0, id);
            if thread.is_null() {
                continue;
            }
            if SuspendThread(thread) != u32::MAX {
                context.0.ContextFlags = CONTEXT_DEBUG_REGISTERS_AMD64;
                if GetThreadContext(thread, &mut context.0) != 0 {
                    context.0.Dr0 = dr[0];
                    context.0.Dr1 = dr[1];
                    context.0.Dr2 = dr[2];
                    context.0.Dr3 = dr[3];
                    context.0.Dr6 = 0;
                    context.0.Dr7 = dr7;
                    if SetThreadContext(thread, &context.0) != 0 {
                        set += 1;
                    }
                }
                ResumeThread(thread);
            }
            CloseHandle(thread);
        }
    }
    set
}

/// At a captured frame's present: writes the hits so far, then watches
/// four of the records noted in this frame.
pub(crate) fn arm(frame: u64, folder: &std::path::Path) {
    if skip_on() {
        arm_skip(frame, folder);
        return;
    }
    if !on() {
        return;
    }
    if !INSTALLED.swap(true, Relaxed) {
        // SAFETY: a plain registration; the handler reads its arguments and
        // atomics, and changes only the debug status of the context.
        unsafe { windows_sys::Win32::System::Diagnostics::Debug::AddVectoredExceptionHandler(1, Some(handler)) };
    }
    // What was caught since the last time.
    let n = HIT_COUNT.swap(0, Relaxed).min(HITS);
    let watched: Vec<u64> = WATCHED.iter().map(|w| w.load(Relaxed)).collect();
    // By instruction: times, and up to 6 values written.
    let mut by_rip = std::collections::BTreeMap::<(u64, u64), (u32, Vec<u64>)>::new();
    for i in 0..n {
        let e = by_rip.entry((HIT_RIP[i].load(Relaxed), HIT_WHICH[i].load(Relaxed))).or_default();
        e.0 += 1;
        let v = HIT_VALUE[i].load(Relaxed);
        if e.1.len() < 6 && !e.1.contains(&v) {
            e.1.push(v);
        }
    }
    let mut out = format!(
        "writer trap at frame {frame}: {n} writes caught at the watched addresses {watched:#x?}\nrip after the writing instruction, watchpoints that fired (bits 0-3), times, values written (an instance word: 0xAADDIIII, alpha, dither, instance):\n"
    );
    for ((rip, which), (count, values)) in &by_rip {
        out.push_str(&format!("{rip:#x} {which:#x} {count} {values:08x?}\n"));
    }
    let _ = std::fs::write(folder.join(format!("frame-{frame}-writers.txt")), out);
    tracing::info!(frame, hits = n, instructions = by_rip.len(), "writer trap written");
    // Watch four records of this frame, spread over the frame's list (the
    // ring is small: they may share a page).
    let noted = std::mem::take(&mut *NOTED.lock().unwrap_or_else(|e| e.into_inner()));
    let mut distinct: Vec<u64> = Vec::new();
    for a in noted {
        if !distinct.contains(&(a & !3)) {
            distinct.push(a & !3);
        }
    }
    let chosen: Vec<u64> = if distinct.len() <= 4 {
        distinct
    } else {
        (0..4).map(|k| distinct[k * (distinct.len() - 1) / 3]).collect()
    };
    for (i, w) in WATCHED.iter().enumerate() {
        w.store(chosen.get(i).copied().unwrap_or(0) & !3, Relaxed);
    }
    let threads = set_watchpoints(&chosen);
    tracing::info!(frame, ?chosen, threads, "writer trap: watchpoints set");
}

// `VICTORY_SKIP_TRAP=1` (diagnostics; with the pixel probe and capture):
// execute breakpoints on the title's instance-list fill (0x1450EB750, one
// call per visible entity and view) and on its check that the chosen detail
// level's list exists (`je` at 0x1450EB889 after `cmp [rsi+rcx*8+0x28], 0`:
// taken = the entity is left out of the frame). For the frames after each
// captured frame (`SKIP_FRAMES`), calls and skips are counted, and the
// skipped (batch, level) pairs kept with an entity and its place. The next
// captured frame writes them to `frame-<n>-skips.txt` and arms again.

const SKIP_FRAMES: u64 = 30;
const FILL: u64 = 0x1_450E_B750;
const LEVEL_CHECK: u64 = 0x1_450E_B889;
const SKIPPED_KEPT: usize = 1024;

static SKIP_ARMED: AtomicBool = AtomicBool::new(false);
static SKIP_UNTIL: AtomicU64 = AtomicU64::new(0);
static SKIP_CALLS: AtomicU64 = AtomicU64::new(0);
static SKIP_CHECKS: AtomicU64 = AtomicU64::new(0);
static SKIP_TAKEN: AtomicU64 = AtomicU64::new(0);
static SKIP_LEVEL_OUT: AtomicU64 = AtomicU64::new(0);
/// Per skip kept: batch, level, entity.
static SKIPPED: [[AtomicU64; 3]; SKIPPED_KEPT] = [const { [const { AtomicU64::new(0) }; 3] }; SKIPPED_KEPT];
static SKIPPED_N: AtomicUsize = AtomicUsize::new(0);

fn skip_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_SKIP_TRAP").is_some_and(|v| v == "1"))
}

fn skip_hit(context: &mut windows_sys::Win32::System::Diagnostics::Debug::CONTEXT) -> i32 {
    const CONTINUE_EXECUTION: i32 = -1;
    const CONTINUE_SEARCH: i32 = 0;
    let which = context.Dr6 & 0x3;
    if which == 0 {
        return CONTINUE_SEARCH;
    }
    let counting = crate::queue::presented() <= SKIP_UNTIL.load(Relaxed);
    if counting {
        if which & 1 != 0 {
            SKIP_CALLS.fetch_add(1, Relaxed);
        }
        if which & 2 != 0 {
            SKIP_CHECKS.fetch_add(1, Relaxed);
            // ZF (bit 6): the level's list pointer is null: the jump is taken.
            if context.EFlags & (1 << 6) != 0 {
                SKIP_TAKEN.fetch_add(1, Relaxed);
                // rbx: the level (tzcnt of the LOD mask + bias; out of 0..3 is
                // past the batch's four lists).
                let level = context.Rbx as i32;
                if !(0..4).contains(&level) {
                    SKIP_LEVEL_OUT.fetch_add(1, Relaxed);
                }
                let i = SKIPPED_N.fetch_add(1, Relaxed);
                if i < SKIPPED_KEPT {
                    SKIPPED[i][0].store(context.Rsi, Relaxed);
                    SKIPPED[i][1].store(u64::from(level as u32), Relaxed);
                    SKIPPED[i][2].store(context.R8, Relaxed);
                }
            }
        }
    }
    context.Dr6 &= !0xf;
    // Resume flag: run the instruction the breakpoint stopped before.
    context.EFlags |= 1 << 16;
    CONTINUE_EXECUTION
}

fn arm_skip(frame: u64, folder: &std::path::Path) {
    let base = crate::entities::title_base();
    if base == 0 {
        return;
    }
    if !INSTALLED.swap(true, Relaxed) {
        // SAFETY: as in `arm`.
        unsafe { windows_sys::Win32::System::Diagnostics::Debug::AddVectoredExceptionHandler(1, Some(handler)) };
    }
    // What the last window counted.
    let (calls, checks, taken, out_of_range) = (
        SKIP_CALLS.swap(0, Relaxed),
        SKIP_CHECKS.swap(0, Relaxed),
        SKIP_TAKEN.swap(0, Relaxed),
        SKIP_LEVEL_OUT.swap(0, Relaxed),
    );
    let n = SKIPPED_N.swap(0, Relaxed).min(SKIPPED_KEPT);
    let mut by_pair = std::collections::BTreeMap::<(u64, u64), (u32, u64)>::new();
    for s in SKIPPED.iter().take(n) {
        let e = by_pair.entry((s[0].load(Relaxed), s[1].load(Relaxed))).or_default();
        e.0 += 1;
        e.1 = s[2].load(Relaxed);
    }
    let mut out = format!(
        "skip trap before frame {frame} (the {SKIP_FRAMES} frames after the last captured one): {calls} fill calls, {checks} level checks, {taken} entities left out because the chosen level's list is missing ({out_of_range} with a level outside 0..3)\nbatch, level, times (of the first {SKIPPED_KEPT} kept), one entity and its place:\n"
    );
    for ((batch, level), (count, entity)) in &by_pair {
        let mut m = [0u8; 48];
        let place = if crate::probe::read_title(*entity + 0x40, &mut m) {
            let f = |i: usize| f32::from_le_bytes(m[i * 4..i * 4 + 4].try_into().unwrap_or_default());
            format!("({:.1}, {:.1}, {:.1})", f(3), f(7), f(11))
        } else {
            String::new()
        };
        out.push_str(&format!("{batch:#x} {} {count} {entity:#x} {place}\n", *level as i32));
    }
    let _ = std::fs::write(folder.join(format!("frame-{frame}-skips.txt")), out);
    tracing::info!(frame, calls, taken, "skip trap written");
    // Arm for the next frames: execute breakpoints (RW = 00, LEN = 00).
    let rebase = |a: u64| a - 0x1_4000_0000 + base as u64;
    SKIP_UNTIL.store(frame + SKIP_FRAMES, Relaxed);
    SKIP_ARMED.store(true, Relaxed);
    let threads = set_debug([rebase(FILL), rebase(LEVEL_CHECK), 0, 0], 0b0101);
    tracing::info!(frame, threads, "skip trap: breakpoints set");
}