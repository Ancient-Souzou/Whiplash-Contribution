//! Hardware write watchpoints: debug registers 0-3 on every thread of the process but the caller's,
//! and a vectored exception handler that tallies each write by the instruction that made it.
//!
//! The host functions are not in the game's import table: they are looked up in kernel32 with
//! [`crate::sys::proc`]. The handler only uses atomics (it can run on any thread, at any moment).
//! Pattern from VIctory's `victory-gpu/src/trap.rs` (proven there).

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};

use alloc::vec::Vec;

/// Distinct writing instructions tallied.
pub const SLOTS: usize = 64;
/// Stack words kept with each slot's first hit.
pub const STACK: usize = 32;

/// One writing instruction: the address after it (`rip` at the trap), the watchpoints it hit
/// (bits 0-3), how often, the last value at the watched address, and its first hit's registers.
pub struct Slot {
    pub rip: u64,
    pub which: u64,
    pub count: u64,
    pub value: u64,
    /// rax, rcx, rdx, rbx, rsp, rbp, rsi, rdi, r8-r15
    pub regs: [u64; 16],
    /// Low 64 bits of xmm0-15.
    pub xmm: [u64; 16],
    pub stack: [u64; STACK],
    /// Whether `regs`/`xmm`/`stack` were filled.
    pub sampled: bool,
}

static RIP: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];
static WHICH: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];
static COUNT: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];
static VALUE: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];
static REGS: [[AtomicU64; 16]; SLOTS] = [const { [const { AtomicU64::new(0) }; 16] }; SLOTS];
static XMM: [[AtomicU64; 16]; SLOTS] = [const { [const { AtomicU64::new(0) }; 16] }; SLOTS];
static STK: [[AtomicU64; STACK]; SLOTS] = [const { [const { AtomicU64::new(0) }; STACK] }; SLOTS];
static SAMPLED: [AtomicBool; SLOTS] = [const { AtomicBool::new(false) }; SLOTS];
/// Hits that found no free slot.
static OVERFLOW: AtomicU64 = AtomicU64::new(0);
/// The watched addresses (0 = unused) and their lengths.
static ADDR: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];
static LEN: [AtomicU32; 4] = [const { AtomicU32::new(0) }; 4];
static INSTALLED: AtomicBool = AtomicBool::new(false);

/// kernel32 entry points, looked up once.
struct Api {
    snapshot: usize,
    first: usize,
    next: usize,
    open: usize,
    suspend: usize,
    resume: usize,
    get: usize,
    set: usize,
    close: usize,
    pid: usize,
    tid: usize,
    add_handler: usize,
}

static API: [AtomicUsize; 12] = [const { AtomicUsize::new(0) }; 12];

fn api() -> Option<Api> {
    const NAMES: [&[u8]; 12] = [
        b"CreateToolhelp32Snapshot\0",
        b"Thread32First\0",
        b"Thread32Next\0",
        b"OpenThread\0",
        b"SuspendThread\0",
        b"ResumeThread\0",
        b"GetThreadContext\0",
        b"SetThreadContext\0",
        b"CloseHandle\0",
        b"GetCurrentProcessId\0",
        b"GetCurrentThreadId\0",
        b"AddVectoredExceptionHandler\0",
    ];
    for (i, n) in NAMES.iter().enumerate() {
        if API[i].load(Relaxed) == 0 {
            let f = crate::sys::proc(b"kernel32.dll\0", n);
            if f == 0 {
                return None;
            }
            API[i].store(f, Relaxed);
        }
    }
    let f = |i: usize| API[i].load(Relaxed);
    Some(Api {
        snapshot: f(0),
        first: f(1),
        next: f(2),
        open: f(3),
        suspend: f(4),
        resume: f(5),
        get: f(6),
        set: f(7),
        close: f(8),
        pid: f(9),
        tid: f(10),
        add_handler: f(11),
    })
}

// AMD64 CONTEXT offsets.
const C_FLAGS: usize = 0x30;
const C_DR0: usize = 0x48;
const C_DR6: usize = 0x68;
const C_DR7: usize = 0x70;
const C_RAX: usize = 0x78;
const C_RIP: usize = 0xF8;
const C_XMM0: usize = 0x1A0;
const CONTEXT_SIZE: usize = 0x4D0;
const CONTEXT_DEBUG_REGISTERS: u32 = 0x10_0010;

#[repr(C, align(16))]
struct Context([u8; CONTEXT_SIZE]);

unsafe fn at<T: Copy>(base: *const u8, off: usize) -> T {
    unsafe { core::ptr::read_unaligned(base.add(off).cast::<T>()) }
}

