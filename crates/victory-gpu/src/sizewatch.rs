//! `VICTORY_SIZE_WATCH=1` (diagnostics; with `VICTORY_BVH_BUILDER=1`): finds
//! the code that reads a ray-tracing structure's compacted size. The title
//! asks the structure builder for the size (its one-thread program that
//! stores it into a small title buffer: `memory.rs` `asks_size`), reads the
//! slot a frame or two later without checking it has arrived, allocates that
//! much and copies the structure there; with our late submissions it read an
//! older structure's size and 41 % of the copies overran their neighbours
//! (run 2026-11-27 23:04, `VICTORY_BVH_TRACE=1`).
//!
//! Every [`ARM_EVERY`] frames the four most recently asked slots are put into
//! debug registers 0-3 of every other thread as 8-byte read/write
//! watchpoints (as `trap.rs` does for writes). A hit keeps the instruction's
//! end address (rip), the slot, the frame, `rax` (often the value a load took; the slot is not read in the handler: that fires the watchpoint again), how many frames
//! after the ask it came, and up to [`STACK`] return-address candidates (stack
//! qwords inside the title image). Every [`REPORT_EVERY`] frames the hits
//! are logged by instruction, module and offset (`victory_gpu::sizewatch=info`):
//! the title's read is the one in its image (offset = exe address - 0x140000000),
//! our copy-back's write is in ours. Threads started after arming are not
//! watched; the arming thread itself is not either.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};

const ARM_EVERY: u64 = 30;
const REPORT_EVERY: u64 = 300;
const HITS: usize = 8192;
const STACK: usize = 4;
/// Bytes of the title image counted as its code (its sections end before this).
const TITLE_SPAN: u64 = 0x0C00_0000;

pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_SIZE_WATCH").is_some_and(|v| v == "1"))
}

struct Asked {
    /// Recently asked slots: (slot, frame asked), newest last.
    recent: Vec<(u64, u64)>,
    armed_frame: u64,
    reported_frame: u64,
    /// When each watched slot (debug register) was last asked.
    asked_at: [u64; 4],
}

static ASKED: Mutex<Asked> =
    Mutex::new(Asked { recent: Vec::new(), armed_frame: 0, reported_frame: 0, asked_at: [0; 4] });
static WATCHED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static WATCH_ASKED: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static INSTALLED: AtomicBool = AtomicBool::new(false);

static HIT_RIP: [AtomicU64; HITS] = [const { AtomicU64::new(0) }; HITS];
static HIT_SLOT: [AtomicU64; HITS] = [const { AtomicU64::new(0) }; HITS];
static HIT_VALUE: [AtomicU64; HITS] = [const { AtomicU64::new(0) }; HITS];
/// Frame of the hit minus the frame its slot was asked.
static HIT_AFTER: [AtomicU64; HITS] = [const { AtomicU64::new(0) }; HITS];
static HIT_STACK: [[AtomicU64; STACK]; HITS] = [const { [const { AtomicU64::new(0) }; STACK] }; HITS];
static HIT_COUNT: AtomicUsize = AtomicUsize::new(0);

/// The builder was asked for a size into `slot` in `frame` (from
/// `memory::ready`). Arms and reports on their schedules.
pub(crate) fn asked(slot: u64, frame: u64) {
    if !on() || slot == 0 {
        return;
    }
    let mut a = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    a.recent.retain(|&(s, _)| s != slot);
    a.recent.push((slot, frame));
    if a.recent.len() > 64 {
        a.recent.remove(0);
    }
    for (i, w) in WATCHED.iter().enumerate() {
        if w.load(Relaxed) == slot & !7 {
            a.asked_at[i] = frame;
            WATCH_ASKED[i].store(frame, Relaxed);
        }
    }
    if frame >= a.reported_frame + REPORT_EVERY {
        a.reported_frame = frame;
        report(frame);
    }
    if frame >= a.armed_frame + ARM_EVERY {
        a.armed_frame = frame;
        let mut chosen: Vec<(u64, u64)> = Vec::new();
        for &(s, f) in a.recent.iter().rev() {
            if !chosen.iter().any(|c| c.0 == s & !7) {
                chosen.push((s & !7, f));
            }
            if chosen.len() == 4 {
                break;
            }
        }
        drop(a);
        arm(&chosen);
    }
}

