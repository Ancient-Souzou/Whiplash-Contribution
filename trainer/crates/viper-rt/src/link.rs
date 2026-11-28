//! The link block the patcher filled in.
//!
//! The block itself is a static in the mod image (emitted by `viper::register!`); its address is
//! handed to [`install`] on the first hook call. The values were written by the patcher after
//! compilation, so every read is volatile.

use core::ptr::{addr_of, read_volatile};
use core::sync::atomic::{AtomicPtr, Ordering};

use viper_layout::{Imp, Link, CONFIG_SIZE, LINK_MAGIC};

static LINK: AtomicPtr<Link> = AtomicPtr::new(core::ptr::null_mut());

/// Records where the link block is.
///
/// # Safety
/// `link` must point at the mod's exported link block, valid for the life of the process.
pub unsafe fn install(link: *const Link) {
    LINK.store(link as *mut Link, Ordering::Release);
}

fn block() -> *const Link {
    LINK.load(Ordering::Acquire)
}

/// Whether a link block was installed and the patcher filled it.
pub fn is_linked() -> bool {
    let l = block();
    // SAFETY: `install` promised a valid block; plain reads.
    !l.is_null() && unsafe { read_volatile(addr_of!((*l).magic)) == LINK_MAGIC && read_volatile(addr_of!((*l).linked)) != 0 }
}

/// The game image's base address at run time.
pub fn game_base() -> usize {
    // SAFETY: only called once linked.
    unsafe { read_volatile(addr_of!((*block()).game_base)) as usize }
}

/// The run-time address of a game RVA.
pub fn game_addr(rva: u32) -> usize {
    game_base() + rva as usize
}

/// The TimeDateStamp of the executable that was patched.
pub fn game_timestamp() -> u32 {
    unsafe { read_volatile(addr_of!((*block()).game_timestamp)) }
}

/// `(index, count)` of this mod among the mods linked into the executable.
pub fn slot() -> (u16, u16) {
    viper_layout::Link::slot(unsafe { read_volatile(addr_of!((*block()).mods)) })
}

/// The config text embedded by the patcher.
pub fn config_text() -> &'static [u8] {
    // SAFETY: the block is never written at run time.
    let cfg: &'static [u8; CONFIG_SIZE] = unsafe { &*addr_of!((*block()).config) };
    let n = cfg.iter().position(|&b| b == 0).unwrap_or(cfg.len());
    &cfg[..n]
}

/// The function the game's import slot for `i` currently points to.
#[inline]
pub(crate) fn import(i: Imp) -> usize {
    // SAFETY: the patcher resolved this slot; the loader filled it before the game ran.
    unsafe {
        let slot = read_volatile(addr_of!((*block()).imports[i as usize])) as *const usize;
        read_volatile(slot)
    }
}