unsafe fn put<T>(base: *mut u8, off: usize, v: T) {
    unsafe { core::ptr::write_unaligned(base.add(off).cast::<T>(), v) }
}

unsafe extern "system" fn handler(info: *mut *mut u8) -> i32 {
    const CONTINUE_EXECUTION: i32 = -1;
    const CONTINUE_SEARCH: i32 = 0;
    let (record, ctx) = unsafe { (*info, *info.add(1)) };
    // EXCEPTION_SINGLE_STEP: data breakpoints report as a single step after the instruction.
    if record.is_null() || ctx.is_null() || unsafe { at::<u32>(record, 0) } != 0x8000_0004 {
        return CONTINUE_SEARCH;
    }
    let dr6: u64 = unsafe { at(ctx, C_DR6) };
    let mut mine = 0u64;
    for i in 0..4 {
        if ADDR[i].load(Relaxed) != 0 {
            mine |= 1 << i;
        }
    }
    let which = dr6 & 0xF & mine;
    if which == 0 {
        return CONTINUE_SEARCH;
    }
    let rip: u64 = unsafe { at(ctx, C_RIP) };
    let w = which.trailing_zeros() as usize;
    let a = ADDR[w].load(Relaxed);
    let value = match LEN[w].load(Relaxed) {
        8 => unsafe { core::ptr::read_volatile(a as *const u64) },
        _ => u64::from(unsafe { core::ptr::read_volatile(a as *const u32) }),
    };
    let mut slot = None;
    for i in 0..SLOTS {
        let r = RIP[i].load(Relaxed);
        if r == rip {
            slot = Some((i, false));
            break;
        }
        if r == 0 {
            match RIP[i].compare_exchange(0, rip, Relaxed, Relaxed) {
                Ok(_) => {
                    slot = Some((i, true));
                    break;
                }
                Err(now) if now == rip => {
                    slot = Some((i, false));
                    break;
                }
                Err(_) => {}
            }
        }
    }
    match slot {
        Some((i, fresh)) => {
            WHICH[i].fetch_or(which, Relaxed);
            COUNT[i].fetch_add(1, Relaxed);
            VALUE[i].store(value, Relaxed);
            if fresh {
                for k in 0..16 {
                    REGS[i][k].store(unsafe { at(ctx, C_RAX + 8 * k) }, Relaxed);
                    XMM[i][k].store(unsafe { at(ctx, C_XMM0 + 16 * k) }, Relaxed);
                }
                let rsp: u64 = unsafe { at(ctx, C_RAX + 8 * 4) };
                for k in 0..STACK {
                    // The thread's own stack at the trap: committed and readable.
                    STK[i][k].store(unsafe { core::ptr::read_volatile((rsp as usize + 8 * k) as *const u64) }, Relaxed);
                }
                SAMPLED[i].store(true, Relaxed);
            }
        }
        None => {
            OVERFLOW.fetch_add(1, Relaxed);
        }
    }
    unsafe { put::<u64>(ctx, C_DR6, dr6 & !0xF) };
    CONTINUE_EXECUTION
}

/// Watches up to 4 `(address, length)` pairs (length 1, 2, 4 or 8; the address is aligned down
/// to it) for writes, on every thread but this one; an empty list clears them. Returns the
/// threads set, or `None` if the host functions could not be found.
pub fn arm(points: &[(usize, u32)]) -> Option<usize> {
    let api = api()?;
    if !INSTALLED.swap(true, Relaxed) {
        unsafe { core::mem::transmute::<usize, unsafe extern "system" fn(u32, unsafe extern "system" fn(*mut *mut u8) -> i32) -> usize>(api.add_handler)(1, handler) };
    }
    let mut dr = [0u64; 4];
    let mut dr7 = 0u64;
    for i in 0..4 {
        match points.get(i) {
            Some(&(a, len)) => {
                let len = match len {
                    1 | 2 | 4 | 8 => len,
                    _ => 4,
                };
                let a = a & !(len as usize - 1);
                LEN[i].store(len, Relaxed);
                ADDR[i].store(a, Relaxed);
                dr[i] = a as u64;
                let code: u64 = match len {
                    1 => 0b00,
                    2 => 0b01,
                    8 => 0b10,
                    _ => 0b11,
                };
                // Local enable (bit 2i), on writes (RW = 01 at bit 16 + 4i), LEN at bit 18 + 4i.
                dr7 |= 1 << (2 * i);
                dr7 |= 0b01 << (16 + 4 * i);
                dr7 |= code << (18 + 4 * i);
            }
            None => ADDR[i].store(0, Relaxed),
        }
    }
    Some(set_debug(&api, dr, dr7))
}