fn arm(chosen: &[(u64, u64)]) {
    if !INSTALLED.swap(true, Relaxed) {
        // SAFETY: a plain registration; the handler reads its arguments and
        // atomics, and changes only the debug status of the context.
        unsafe { windows_sys::Win32::System::Diagnostics::Debug::AddVectoredExceptionHandler(1, Some(handler)) };
    }
    let mut dr = [0u64; 4];
    let mut dr7 = 0u64;
    for (i, &(slot, frame)) in chosen.iter().enumerate() {
        dr[i] = slot;
        // Local enable (bit 2i), on reads and writes (RW = 11 at bit 16 + 4i),
        // 8 bytes (LEN = 10 at bit 18 + 4i).
        dr7 |= 1 << (2 * i);
        dr7 |= 0b11 << (16 + 4 * i);
        dr7 |= 0b10 << (18 + 4 * i);
        WATCH_ASKED[i].store(frame, Relaxed);
    }
    for (i, w) in WATCHED.iter().enumerate() {
        w.store(dr[i], Relaxed);
    }
    let slots: Vec<String> = chosen.iter().map(|c| format!("{:#x}", c.0)).collect();
    // From a thread of its own: `set_debug` leaves out the thread that calls
    // it, and the caller (a recording thread, maybe the title's) may be the
    // reader.
    let _ = std::thread::Builder::new().name("victory-size-watch".into()).spawn(move || {
        let threads = crate::trap::set_debug(dr, dr7);
        tracing::info!(?slots, threads, "size watch: watchpoints set");
    });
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
    let which = context.Dr6 & 0xf;
    let Some(w) = (0..4).find(|&i| which & (1 << i) != 0 && WATCHED[i].load(Relaxed) != 0) else {
        return CONTINUE_SEARCH;
    };
    let i = HIT_COUNT.fetch_add(1, Relaxed);
    if i < HITS {
        let slot = WATCHED[w].load(Relaxed);
        HIT_RIP[i].store(context.Rip, Relaxed);
        HIT_SLOT[i].store(slot, Relaxed);
        // Not the slot itself: reading it here fires the watchpoint again,
        // inside this handler, until the stack runs out (run 2026-11-27
        // 23:20, 0xc00000fd 41 s in). `rax` instead: a load of the slot
        // usually lands there.
        HIT_VALUE[i].store(context.Rax, Relaxed);
        let frame = crate::frame::current();
        HIT_AFTER[i].store(frame.saturating_sub(WATCH_ASKED[w].load(Relaxed)), Relaxed);
        // Return-address candidates: stack qwords that point into a module
        // (checked at the report; here only read, 64 qwords at most).
        let mut k = 0;
        let rsp = context.Rsp;
        let base = crate::entities::title_base() as u64;
        let title = base..base + TITLE_SPAN;
        let mut q = 0;
        while k < STACK && q < 64 {
            let mut buf = [0u8; 8];
            if crate::probe::read_title(rsp + q * 8, &mut buf) {
                let x = u64::from_le_bytes(buf);
                if base != 0 && title.contains(&x) {
                    HIT_STACK[i][k].store(x, Relaxed);
                    k += 1;
                }
            }
            q += 1;
        }
    }
    context.Dr6 &= !0xf;
    CONTINUE_EXECUTION
}

/// `module+offset` for an address (the module's file name), or the address.
fn place(at: u64) -> String {
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleFileNameW,
        GetModuleHandleExW,
    };
    let base = crate::entities::title_base() as u64;
    if base != 0 && (base..base + TITLE_SPAN).contains(&at) {
        return format!("title+{:#x} (exe {:#x})", at - base, at - base + 0x1_4000_0000);
    }
    let mut module = std::ptr::null_mut();
    // SAFETY: plain queries; the module stays loaded (no reference taken).
    unsafe {
        if GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            at as *const u16,
            &mut module,
        ) != 0
        {
            let mut name = [0u16; 260];
            let n = GetModuleFileNameW(module, name.as_mut_ptr(), name.len() as u32) as usize;
            let full = String::from_utf16_lossy(&name[..n]);
            let short = full.rsplit(['\\', '/']).next().unwrap_or(&full).to_string();
            return format!("{short}+{:#x}", at - module as u64);
        }
    }
    format!("{at:#x}")
}

fn report(frame: u64) {
    let n = HIT_COUNT.swap(0, Relaxed).min(HITS);
    if n == 0 {
        tracing::info!(frame, "size watch: no hits since the last report");
        return;
    }
    #[derive(Default)]
    struct By {
        count: u32,
        after: std::collections::BTreeMap<u64, u32>,
        values: Vec<u64>,
        stack: Vec<u64>,
    }
    let mut by = std::collections::BTreeMap::<u64, By>::new();
    for i in 0..n {
        let e = by.entry(HIT_RIP[i].load(Relaxed)).or_default();
        e.count += 1;
        *e.after.entry(HIT_AFTER[i].load(Relaxed)).or_default() += 1;
        let v = HIT_VALUE[i].load(Relaxed);
        if e.values.len() < 4 && !e.values.contains(&v) {
            e.values.push(v);
        }
        if e.stack.is_empty() {
            e.stack = HIT_STACK[i].iter().map(|s| s.load(Relaxed)).filter(|&s| s != 0).collect();
        }
    }
    for (rip, e) in &by {
        let after: Vec<String> = e.after.iter().map(|(k, c)| format!("+{k}:{c}")).collect();
        let stack: Vec<String> = e.stack.iter().map(|&s| place(s)).collect();
        tracing::info!(
            frame,
            at = %place(*rip),
            times = e.count,
            frames_after_ask = %after.join(" "),
            rax = ?e.values.iter().map(|v| format!("{v:#x}")).collect::<Vec<_>>(),
            stack = %stack.join(" < "),
            "size watch: an access to a size slot (rip after the instruction)"
        );
    }
}