fn set_debug(api: &Api, dr: [u64; 4], dr7: u64) -> usize {
    type Snap = unsafe extern "system" fn(u32, u32) -> isize;
    type Walk = unsafe extern "system" fn(isize, *mut u32) -> i32;
    type Open = unsafe extern "system" fn(u32, i32, u32) -> isize;
    type OnThread = unsafe extern "system" fn(isize) -> u32;
    type Ctx = unsafe extern "system" fn(isize, *mut u8) -> i32;
    type Close = unsafe extern "system" fn(isize) -> i32;
    type Id = unsafe extern "system" fn() -> u32;
    let t = |f: usize| f;
    unsafe {
        let snapshot: Snap = core::mem::transmute(t(api.snapshot));
        let first: Walk = core::mem::transmute(t(api.first));
        let next: Walk = core::mem::transmute(t(api.next));
        let open: Open = core::mem::transmute(t(api.open));
        let suspend: OnThread = core::mem::transmute(t(api.suspend));
        let resume: OnThread = core::mem::transmute(t(api.resume));
        let get: Ctx = core::mem::transmute(t(api.get));
        let set: Ctx = core::mem::transmute(t(api.set));
        let close: Close = core::mem::transmute(t(api.close));
        let pid: Id = core::mem::transmute(t(api.pid));
        let tid: Id = core::mem::transmute(t(api.tid));
        let (me, process) = (tid(), pid());
        // TH32CS_SNAPTHREAD
        let snap = snapshot(4, 0);
        if snap == -1 {
            return 0;
        }
        // The ids first: nothing may allocate while a thread is suspended (it may hold the heap lock).
        let mut ids: Vec<u32> = Vec::with_capacity(1024);
        // THREADENTRY32: size, usage, thread id, owner process id, base priority, delta, flags.
        let mut entry = [0u32; 7];
        entry[0] = 28;
        let mut more = first(snap, entry.as_mut_ptr()) != 0;
        while more {
            if entry[3] == process && entry[2] != me && ids.len() < ids.capacity() {
                ids.push(entry[2]);
            }
            more = next(snap, entry.as_mut_ptr()) != 0;
        }
        close(snap);
        let mut ctx = Context([0; CONTEXT_SIZE]);
        let c = ctx.0.as_mut_ptr();
        let mut done = 0;
        for &id in &ids {
            // THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_SET_CONTEXT
            let th = open(0x2 | 0x8 | 0x10, 0, id);
            if th == 0 {
                continue;
            }
            if suspend(th) != u32::MAX {
                put::<u32>(c, C_FLAGS, CONTEXT_DEBUG_REGISTERS);
                if get(th, c) != 0 {
                    for k in 0..4 {
                        put::<u64>(c, C_DR0 + 8 * k, dr[k]);
                    }
                    put::<u64>(c, C_DR6, 0);
                    put::<u64>(c, C_DR7, dr7);
                    if set(th, c) != 0 {
                        done += 1;
                    }
                }
                resume(th);
            }
            close(th);
        }
        done
    }
}

/// The tallied instructions so far (copies; the tallies keep counting).
pub fn slots() -> Vec<Slot> {
    let mut out = Vec::new();
    for i in 0..SLOTS {
        let rip = RIP[i].load(Relaxed);
        if rip == 0 {
            continue;
        }
        let sampled = SAMPLED[i].load(Relaxed);
        out.push(Slot {
            rip,
            which: WHICH[i].load(Relaxed),
            count: COUNT[i].load(Relaxed),
            value: VALUE[i].load(Relaxed),
            regs: core::array::from_fn(|k| REGS[i][k].load(Relaxed)),
            xmm: core::array::from_fn(|k| XMM[i][k].load(Relaxed)),
            stack: core::array::from_fn(|k| STK[i][k].load(Relaxed)),
            sampled,
        });
    }
    out
}

/// Hits that found no free slot (more than [`SLOTS`] distinct instructions).
pub fn overflow() -> u64 {
    OVERFLOW.load(Relaxed)
}

/// Forgets every tally (the watchpoints stay).
pub fn clear() {
    for i in 0..SLOTS {
        SAMPLED[i].store(false, Relaxed);
        COUNT[i].store(0, Relaxed);
        WHICH[i].store(0, Relaxed);
        RIP[i].store(0, Relaxed);
    }
    OVERFLOW.store(0, Relaxed);
}
