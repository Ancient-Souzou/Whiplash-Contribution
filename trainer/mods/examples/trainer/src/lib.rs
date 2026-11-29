//! A trainer, as an example VIper mod.
//!
//! **F4** opens the trainer menu: *Spawn vehicle* (every vehicle the game has, by name, with a
//! search field: type to filter, Enter to spawn) and *Player* (heal, invincible, infinite ammo,
//! infinite stamina, fast run, never wanted, perfect aim), *Vehicle* (repair, flip upright, boost, invincible vehicle) and
//! *Weapons* (every weapon you can carry, by name) and *World* (teleport to the map waypoint, time of
//! day, freeze time, weather, slow motion, clear the area). Each action shows a short message on
//! screen. Arrows or the numpad move, Enter
//! selects, Backspace or Escape goes back.
//!
//! | Action          | Default | What it does                                                         |
//! |-----------------|---------|----------------------------------------------------------------------|
//! | `spawn_vehicle` | F5      | Spawns a vehicle 5 m ahead of the player and seats them in it.        |
//! | `give_weapons`  | F6      | Gives the configured weapons with ammo and draws the first.           |
//! | `clear_wanted`  | F7      | Clears the wanted level.                                              |
//! | `never_wanted`  | F8      | Toggles "never wanted" (no wanted level, police ignore your crimes).  |
//! | `invincible`    | F9      | Toggles invincibility (the player takes no damage).                   |
//!
//! Settings (`[mod]` in viper.toml):
//! * `vehicle`: the vehicle to spawn, by the name the game shows (`"Banshee"`, `"Bravado Banshee"`;
//!   the best search match is used) or by 64-bit model hash. Default: the model of the nearest
//!   vehicle, or the first model of the game's own vehicle cheats when no vehicle is near.
//! * `weapons`: comma-separated weapons, by name or by 32-bit hash (`0x63701876`); `ammo` (default
//!   250). No default: GTA VI's weapon names differ from earlier games'.
//!
//! A model that isn't streamed in is spawned through the game's vehicle cheat, which loads it: that
//! vehicle appears next to the player a moment later, unseated, and the game counts a cheat as used.

#![no_std]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

use viper::menu::{Event, Menu, MenuHandler, Page, Row};
use viper::{catalog, vehicle, Error, Game, Key, Mod, Model, Result, VehicleModel, Weapon, WeaponModel};

/// How far ahead of the player the vehicle appears.
const SPAWN_DISTANCE_M: f32 = 5.0;
/// How far to the side of a spawned vehicle the player is put when the game won't seat them.
const DOOR_SIDE_M: f32 = 3.0;
/// How far to look for a vehicle to copy when no model is configured.
const COPY_RADIUS_M: f32 = 80.0;

viper::register!(register);

fn register(m: &mut Mod) {
    let configured: Option<Choice> = m.setting("vehicle").map(|v| {
        let v = v.trim();
        let hash = match v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
            Some(hex) => u64::from_str_radix(&hex.replace('_', ""), 16).ok(),
            None => v.parse::<u64>().ok(),
        };
        match hash {
            Some(h) => Choice::Hash(Model::from_hash(h)),
            None => Choice::Name(v.into()),
        }
    });
    let weapons: Vec<Weapon> = match m.setting("weapons") {
        Some(list) => list
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|w| match w.strip_prefix("0x").map(|h| u32::from_str_radix(&h.replace('_', ""), 16)) {
                Some(Ok(hash)) => Weapon::from_hash(hash),
                _ => Weapon::from_name(w),
            })
            .collect(),
        None => Vec::new(),
    };
    let ammo = m.setting_u64("ammo").map_or(250, |a| a.min(9999) as u32);
    if m.setting("perfect_aim_all").is_some_and(|v| matches!(v.trim(), "true" | "1" | "on" | "yes")) {
        AIM_ALL_SET.store(1, Ordering::Relaxed);
        viper::log!("perfect aim: test setting perfect_aim_all is on (every weapon, every ped)");
    }

    m.action("spawn_vehicle", Key::F5, move |g| {
        let me = g.player()?;
        if me.vehicle()?.is_some() {
            return Err(Error::Refused("already in a vehicle"));
        }
        let model = match &configured {
            Some(Choice::Hash(m)) => *m,
            Some(Choice::Name(name)) => match g.find_vehicle_models(name).first() {
                Some(v) => v.model,
                None => return Err(Error::NotFound),
            },
            None => nearest_vehicle_model(g)?,
        };
        spawn(g, model)
    });

    m.menu(Key::F4, TrainerMenu { menu_slow: true, ..TrainerMenu::default() });

    m.action("give_weapons", Key::F6, move |g| {
        if weapons.is_empty() {
            return Err(Error::InvalidArgument("no weapons configured: set `weapons` in viper.toml"));
        }
        let me = g.player()?;
        // The last weapon given is the one drawn, so give the first one last.
        for w in weapons.iter().rev() {
            me.give_weapon(*w, ammo)?;
        }
        Ok(())
    });

    m.action("clear_wanted", Key::F7, |g| g.player()?.clear_wanted_level());

    m.action("invincible", Key::F9, |g| {
        let me = g.player()?;
        let on = !me.is_invincible()?;
        me.set_invincible(on)?;
        viper::log!("invincible: {}", if on { "on" } else { "off" });
        Ok(())
    });

    let mut never_wanted = false;
    m.action("never_wanted", Key::F8, move |g| {
        g.player()?.never_wanted(!never_wanted)?;
        never_wanted = !never_wanted;
        viper::log!("never wanted: {}", if never_wanted { "on" } else { "off" });
        Ok(())
    });
}

/// Spawns `model` ahead of the player and seats them in it; a model that isn't streamed in goes
/// through the game's vehicle cheat, which loads it and places it next to the player.
fn spawn(g: &Game<'_>, model: Model) -> Result<()> {
    let me = g.player()?;
    if me.vehicle()?.is_some() {
        return Err(Error::Refused("already in a vehicle"));
    }
    // Through the game's own vehicle cheat first: it loads the whole model and places the
    // vehicle next to the player a moment later; the menu's tick seats the player in it. A
    // vehicle made directly (`spawn_vehicle`) with a model only partly streamed in came out
    // invisible and refused the player (the Ocelot Jugular, 2026-11-27): the player was left at
    // the door of a vehicle that was not there. The cheat keeps one such vehicle at a time.
    match g.spawn_vehicle_cheat(model) {
        Ok(()) => {
            PENDING_MODEL.store(model.hash(), Ordering::Relaxed);
            PENDING_TICKS.store(SEAT_WAIT_TICKS, Ordering::Relaxed);
            return Ok(());
        }
        Err(e) => viper::log!("the game's vehicle cheat refused {model}: {e}; made directly instead"),
    }
    let heading = me.heading()?;
    let car = g.spawn_vehicle(model, me.ahead(SPAWN_DISTANCE_M)?, heading)?;
    remember_spawned(&car);
    match me.enter(&car) {
        // Refused right after it is made: the menu's tick tries again for a while.
        Err(Error::Refused(_)) => {
            PENDING_MODEL.store(model.hash(), Ordering::Relaxed);
            PENDING_TICKS.store(SEAT_WAIT_TICKS, Ordering::Relaxed);
            Ok(())
        }
        other => other,
    }
}

/// "Perfect aim": the weapon objects in the player's hands (right, left) the stubs below answer
/// for; both 0 while it is off. Refreshed every tick (a new weapon is a new object).
static AIM_RIGHT: AtomicUsize = AtomicUsize::new(0);
static AIM_LEFT: AtomicUsize = AtomicUsize::new(0);
/// Test setting `perfect_aim_all` (viper.toml `[mod]`): with perfect aim on, the stubs answer for
/// every weapon, everyone's.
static AIM_ALL: AtomicUsize = AtomicUsize::new(0);
static AIM_ALL_SET: AtomicUsize = AtomicUsize::new(0);
/// Perfect aim is on (the stubs then also ask a weapon's owner).
static AIM_ON: AtomicUsize = AtomicUsize::new(0);

/// Whether `weapon` (an object the game's weapon getters take) belongs to the local player:
/// `[weapon+0x348]` is a holder whose virtual +0x58 returns the owning entity (the game's own
/// spread getter does the same, 0x140C91AB0). Called from the stubs, on game threads.
extern "C" fn aim_is_player(weapon: usize) -> u32 {
    use viper::__private::rt::engine::{plausible, rd};
    use viper::__private::rt::layout::game::LOCAL_PLAYER_PED;
    unsafe {
        let holder = rd::<usize>(weapon + 0x348);
        if !plausible(holder) {
            return 0;
        }
        let vt = rd::<usize>(holder);
        if !plausible(vt) {
            return 0;
        }
        let owner_of = core::mem::transmute::<usize, extern "C" fn(usize) -> usize>(rd::<usize>(vt + 0x58));
        let owner = owner_of(holder);
        let base = (*core::ptr::addr_of!(VIPER_LINK)).game_base as usize;
        let player = rd::<usize>(base + LOCAL_PLAYER_PED as usize);
        u32::from(owner != 0 && owner == player)
    }
}

/// The recoil recovery rate the recovery stub answers with (per second; recoil runs 0..1).
const AIM_RECOVERY: f32 = 10_000.0;
/// Diagnostics: per stub, a call counter and the last 64 calls as (weapon object, return address).
static AIM_SPREAD_CALLS: AtomicUsize = AtomicUsize::new(0);
static AIM_SPREAD_RING: [AtomicUsize; 128] = [const { AtomicUsize::new(0) }; 128];
static AIM_RECOVERY_CALLS: AtomicUsize = AtomicUsize::new(0);
static AIM_RECOVERY_RING: [AtomicUsize; 128] = [const { AtomicUsize::new(0) }; 128];
static AIM_MIN_CALLS: AtomicUsize = AtomicUsize::new(0);
static AIM_MIN_RING: [AtomicUsize; 128] = [const { AtomicUsize::new(0) }; 128];
static AIM_MAX_CALLS: AtomicUsize = AtomicUsize::new(0);
static AIM_MAX_RING: [AtomicUsize; 128] = [const { AtomicUsize::new(0) }; 128];

// Perfect aim. The patcher sends two of the game's weapon getters here (viper-layout
// `AIM_SPREAD_GET`, `AIM_RECOVERY_GET`; both start `push rsi; push rdi; sub rsp, 0x78`). For a
// weapon in the player's hands, with the toggle on, the spread is 0 (every shot on the aim line)
// and the recoil recovery rate huge (the recoil that makes the reticle bloom is gone at the next
// update); any other weapon runs the game's own function: those 6 bytes, then on at the 7th. No
// calls and no stack change before the jump back, so the function's own unwind data stays right.
// Each stub first notes the call (rax, r10, r11 and the flags are free: volatile, not arguments).
macro_rules! aim_stub {
    ($name:literal, $calls:ident, $ring:ident, $site:ident, [$($hit:literal),*]) => {
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        core::arch::global_asm!(
            concat!(".globl ", $name),
            ".p2align 4",
            concat!($name, ":"),
            "mov rax, qword ptr [rip + {calls}]",
            "inc rax",
            "mov qword ptr [rip + {calls}], rax",
            "and eax, 63",
            "shl eax, 4",
            "lea r10, [rip + {ring}]",
            "mov qword ptr [r10 + rax], rcx",
            "mov r11, qword ptr [rsp]",
            "mov qword ptr [r10 + rax + 8], r11",
            "test rcx, rcx",
            "jz 2f",
            "cmp qword ptr [rip + {all}], 0",
            "jne 3f",
            "cmp rcx, qword ptr [rip + {right}]",
            "je 3f",
            "cmp rcx, qword ptr [rip + {left}]",
            "je 3f",
            // Not a hand weapon: the HUD reticle passes other objects of the player's. Ask the
            // weapon's owner (only while perfect aim is on). Argument registers kept; the stack
            // is 16-aligned at the call (entry 8 + 4 pushes + 0x28).
            "cmp qword ptr [rip + {on}], 0",
            "je 2f",
            "push rcx",
            "push rdx",
            "push r8",
            "push r9",
            "sub rsp, 0x28",
            "call {is_player}",
            "add rsp, 0x28",
            "pop r9",
            "pop r8",
            "pop rdx",
            "pop rcx",
            "test eax, eax",
            "jnz 3f",
            "2:",
            "push rsi",
            "push rdi",
            "sub rsp, 0x78",
            "mov rax, qword ptr [rip + {link} + {base}]",
            "add rax, {resume}",
            "jmp rax",
            "3:",
            $($hit,)*
            "ret",
            ".pushsection .drectve,\"yni\"",
            concat!(".ascii \" /EXPORT:", $name, "\""),
            ".popsection",
            calls = sym $calls,
            ring = sym $ring,
            all = sym AIM_ALL,
            right = sym AIM_RIGHT,
            left = sym AIM_LEFT,
            on = sym AIM_ON,
            is_player = sym aim_is_player,
            link = sym VIPER_LINK,
            base = const viper::__private::rt::layout::link_offsets::GAME_BASE,
            resume = const viper::__private::rt::layout::game::$site.rva + viper::__private::rt::layout::game::AIM_SPREAD_LEN as u32,
        );
    };
}
aim_stub!("viper_aim_spread_hook", AIM_SPREAD_CALLS, AIM_SPREAD_RING, AIM_SPREAD_GET, ["vxorps xmm0, xmm0, xmm0"]);
aim_stub!("viper_aim_recovery_hook", AIM_RECOVERY_CALLS, AIM_RECOVERY_RING, AIM_RECOVERY_GET, ["mov eax, 0x461c4000", "vmovd xmm0, eax"]);
// RecoilAccuracyMin / Max = 0: they are INACCURACY (0 = perfect). The HUD's reticle accuracy is
// 1 - lerp(Min, Max, recoil) and the bullet accuracy 1 - lerp(..) x modifiers (0x140C922B0), so 0
// gives a perfect reticle and perfect bullets. (1.0 was tried 2026-11-28 08:48: the widest ring.)
aim_stub!("viper_aim_accuracy_min_hook", AIM_MIN_CALLS, AIM_MIN_RING, AIM_ACCURACY_MIN_GET, ["vxorps xmm0, xmm0, xmm0"]);
aim_stub!("viper_aim_accuracy_max_hook", AIM_MAX_CALLS, AIM_MAX_RING, AIM_ACCURACY_MAX_GET, ["vxorps xmm0, xmm0, xmm0"]);
const _: () = assert!(AIM_RECOVERY.to_bits() == 0x461c_4000);

/// The player's aim camera control (active camera +0x1250) while perfect aim is on, else 0.
static AIM_CTL: AtomicUsize = AtomicUsize::new(0);
static AIM_CAM_CALLS: AtomicUsize = AtomicUsize::new(0);
static AIM_CAM_HITS: AtomicUsize = AtomicUsize::new(0);
static AIM_CAM_KICKS: AtomicUsize = AtomicUsize::new(0);
/// The last non-zero pitch extra [ctl+0x1F0] the stub dropped (f32 bits).
static AIM_CAM_LAST: AtomicU32 = AtomicU32::new(0);
/// The last non-zero heading shake [ctl+0x390] the stub dropped (f32 bits), and how many.
static AIM_CAM_SHAKE: AtomicU32 = AtomicU32::new(0);
static AIM_CAM_SHAKES: AtomicUsize = AtomicUsize::new(0);

// Perfect aim, the climb (run 2026-11-29 02:47). The patcher sends the aim camera's per-frame
// turn (viper-layout `AIM_CAM_UPDATE`, 0x1408F36C0, rcx = ctl, rdx = the input heading/pitch)
// here. The input is (last angle + extra) x scale per axis; the extras ([ctl+0x50] heading,
// [ctl+0x1F0] pitch) carry the firing kick (the stick comes in later, inside the function). For
// the player's camera with the toggle on, the input becomes last angle x scale: the aim moves
// with the stick only. Then the function's first 6 bytes (`push r15; push r14; push rsi;
// push rdi`) and on at the 7th. rax, xmm4, xmm5 and the flags are free here (volatile, not
// arguments: the function reads only rcx and rdx before setting them).
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
core::arch::global_asm!(
    ".globl viper_aim_cam_hook",
    ".p2align 4",
    "viper_aim_cam_hook:",
    "mov rax, qword ptr [rip + {calls}]",
    "inc rax",
    "mov qword ptr [rip + {calls}], rax",
    "cmp qword ptr [rip + {on}], 0",
    "je 2f",
    "cmp rcx, qword ptr [rip + {ctl}]",
    "jne 2f",
    "mov rax, qword ptr [rip + {hits}]",
    "inc rax",
    "mov qword ptr [rip + {hits}], rax",
    "mov eax, dword ptr [rcx + 0x1f0]",
    "test eax, 0x7fffffff",
    "jz 4f",
    "mov dword ptr [rip + {last}], eax",
    "mov rax, qword ptr [rip + {kicks}]",
    "inc rax",
    "mov qword ptr [rip + {kicks}], rax",
    "4:",
    // Run 03:00: the side-to-side is the view offset, not the turn. The caller sets
    // [ctl+0x1ca0] = ([ctl+0x388] + [ctl+0x390]) x [ctl+0x38c] (heading) and [ctl+0x1ca4] =
    // ([ctl+0x520] + [ctl+0x528]) x [ctl+0x524] (pitch; [ctl+0x520] x scale is the -0.14 framing).
    // Drop each extra (+0x390, +0x528) when it is under 0.05 rad (a shake; never the framing).
    "mov eax, dword ptr [rcx + 0x390]",
    "and eax, 0x7fffffff",
    "jz 5f",
    "cmp eax, 0x3d4ccccd",
    "jae 5f",
    "mov eax, dword ptr [rcx + 0x390]",
    "mov dword ptr [rip + {shake}], eax",
    "mov rax, qword ptr [rip + {shakes}]",
    "inc rax",
    "mov qword ptr [rip + {shakes}], rax",
    "vmovss xmm4, dword ptr [rcx + 0x388]",
    "vmulss xmm4, xmm4, dword ptr [rcx + 0x38c]",
    "vmovss dword ptr [rcx + 0x1ca0], xmm4",
    "5:",
    "mov eax, dword ptr [rcx + 0x528]",
    "and eax, 0x7fffffff",
    "jz 6f",
    "cmp eax, 0x3d4ccccd",
    "jae 6f",
    "vmovss xmm4, dword ptr [rcx + 0x520]",
    "vmulss xmm4, xmm4, dword ptr [rcx + 0x524]",
    "vmovss dword ptr [rcx + 0x1ca4], xmm4",
    "6:",
    "vmovss xmm4, dword ptr [rcx + 0x48]",
    "vmulss xmm4, xmm4, dword ptr [rcx + 0x4c]",
    "vmovss xmm5, dword ptr [rcx + 0x1e8]",
    "vmulss xmm5, xmm5, dword ptr [rcx + 0x1ec]",
    "vmovss dword ptr [rdx], xmm4",
    "vmovss dword ptr [rdx + 4], xmm5",
    "vmovss dword ptr [rdx + 8], xmm4",
    "vmovss dword ptr [rdx + 12], xmm4",
    "2:",
    "push r15",
    "push r14",
    "push rsi",
    "push rdi",
    "mov rax, qword ptr [rip + {link} + {base}]",
    "add rax, {resume}",
    "jmp rax",
    ".pushsection .drectve,\"yni\"",
    ".ascii \" /EXPORT:viper_aim_cam_hook\"",
    ".popsection",
    calls = sym AIM_CAM_CALLS,
    hits = sym AIM_CAM_HITS,
    kicks = sym AIM_CAM_KICKS,
    last = sym AIM_CAM_LAST,
    shake = sym AIM_CAM_SHAKE,
    shakes = sym AIM_CAM_SHAKES,
    on = sym AIM_ON,
    ctl = sym AIM_CTL,
    link = sym VIPER_LINK,
    base = const viper::__private::rt::layout::link_offsets::GAME_BASE,
    resume = const viper::__private::rt::layout::game::AIM_CAM_UPDATE.rva + viper::__private::rt::layout::game::AIM_CAM_LEN as u32,
);

/// Points perfect aim at the player's current weapons (`on`), or at nothing; on, also empties
/// the player's recoil (between updates).
fn aim_at(g: &Game<'_>, on: bool) {
    AIM_ALL.store(usize::from(on && AIM_ALL_SET.load(Ordering::Relaxed) != 0), Ordering::Relaxed);
    let me = g.player();
    let [r, l] = if on { me.as_ref().ok().and_then(|me| me.hand_weapon_objects().ok()).unwrap_or([0; 2]) } else { [0; 2] };
    AIM_RIGHT.store(r, Ordering::Relaxed);
    AIM_LEFT.store(l, Ordering::Relaxed);
    AIM_ON.store(usize::from(on), Ordering::Relaxed);
    if let (true, Ok(me)) = (on, me) {
        let _ = me.clear_recoil();
    }
}

/// Perfect-aim diagnostics for the aim climb, part 3: hardware watchpoints. The weapon manager's
/// +0x15E0 (x, y, z) is the point the player aims at; its height (+0x15E8) rose 78 -> 177 m while
/// firing with the stick untouched. Debug registers watch writes to +0x15E8 and +0x15E0 on every
/// game thread (re-armed every 40 ticks for new threads); each writing instruction is tallied
/// (`viper::__private::rt::watch`). Every 8 ticks the tallies are logged; each new instruction
/// once with its registers, xmm0-15 (low two floats) and the return addresses on its stack.
/// Run 20:09 ended the memory-scan search (AimCam: never found the camera reliably).
#[derive(Default)]
struct AimWatch {
    ticks: u32,
    armed: usize,
    failed: bool,
    counts: Vec<(u64, u64)>,
    sampled: Vec<u64>,
    lines: u32,
    /// Run 20:59: the writer of wm+0x15E0 is 0x14048bd98 (`vmovaps [rbx+0x15e0], xmm0` from
    /// [r13+0x50], aim data +0x40 start / +0x50 end); run 22:07: the end is written at 0x14048bbfc
    /// from the ray 0x142c2fdd0(ped, &start, &end) computes.
    /// Its direction is the camera's: 0x142c2fdd0 -> 0x14103bc40 ->
    /// 0x140bdfe80 takes forward [frame+0x10] and position [frame+0x30] of 0x1453aaf60(1) = the
    /// camera director (global 0x1499FECE8) +0x180. So: watch the director's forward z (+0x198)
    /// and that of its active camera ([+0x238], frame at +0x20: forward z at +0x38).
    cams: Option<(usize, usize)>,
    /// Run 22:15: the active camera's frame (+0x20 right, +0x30 forward, +0x40 up) is written by
    /// 0x140fbcc20 from its look direction [cam+0x5980] (normalized; position [cam+0x3c80], up
    /// hint [cam+0x4310]). So: watch cam+0x5988 (look z), and compare the camera object's words
    /// with the aim pitch: (camera, pitch at the snapshot in radians, its words).
    snap: Option<(usize, f32, Vec<u32>)>,
    snap_lines: u32,
}

const CAM_WORDS: usize = 0x1800;
const WATCH: bool = false;

const CAM_DIRECTOR: u32 = 0x99F_ECE8;

impl AimWatch {
    /// The watch list: the aim height, then the camera forward z (director, active camera).
    fn points(&self, wm: usize) -> Vec<(usize, u32)> {
        match self.cams {
            Some((dir, 0)) => alloc::vec![(wm + 0x15E8, 4), (dir + 0x198, 4)],
            // Run 01:01: camera words that rise with the pitch in radians (0.2368 -> 0.49 while
            // firing; forward z copies are 0.097 -> 0.35): +0x1438, +0x14c8, +0x2c48, +0x2d44,
            // +0x2de4, +0x2e84.. Watch four of them for their writers.
            // Run 01:06: those are copies of (heading, pitch) pairs. The camera control at
            // cam+0x1250 (fn 0x1408f36c0) keeps its base orientation at +0x10/+0x14 (cam+0x1260/
            // 0x1264) and writes +0x1c30 = base - offsets (0x1408f38c0: heading - [+0x1ca0],
            // pitch - ([+0x1cac] + [+0x1ca4])). Watch the base pitch and the offsets.
            // Run 01:15: the offsets are constant; the base pitch is last frame's output
            // [ctl+0x1c40] (0x1406777cf) plus, in 0x1408f3960, the change of 0x1408f4670 and the
            // delta pair [ctl+0xa70] (heading, pitch; pitch limited by 0x1408f3e50). Watch the
            // delta pair and the base pitch.
            Some((_, cam)) => alloc::vec![(cam + 0x1250 + 0xa70, 4), (cam + 0x1250 + 0xa74, 4), (cam + 0x1264, 4)],
            None => alloc::vec![(wm + 0x15E8, 4)],
        }
    }

    /// The camera director and its active camera (0 if none), or `None`.
    fn find_cams() -> Option<(usize, usize)> {
        use viper::__private::rt::engine::{plausible, rd};
        let ok = |a: usize| plausible(a) && viper::__private::rt::sys::query(a).is_some_and(|r| r.readable() && r.base + r.size >= a + 0x300);
        let dir = unsafe { rd::<usize>(viper::__private::rt::link::game_addr(CAM_DIRECTOR)) };
        if !ok(dir) {
            return None;
        }
        let cam = unsafe { rd::<usize>(dir + 0x238) };
        Some((dir, if ok(cam) { cam } else { 0 }))
    }

    fn off(&mut self) {
        AIM_CTL.store(0, Ordering::Relaxed);
        if self.armed != 0 {
            let n = viper::__private::rt::watch::arm(&[]);
            viper::log!("perfect aim: watchpoints cleared ({n:?} threads)");
        }
        *self = Self::default();
    }

    fn tick(&mut self, g: &Game<'_>) {
        use viper::__private::rt::engine::{plausible, position, rd};
        use viper::__private::rt::watch;
        if self.failed {
            return;
        }
        let Ok(me) = g.player() else { return };
        let Ok((ped, wm)) = me.addresses() else { return };
        if !plausible(ped) || !plausible(wm) {
            return;
        }
        self.ticks += 1;
        if self.ticks < 12 {
            return;
        }
        if self.ticks % 40 == 12 || self.cams.is_none() {
            let now = Self::find_cams();
            if now != self.cams {
                if let Some((dir, cam)) = now {
                    let base = unsafe { (*core::ptr::addr_of!(VIPER_LINK)).game_base } as usize;
                    let vt = |a: usize| if a == 0 { 0 } else { (unsafe { rd::<usize>(a) }).wrapping_sub(base) + 0x1_4000_0000 };
                    let f: [f32; 12] = unsafe { rd(dir + 0x180) };
                    viper::log!(
                        "perfect aim: camera director {dir:#x} (vtable {:#x}), active camera {cam:#x} (vtable {:#x}); director view +0x180: {:.3?}",
                        vt(dir), vt(cam), f
                    );
                }
                self.cams = now;
                self.armed = 0;
            }
            AIM_CTL.store(self.cams.map_or(0, |c| if c.1 == 0 { 0 } else { c.1 + 0x1250 }), Ordering::Relaxed);
        }
        // The fix test (2026-11-29): no watchpoints (WATCH false); the log keeps the values.
        if WATCH && (wm != self.armed || self.ticks % 40 == 0) {
            match watch::arm(&self.points(wm)) {
                Some(n) => {
                    if wm != self.armed {
                        viper::log!("perfect aim: watchpoints on weapon manager {wm:#x} +0x15E8 (aim height), +0x15E0 (aim x): {n} threads");
                    }
                }
                None => {
                    viper::log!("perfect aim: watchpoints: kernel32 functions not found");
                    self.failed = true;
                    return;
                }
            }
            self.armed = wm;
        }
        if self.ticks % 8 != 0 || self.lines >= 500 {
            return;
        }
        let base = unsafe { (*core::ptr::addr_of!(VIPER_LINK)).game_base } as usize;
        let size = unsafe {
            let nt = base + rd::<u32>(base + 0x3C) as usize;
            rd::<u32>(nt + 0x50) as usize
        };
        let reb = |a: u64| -> Option<u64> {
            let a = a as usize;
            (a >= base && a < base + size).then(|| (a - base) as u64 + 0x1_4000_0000)
        };
        let f = |b: u64| f32::from_bits(b as u32);
        let aim: [f32; 3] = unsafe { rd(wm + 0x15E0) };
        let p = unsafe { position(ped) };
        let (dx, dy, dz) = (aim[0] - p.x, aim[1] - p.y, aim[2] - p.z - 0.6);
        let len = viper::__private::rt::math::Vec3::new(dx, dy, dz).length().max(0.001);
        // asin (series), to a tenth of a degree over the range aiming uses.
        let z = dz / len;
        let pitch = (z + z * z * z / 6.0 + 3.0 * z * z * z * z * z / 40.0) * 57.29578;
        // The camera object's words that moved like the pitch (radians, either sign) since the snapshot.
        let rad = pitch / 57.29578;
        // (Only while aiming: the aim point is zero otherwise.)
        if let Some((_, cam)) = self.cams.filter(|c| c.1 != 0 && aim != [0.0; 3]) {
            let ok = viper::__private::rt::sys::query(cam).is_some_and(|r| r.readable() && r.base + r.size >= cam + 4 * CAM_WORDS);
            match &self.snap {
                Some((c, _, _)) if *c != cam || !ok => self.snap = None,
                _ => {}
            }
            if ok {
                match &self.snap {
                    None => self.snap = Some((cam, rad, (0..CAM_WORDS).map(|i| unsafe { rd::<u32>(cam + 4 * i) }).collect())),
                    Some((_, r0, words)) if (rad - r0).abs() > 0.09 && self.snap_lines < 4 => {
                        let dp = rad - r0;
                        let mut hits: Vec<String> = Vec::new();
                        for (i, &w0) in words.iter().enumerate() {
                            let (a, b) = (f32::from_bits(w0), f32::from_bits(unsafe { rd::<u32>(cam + 4 * i) }));
                            if !a.is_finite() || !b.is_finite() || a.abs() > 50.0 || b.abs() > 50.0 {
                                continue;
                            }
                            let d = b - a;
                            if (d - dp).abs() < 0.3 * dp.abs() || (d + dp).abs() < 0.3 * dp.abs() {
                                if hits.len() < 40 {
                                    hits.push(alloc::format!("+{:#x}:{a:.4}>{b:.4}", 4 * i));
                                }
                            }
                        }
                        self.snap_lines += 1;
                        viper::log!(
                            "perfect aim: camera {cam:#x} words that moved like the pitch ({:.3} rad since the snapshot): {}",
                            dp,
                            hits.join(" ")
                        );
                    }
                    _ => {}
                }
            }
        }
        let slots = watch::slots();
        let mut parts: Vec<String> = Vec::new();
        for s in &slots {
            let before = self.counts.iter().find(|c| c.0 == s.rip).map_or(0, |c| c.1);
            if s.count != before {
                let at = reb(s.rip).map_or(alloc::format!("{:#x}(outside)", s.rip), |a| alloc::format!("{a:#x}"));
                parts.push(alloc::format!("{at} dr{:b} +{} ={:.3}", s.which, s.count - before, f(s.value)));
            }
            match self.counts.iter_mut().find(|c| c.0 == s.rip) {
                Some(c) => c.1 = s.count,
                None => self.counts.push((s.rip, s.count)),
            }
            if s.sampled && !self.sampled.contains(&s.rip) && self.lines < 500 {
                self.sampled.push(s.rip);
                const NAMES: [&str; 16] =
                    ["rax", "rcx", "rdx", "rbx", "rsp", "rbp", "rsi", "rdi", "r8", "r9", "r10", "r11", "r12", "r13", "r14", "r15"];
                let regs: Vec<String> = (0..16).map(|k| alloc::format!("{}={:#x}", NAMES[k], s.regs[k])).collect();
                let xmm: Vec<String> =
                    (0..16).map(|k| alloc::format!("x{k}={:.3},{:.3}", f(s.xmm[k]), f(s.xmm[k] >> 32))).collect();
                let ret: Vec<String> =
                    s.stack.iter().enumerate().filter_map(|(k, &w)| reb(w).map(|a| alloc::format!("[rsp+{:#x}]{a:#x}", 8 * k))).collect();
                self.lines += 1;
                viper::log!(
                    "perfect aim: writer {} first hit: {} | {} | stack code addresses: {}",
                    reb(s.rip).map_or(alloc::format!("{:#x}(outside)", s.rip), |a| alloc::format!("{a:#x}")),
                    regs.join(" "),
                    xmm.join(" "),
                    ret.join(" ")
                );
            }
        }
        let ctl = match self.cams {
            Some((_, cam)) if cam != 0 => {
                let v = |o: usize| unsafe { rd::<f32>(cam + 0x1250 + o) };
                alloc::format!(
                    " camera control: heading {:.4} pitch {:.4} | stick +0xa70 {:.5} +0xa74 {:.5} | out {:.4} {:.4} | extra heading +0x50 {:.5} pitch +0x1f0 {:.5}, scale {:.3} {:.3} | stub calls {} mine {} kicks {} last kick {:.5} | view offset heading {:.5} = ({:.5} + shake {:.5}) x {:.3}, pitch {:.5} = ({:.5} + shake {:.5}) x {:.3}; heading shakes {} last {:.5};",
                    v(0x10), v(0x14), v(0xa70), v(0xa74), v(0x1c30), v(0x1c34), v(0x50), v(0x1f0), v(0x4c), v(0x1ec),
                    AIM_CAM_CALLS.load(Ordering::Relaxed), AIM_CAM_HITS.load(Ordering::Relaxed), AIM_CAM_KICKS.load(Ordering::Relaxed),
                    f32::from_bits(AIM_CAM_LAST.load(Ordering::Relaxed)),
                    v(0x1ca0), v(0x388), v(0x390), v(0x38c), v(0x1ca4), v(0x520), v(0x528), v(0x524),
                    AIM_CAM_SHAKES.load(Ordering::Relaxed), f32::from_bits(AIM_CAM_SHAKE.load(Ordering::Relaxed))
                )
            }
            _ => String::new(),
        };
        self.lines += 1;
        viper::log!(
            "perfect aim: aim point {:.2} {:.2} {:.2} (pitch {:.1} deg);{ctl} writes since last: {}{}",
            aim[0],
            aim[1],
            aim[2],
            pitch,
            if parts.is_empty() { "none".into() } else { parts.join(" | ") },
            match watch::overflow() {
                0 => String::new(),
                n => alloc::format!(" (overflow {n})"),
            }
        );
    }
}

/// Perfect-aim diagnostics: every 30 ticks the stubs' recent calls are tallied by (stub, weapon,
/// caller as an exe address); every 600 ticks the tally is logged when it gained a new caller.
#[derive(Default)]
struct AimLog {
    ticks: u32,
    lines: u32,
    seen: Vec<(u8, usize, usize, u32)>,
    logged: usize,
}

impl AimLog {
    fn tick(&mut self) {
        self.ticks = self.ticks.wrapping_add(1);
        if self.ticks % 30 == 0 {
            let base = unsafe { (*core::ptr::addr_of!(VIPER_LINK)).game_base } as usize;
            for (k, ring) in [&AIM_SPREAD_RING, &AIM_RECOVERY_RING, &AIM_MIN_RING, &AIM_MAX_RING].into_iter().enumerate() {
                for i in 0..64 {
                    let w = ring[2 * i].load(Ordering::Relaxed);
                    let r = ring[2 * i + 1].load(Ordering::Relaxed);
                    if r == 0 {
                        continue;
                    }
                    let r = if r >= base { r - base + 0x1_4000_0000 } else { r };
                    let room = self.seen.len() < 64;
                    match self.seen.iter_mut().find(|e| (e.0, e.1, e.2) == (k as u8, w, r)) {
                        Some(e) => e.3 += 1,
                        None if room => self.seen.push((k as u8, w, r, 1)),
                        None => {}
                    }
                }
            }
        }
        if self.ticks % 600 == 0 && self.seen.len() != self.logged && self.lines < 40 {
            self.logged = self.seen.len();
            self.lines += 1;
            self.seen.sort();
            let calls: Vec<String> = self
                .seen
                .iter()
                .map(|&(k, w, r, n)| alloc::format!("{}:{w:#x}<-{r:#x} x{n}", ["spread", "recovery", "min", "max"][k as usize]))
                .collect();
            viper::log!(
                "perfect aim: hands {:#x} / {:#x}; calls spread {} recovery {} min {} max {}; seen {}",
                AIM_RIGHT.load(Ordering::Relaxed),
                AIM_LEFT.load(Ordering::Relaxed),
                AIM_SPREAD_CALLS.load(Ordering::Relaxed),
                AIM_RECOVERY_CALLS.load(Ordering::Relaxed),
                AIM_MIN_CALLS.load(Ordering::Relaxed),
                AIM_MAX_CALLS.load(Ordering::Relaxed),
                calls.join(" ")
            );
        }
    }
}

/// A vehicle asked from the game's cheat that the player is to be seated in (model hash, 0 for
/// none), and how many more ticks to look for it.
static PENDING_MODEL: AtomicU64 = AtomicU64::new(0);
static PENDING_TICKS: AtomicU32 = AtomicU32::new(0);

/// The vehicles the trainer spawned (address and pool slot, see `Vehicle::id`), the last
/// `SPAWNED.len()`. The game treats a vehicle it didn't give the player as someone else's: getting
/// in calls the police, and its anti-theft tracker keeps reporting the player as long as they drive
/// it (the game's tools to turn trackers off come late in the story). While the player is in one of
/// these, and for `WANTED_GUARD_TICKS` after getting out, a
/// wanted level the game raises is cleared.
static SPAWNED: [(AtomicUsize, AtomicU32); 16] = [const { (AtomicUsize::new(0), AtomicU32::new(0)) }; 16];
static SPAWNED_NEXT: AtomicU32 = AtomicU32::new(0);
/// Whether the wanted level is cleared while in a spawned vehicle (off: see `make_owned`).
const SPAWNED_GUARD: bool = false;
/// About 30 seconds of ticks (one a frame or so): the grace after getting out.
const WANTED_GUARD_TICKS: u32 = 600;

/// Flag words of the vehicle object in which the player's own car and a spawned one differed
/// (owner probe, run of 2026-11-26 23:59): at +0xe8 the spawned car had bits 0x01400000 that
/// the player's lacked; at +0xec the player's had bit 0x200 that the spawned one lacked. Set as
/// on the player's own car: the candidates for "the player's vehicle" (no police on getting in).
const OWN_CLEAR_AT: usize = 0xe8;
const OWN_CLEAR_BITS: u32 = 0x0140_0000;
const OWN_SET_AT: usize = 0xec;
const OWN_SET_BITS: u32 = 0x0000_0200;

/// Makes a spawned vehicle's flag words look like the player's own car's (see `OWN_*`).
fn make_owned(car: &viper::Vehicle<'_>) {
    use viper::__private::rt::engine;
    let (ptr, _) = car.id();
    if !car.is_alive() {
        return;
    }
    // SAFETY: a live vehicle; both words lie inside its 256-byte pool slot (`Pool::copy_of`).
    unsafe {
        let (a, b) = (engine::rd::<u32>(ptr + OWN_CLEAR_AT), engine::rd::<u32>(ptr + OWN_SET_AT));
        let (na, nb) = (a & !OWN_CLEAR_BITS, b | OWN_SET_BITS);
        engine::wr::<u32>(ptr + OWN_CLEAR_AT, na);
        engine::wr::<u32>(ptr + OWN_SET_AT, nb);
        viper::log!("spawned vehicle marked as the player's: +0xe8 {a:#010x} -> {na:#010x}, +0xec {b:#010x} -> {nb:#010x}");
    }
}

fn remember_spawned(car: &viper::Vehicle<'_>) {
    make_owned(car);
    let (ptr, slot) = car.id();
    let i = SPAWNED_NEXT.fetch_add(1, Ordering::Relaxed) as usize % SPAWNED.len();
    SPAWNED[i].0.store(ptr, Ordering::Relaxed);
    SPAWNED[i].1.store(slot, Ordering::Relaxed);
}

fn was_spawned(car: &viper::Vehicle<'_>) -> bool {
    let (ptr, slot) = car.id();
    SPAWNED.iter().any(|(p, s)| p.load(Ordering::Relaxed) == ptr && s.load(Ordering::Relaxed) == slot)
}
/// How many ticks (calls of the game's cheat-input handler, about one a frame) to look for it.
const SEAT_WAIT_TICKS: u32 = 600;
/// How far from the player to look for it, in metres.
const SEAT_RADIUS_M: f32 = 40.0;
/// How far in front of the player a spawned vehicle is put, and how far above the ground.
const PLACE_AHEAD_M: f32 = 5.0;
const PLACE_ABOVE_GROUND_M: f32 = 0.3;

/// Puts `car` `PLACE_AHEAD_M` in front of the player, just above the ground there, facing the
/// player's heading. Whether it was placed.
fn place_in_front(me: &viper::Player<'_>, car: &viper::Vehicle<'_>) -> bool {
    let (Ok(at), Ok(heading)) = (me.ahead(PLACE_AHEAD_M), me.heading()) else {
        return false;
    };
    // The ground below a point a little above the player's height there (a slope or a kerb).
    let probe = viper::__private::rt::math::Vec3::new(at.x, at.y, at.z + 3.0);
    let z = viper::__private::rt::engine::ground_z(probe).unwrap_or(at.z);
    let to = viper::__private::rt::math::Vec3::new(at.x, at.y, z + PLACE_ABOVE_GROUND_M);
    let ok = car.teleport(to).is_ok() && car.set_heading(heading).is_ok();
    if ok {
        viper::log!("spawned vehicle put in front of the player at ({:.1}, {:.1}, {:.1})", to.x, to.y, to.z);
    }
    ok
}

// Menu pages, and the rows of the fixed pages.
const MAIN: u32 = 0;
const SPAWN: u32 = 1;
const PLAYER: u32 = 2;
const VEHICLE: u32 = 3;
const WEAPONS: u32 = 4;
const WORLD: u32 = 5;
const WEATHER: u32 = 6;
const MAIN_WEAPONS: usize = 3;
const MAIN_WORLD: usize = 4;
const WORLD_TELEPORT: usize = 0;
/// World rows 1..=4: these times of day.
const TIMES: [(&str, u32); 4] = [("Morning", 8), ("Noon", 12), ("Evening", 19), ("Night", 0)];
const WORLD_FREEZE: usize = 5;
const WORLD_WEATHER: usize = 6;
const WORLD_SLOW: usize = 7;
const WORLD_CLEAR: usize = 8;
const WORLD_MENU_SLOW: usize = 9;
/// The time scale while the menu is open (the game's lowest): the world all but stands still.
const MENU_SLOW: f32 = 0.05;
/// The slow-motion scale.
const SLOW: f32 = 0.3;
/// The radius "Clear area" clears, in metres.
const CLEAR_RADIUS: f32 = 60.0;
/// Rounds given with a weapon from the menu.
const MENU_AMMO: u32 = 250;
const MAIN_SPAWN: usize = 0;
const MAIN_PLAYER: usize = 1;
const MAIN_VEHICLE: usize = 2;
const VEHICLE_REPAIR: usize = 0;
const VEHICLE_FLIP: usize = 1;
const VEHICLE_BOOST: usize = 2;
const VEHICLE_INVINCIBLE: usize = 3;
/// The speed "Boost" sends the vehicle forward at, in m/s (about 180 km/h).
const BOOST_SPEED: f32 = 50.0;
const PLAYER_HEAL: usize = 0;
const PLAYER_INVINCIBLE: usize = 1;
const PLAYER_AMMO: usize = 2;
const PLAYER_PERFECT_AIM: usize = 3;
const PLAYER_STAMINA: usize = 4;
const PLAYER_RUN: usize = 5;
const PLAYER_WEAPONS: usize = 6;
const PLAYER_NEVER_WANTED: usize = 7;
/// The sprint multiplier of "Fast run".
const FAST_RUN: f32 = 1.5;

/// The spawn page's categories and the picks each shows: (the name the game shows, matched with
/// `catalog::search`, exact name or name start first, a name the game doesn't have left out and
/// logged once; the real brand; the real model). Names from the game's own list ("catalog
/// vehicles:" in viper.log, 323 named vehicles); real bases from GTABase's GTA 6 vehicle pages
/// ("Based on"), 2026-11-27; "" where none is known. A row reads "Brand - Model - game name"
/// (the user's layout, e.g. "Porsche - 911 Turbo S - Comet S2"); rows are in alphabetical order
/// ([`TrainerMenu::category`]). Categories with no vehicle the game has are not shown.
const SPAWN_CATEGORIES: &[(&str, &[(&str, &str, &str)])] = &[
    ("Super & sports", &[
        ("Zorrusso", "Italdesign", "Zerouno"),
        ("Thrax", "Bugatti", "Divo"),
        ("Emerus", "McLaren", "Senna"),
        ("Tempesta", "Lamborghini", "Huracan"),
        ("Furia", "Pininfarina", "Battista"),
        ("Itali RSX", "Ferrari", "SF90 Stradale"),
        ("'96 Infernus", "Lamborghini", "Diablo"),
        ("'95 Cheetah", "Ferrari", "Testarossa"),
        ("Vitello", "Lamborghini", "Aventador"),
        ("Jugular", "Jaguar", "XE SV Project 8"),
        ("Banshee", "Dodge", "Viper"),
        ("Comet S2", "Porsche", "911 Turbo S"),
        ("'88 Comet", "Porsche", "930 RWB"),
        ("Carbonizzare", "Ferrari", "458 Italia"),
        ("Neon", "Porsche", "Taycan"),
        ("Raiden", "Tesla", "Model S"),
        ("Coquette D10", "Chevrolet", "Corvette C8"),
        ("'90 Elegy", "Nissan", "Skyline GT-R"),
        ("Schafter V12", "Brabus", "E V12"),
        ("Sultan", "Lexus", "IS"),
        ("8F Drafter", "Audi", "RS5 Coupe"),
        ("Fathom FR36", "Infiniti", "G35"),
    ]),
    ("Muscle & classics", &[
        ("Gauntlet Hellfire", "Dodge", "Challenger Demon"),
        ("'69 Gauntlet Custom", "Dodge", "Challenger 1969"),
        ("Dominator GT", "Ford", "Mustang GT Convertible"),
        ("Dominator ASP", "Ford", "Mustang SVT Cobra R"),
        ("'65 Dominator", "Ford", "Mustang 1965"),
        ("'82 Ruiner", "Pontiac", "Trans Am"),
        ("'77 Phoenix", "Pontiac", "Firebird"),
        ("'68 Stallion", "Oldsmobile", "Cutlass"),
        ("'64 Mamba GT", "Shelby", "Daytona Coupe"),
        ("'64 Coquette", "Chevrolet", "Corvette C2"),
        ("Vigero ZX Convertible", "Chevrolet", "Camaro"),
        ("'19 Buffalo", "Dodge", "Charger"),
        ("'72 Picador", "Chevrolet", "El Camino"),
        ("'56 Slamvan", "Ford", "F-100 rat rod"),
    ]),
    ("Off-road & SUVs", &[
        ("Sandking XL", "", ""),
        ("Sandking XT", "", ""),
        ("Kamacho", "Jeep", "Crew Chief 715"),
        ("Caracara 4x4", "", ""),
        ("Mesa", "Jeep", "Wrangler"),
        ("'84 Rebel", "", ""),
        ("'92 Patriot", "Hummer", "H1"),
        ("Wastelander", "", "Mongo truck"),
        ("'67 Dominator Buggy", "Ford", "Mustang 1967 lifted"),
        ("Toros", "Lamborghini", "Urus"),
        ("Rebla GTS", "BMW", "X5"),
        ("Dubsta", "Mercedes", "G-Class"),
        ("Granger 3600LX", "Chevrolet", "Suburban"),
        ("Baller ST-D", "Land Rover", "Range Rover"),
    ]),
    ("Motorcycles", &[
        ("Carbon RS", "Ducati", "1199 Panigale"),
        ("SFB 1000", "Suzuki", "GSX-R1000"),
        ("FCR 1000", "BMW", "R100"),
        ("Alvino", "Ducati", "Panigale V2"),
        ("Lectro", "Ducati", "Streetfighter"),
        ("Esskey", "Ducati", "Scrambler"),
        ("Avarus", "", "Custom chopper"),
        ("Nightblade", "Harley-Davidson", "Night Rod"),
        ("Zombie Bobber", "Harley-Davidson", "Fat Bob"),
        ("Sovereign 107", "Harley-Davidson", "Road King"),
        ("Double-T", "Honda", "CBR"),
        ("Manchez", "KTM", "500"),
        ("Sanchez", "Yamaha", "YZ450F"),
        ("'72 Enduro", "Honda", "XL350"),
        ("Street Blazer", "Yamaha", "YFZ450 quad"),
        ("BMX", "", "BMX bicycle"),
    ]),
    ("Trucks & vans", &[
        ("'81 Phantom Custom", "GMC", "General semi"),
        ("Hauler", "Kenworth", "semi"),
        ("Packer", "International", "9200"),
        ("Mule", "Mitsubishi", "Fuso Canter"),
        ("'97 Benson", "International", "4700 box truck"),
        ("Boxville", "GMC", "step van"),
        ("'98 Burrito", "Chevrolet", "Express 1998"),
        ("Rumpo", "Ford", "E-Series"),
        ("Speedo", "Chevrolet", "Express"),
        ("Taco Van", "", ""),
        ("Dump", "Caterpillar", "789C mining truck"),
        ("'99 Stockade", "International", "4700 armored"),
        ("Bulldozer", "Caterpillar", "963D"),
        ("Rubble", "Peterbilt", "359 dump"),
    ]),
    ("Emergency", &[
        ("Police Riot", "Lenco", "BEAR"),
        ("Stanier G2", "Ford", "Crown Victoria police"),
        ("Interstate Ambulance", "Chevrolet", "Express ambulance"),
        ("Declasse Ambulance", "", "Ambulance"),
        ("Pumper", "Pierce", "Arrow XT fire truck"),
    ]),
    ("Military", &[("Rhino Tank", "General Dynamics", "M1 Abrams"), ("APC", "", ""), ("Brigade", "", ""), ("Ridgway", "", "")]),
    ("Planes", &[
        ("P-996 LAZER", "Lockheed", "F-16"),
        ("Shamal", "Learjet", "45"),
        ("Nimbus", "Cessna", "Citation X"),
        ("Streamer 216-C", "de Havilland", "Twin Otter"),
        ("Mammatus", "Cessna", "172"),
        ("Dodo", "de Havilland", "Beaver seaplane"),
        ("Duster", "Stearman", "crop duster"),
        ("Mallard", "Extra", "300 stunt plane"),
    ]),
    ("Helicopters", &[
        ("Buzzard", "MD", "AH-6 Little Bird"),
        ("Valkyrie", "Bell", "UH-1Y Venom"),
        ("Cargobob", "Sikorsky", "CH-53K"),
        ("SuperVolito", "Eurocopter", "EC145"),
        ("Swift", "AgustaWestland", "AW109"),
        ("Volatus", "Airbus", "H160"),
        ("Maverick", "Bell", "206L"),
        ("Police Maverick", "Eurocopter", "AS350 police"),
        ("Sea Sparrow", "Sikorsky", "S-300"),
    ]),
    ("Boats", &[
        ("Speeder 700 GT", "Frauscher", "1017 GT"),
        ("Squalo", "Chris-Craft", "Stinger"),
        ("Lure Predator L35P", "Contender", "25T"),
        ("Lure Predator L20S", "", ""),
        ("Sea Enchantress", "Crusader", "34 GFY"),
        ("Marquis", "", "Sailing yacht"),
        ("Bombora S23 CCS", "Contender", "25 Bay"),
        ("Seashark", "Sea-Doo", "Spark"),
        ("Airboat 09", "Diamondback", "airboat"),
        ("Swamp Blaster", "", "Swamp buggy"),
        ("Seacab", "", "Water taxi"),
        ("Pontoon", "", "Pontoon boat"),
        ("Flatdeck", "", "Barge"),
        ("Kayak", "", "Kayak"),
    ]),
    ("Odd ones", &[
        ("Wheelchair", "", "Wheelchair"),
        ("Inflatable Flamingo", "", "Pool flamingo"),
        ("Kit Car", "Kellison", "J4"),
        ("Boomazoom", "", "Mobility scooter"),
        ("FAN-E", "", "Rental e-scooter"),
        ("Caddy", "", "Golf cart"),
        ("Airtug", "Clark", "CT30 tug"),
        ("Lifta", "Yale", "forklift"),
    ]),
];

/// A vehicle row's text: "Brand - Model - game name" (the parts known, the game's name without
/// its make), the game's label when nothing real is known.
fn vehicle_row(v: &VehicleModel, brand: &str, model: &str) -> String {
    let game = if v.name.is_empty() { v.label() } else { v.name.clone() };
    match (brand.is_empty(), model.is_empty()) {
        (true, true) => game,
        (true, false) => alloc::format!("{model} - {game}"),
        (false, true) => alloc::format!("{brand} - {game}"),
        (false, false) => alloc::format!("{brand} - {model} - {game}"),
    }
}

/// The weapons page's categories and their picks, best first: (the exact name the game shows,
/// case ignored; what it is). Classes and the real guns behind the names from GTABase's GTA 6
/// weapons database (checked against Gun Digest), 2026-11-27; every name is from the game's own
/// list ("catalog weapons:" in viper.log). A row shows what it is on the left and the game's
/// name on the right. Weapons in no category are on the "Other" page, so none is hidden.
const WEAPON_CATEGORIES: &[(&str, &[(&str, &str)])] = &[
    ("Assault rifles", &[
        ("Duke 556", "M4A1 carbine"),
        ("Kozlov KZ-59", "AKM"),
        ("Vom Feuer VF-G1", "HK433"),
        ("AdB FRA", "FN FAL battle rifle"),
        ("Hillinger Heathen", "Springfield Hellion bullpup"),
        ("Kozlov Hind", "Micro Draco AK pistol"),
        ("Assault Rifle", "Assault rifle"),
    ]),
    ("Machine guns", &[("AdB M350", "FN Minimi"), ("Goodwin LMG 6", "Light machine gun")]),
    ("SMGs", &[
        ("Vom Feuer VF5", "MP5A3"),
        ("AdB PD-90", "FN P90"),
        ("Deever Tech DSG", "B&T MP9"),
        ("Schlamm DW-9", "B&T APC9K"),
        ("BZI Vatra", "Uzi"),
        ("Vom Feuer VF5C", "MP5 pistol (AP5-M)"),
        ("Wortham W-10", "MAC-11"),
        ("Zhang Wu Type 9", "TEC-9"),
    ]),
    ("Shotguns", &[
        ("Kozlov KVGA-12", "Saiga 12 auto shotgun"),
        ("Girardi Super400", "Benelli M4 auto shotgun"),
        ("Goodwin Comshot 12", "SPAS-12 combat shotgun"),
        ("Girardi AZ1200", "Beretta A391 auto shotgun"),
        ("Fortune & Son Moreland 850", "Remington 870 pump"),
        ("Fortune & Son Gorse 425", "Remington 870 short pump"),
        ("Mason & Keen Longshot", "Beretta DT11 over/under"),
        ("Mason & Keen Shortstraw", "Sawed-off over/under"),
        ("Shrewsbury Drifter", "Double-barrel shotgun"),
        ("Shrewsbury Hobo", "Sawed-off double-barrel"),
        ("Girardi Verro", "Short auto shotgun"),
        ("Shotgun", "Shotgun"),
    ]),
    ("Sniper rifles", &[
        ("Fairview FF-50", ".50 cal anti-materiel rifle"),
        ("Fairview FF-SR", "Remington MSR sniper"),
        ("Shrewsbury SMS-01", "Remington 700 AICS sniper"),
        ("Shrewsbury SM-69", "Remington 700 PSS sniper"),
        ("Fortune & Son Laird 350", "Remington 700 hunting rifle"),
        ("Wortham W-22", "Ruger 10/22 .22 rifle"),
    ]),
    ("Marksman rifles", &[
        ("Hillinger M306 TMR", "M14 EBR"),
        ("Hillinger M306", "M14 / M1A"),
        ("Wortham W-14", "Ruger Mini-14"),
        ("Hawk & Little Mediator", "Ruger PC Carbine 9mm"),
    ]),
    ("Launchers", &[
        ("Hauners H-AT", "Anti-tank rocket launcher"),
        ("Deever Tech GLR40", "Milkor MGL grenade launcher"),
        ("Hillinger Boomer", "M79 grenade launcher"),
    ]),
    ("Pistols", &[
        ("Fairview Kalinga .50", ".50 cal hand cannon"),
        ("Klose K17 MCD", "Glock 17, full-auto"),
        ("Girardi ES18", "Beretta 93R, burst"),
        ("Klose K17", "Glock 17"),
        ("Girardi ES9", "Beretta 92FS"),
        ("Schlamm DRX", "S&W M&P 2.0"),
        ("Duke 1922", "M1911 .45"),
        ("Scorpio Nipper .38", "Compact .380"),
        ("Pistol", "Pistol"),
    ]),
    ("Revolvers", &[
        ("Scorpio Akulus", "Taurus Raging Hunter"),
        ("Hawk & Little Morgan", "S&W 629 .44 Magnum"),
        ("Duke Mustang .357", "Colt Python .357"),
        ("Hawk & Little .38", "S&W Model 10 .38"),
        ("Wortham WCR1", "S&W 642 snub-nose"),
    ]),
    ("Thrown", &[
        ("Sticky Bomb", "C-4 sticky bomb"),
        ("Frag Grenade", "M61 frag grenade"),
        ("Molotov", "Molotov cocktail"),
        ("Flash Grenade", "Flashbang"),
        ("Gas Can", "Jerry can"),
    ]),
    ("Melee & tools", &[
        ("Machete", "Machete"),
        ("Combat Knife", "Combat knife"),
        ("Baseball Bat", "Baseball bat"),
        ("Aluminum Bat", "Aluminum bat"),
        ("Sledgehammer", "Sledgehammer"),
        ("Crowbar", "Crowbar"),
        ("Brass Knuckles", "Brass knuckles"),
        ("Switchblade", "Switchblade"),
        ("Coil Shocker", "Taser"),
        ("Baton", "Police baton"),
        ("Golf Club", "Golf club"),
        ("Pool Cue", "Pool cue"),
    ]),
];

/// The pages added for the shorter lists.
const SPAWN_CATS: u32 = 7;
const CATEGORY: u32 = 8;
const WEAPONS_ALL: u32 = 9;
const WEAPON_CAT: u32 = 10;

/// The trainer menu: a vehicle picker and the player's abilities.
#[derive(Default)]
struct TrainerMenu {
    /// The vehicles on the open category page, in row order.
    cat_listed: Vec<Model>,
    /// Every weapon the player can take, for the "All weapons" page.
    all_weapons: Vec<Weapon>,
    /// Picks the game turned out not to have were logged.
    told_missing: bool,
    /// The weapons the game has were logged.
    told_weapons: bool,
    /// Every vehicle model, read when the picker first opens.
    vehicles: Vec<VehicleModel>,
    /// The models on the picker page, in row order.
    listed: Vec<Model>,
    /// The categories on the weapons page (those with a weapon the player can take), in row
    /// order, each with its weapons; "Other" last if any weapon is in no category.
    weapon_cats: Vec<(&'static str, Vec<(WeaponModel, &'static str)>)>,
    /// The weapons on the open weapon category page, in row order.
    weapons: Vec<Weapon>,
    /// The spawn categories shown (those with a vehicle), in row order.
    shown_cats: Vec<&'static str>,
    /// "Weapons anywhere": switch the player's weapons back on whenever the game turns them off.
    weapons_anywhere: bool,
    /// How often the game had turned them off (logged at the first few).
    weapons_reenabled: u32,
    /// The vehicle the player was in at the last tick (`Vehicle::id`).
    last_vehicle: Option<(usize, u32)>,
    /// Ticks left in which a wanted level is cleared (in a spawned vehicle, and the grace after).
    guard_left: u32,
    /// Whether the player is in a vehicle the trainer spawned.
    in_spawned: bool,
    /// "Never wanted" (Player page) is on.
    never_wanted: bool,
    /// "Perfect aim" (Player page) is on.
    perfect_aim: bool,
    /// Perfect-aim diagnostics.
    aim_log: AimLog,
    /// Perfect-aim diagnostics: the camera search.
    aim_watch: AimWatch,
    /// "Slow time in menu" (World page); on by default (see `Default`).
    menu_slow: bool,
    /// Time is slowed now because the menu is open.
    menu_slowed: bool,
    /// The World page's "Slow motion" is on.
    slow_on: bool,
    /// Wanted levels cleared by the guard so far.
    wanted_cleared: u32,
    /// The weather types on the weather page after "Natural", in row order.
    weathers: Vec<u32>,
}

/// Logs `msg` and shows it on screen.
fn say(g: &Game<'_>, msg: &str) {
    viper::log!("{msg}");
    let _ = g.notify(msg);
}

impl TrainerMenu {
    /// The picks of spawn category `name` the game has, in the list's order, each model once:
    /// for each name the first match that is the exact name or starts with it.
    /// In alphabetical order of their rows ([`vehicle_row`]), so a brand's vehicles stand together.
    fn category(&self, name: &str) -> Vec<(VehicleModel, String)> {
        let Some((_, picks)) = SPAWN_CATEGORIES.iter().find(|(n, _)| *n == name) else {
            return Vec::new();
        };
        let mut out: Vec<(VehicleModel, String)> = Vec::new();
        for &(pick, brand, model) in picks.iter() {
            if let Some(v) = Self::find(&self.vehicles, pick) {
                if !out.iter().any(|(o, _)| o.model == v.model) {
                    out.push((v.clone(), vehicle_row(v, brand, model)));
                }
            }
        }
        out.sort_by_key(|(_, row)| row.to_lowercase());
        out
    }

    /// The best match for `pick`: the exact name, or a name starting with it (not the looser word
    /// or hash matches of `catalog::search`, so a name the game lacks finds nothing).
    fn find<'a>(vehicles: &'a [VehicleModel], pick: &str) -> Option<&'a VehicleModel> {
        let p = pick.to_lowercase();
        catalog::search(vehicles, pick)
            .into_iter()
            .find(|v| {
                let name = v.name.to_lowercase();
                name == p || name.starts_with(&p) || v.label().to_lowercase().starts_with(&p)
            })
    }

    /// Logs, once, the picks the game has no vehicle for.
    fn log_missing(&mut self) {
        if self.told_missing {
            return;
        }
        self.told_missing = true;
        let missing: Vec<&str> = SPAWN_CATEGORIES
            .iter()
            .flat_map(|(_, picks)| picks.iter().map(|&(p, _, _)| p))
            .filter(|p| Self::find(&self.vehicles, p).is_none())
            .collect();
        if !missing.is_empty() {
            viper::log!("spawn page: no vehicle named {missing:?} (left out)");
        }
        // Every vehicle the game names, once, to choose the picks from (in lines of 12).
        let names: Vec<String> = self.vehicles.iter().filter(|v| !v.name.is_empty()).map(|v| v.label()).collect();
        viper::log!("catalog: {} named vehicles:", names.len());
        for chunk in names.chunks(12) {
            viper::log!("catalog vehicles: {}", chunk.join(" | "));
        }
    }

    /// Fills the picker with the vehicles matching `query`.
    fn list(&mut self, query: &str) -> Vec<Row> {
        let found = catalog::search(&self.vehicles, query);
        self.listed = found.iter().map(|v| v.model).collect();
        found
            .into_iter()
            .map(|v| {
                let name = if v.name.is_empty() { v.label() } else { v.name.clone() };
                Row::action(name).detail(v.make.clone())
            })
            .collect()
    }

    /// The player page, showing what is on now.
    fn player_page(&self, g: &Game<'_>) -> Result<Page> {
        let me = g.player()?;
        Ok(Page::new(
            PLAYER,
            "Player",
            alloc::vec![
                Row::action("Heal").description("Full health; gets you up if you're down."),
                Row::toggle("Invincible", me.is_invincible()?).description("You take no damage from anything."),
                Row::toggle("Infinite ammo", me.has_infinite_ammo()).description("No reloading, and ammo never runs out."),
                Row::toggle("Perfect aim", self.perfect_aim)
                    .description("No spread or bloom: the reticle stays at its smallest and every shot lands dead centre."),
                Row::toggle("Infinite stamina", me.has_infinite_stamina()?).description("Sprint and swim without tiring."),
                Row::toggle("Fast run", me.run_speed() > 1.0).description("Sprint half again as fast."),
                Row::toggle("Weapons anywhere", self.weapons_anywhere)
                    .description("Switches your weapons back on wherever the game turns them off (at home, for instance)."),
                Row::toggle("Never wanted", self.never_wanted)
                    .description("No wanted level at all: stars are cleared and the police ignore your crimes."),
            ],
        ))
    }
}

/// Runs `f` on the vehicle the player is in.
fn with_vehicle<T>(g: &Game<'_>, f: impl FnOnce(&viper::Vehicle<'_>) -> Result<T>) -> Result<T> {
    let me = g.player()?;
    let v = me.vehicle()?.ok_or(Error::Refused("you're not in a vehicle"))?;
    f(&v)
}

impl TrainerMenu {
    /// The vehicle page, showing what is on now.
    fn vehicle_page(g: &Game<'_>) -> Page {
        let invincible = with_vehicle(g, |v| v.is_invincible()).unwrap_or(false);
        Page::new(
            VEHICLE,
            "Vehicle",
            alloc::vec![
                Row::action("Repair & clean").description("Fixes the vehicle you're in."),
                Row::action("Flip upright").description("Puts it back on its wheels."),
                Row::action("Boost").description("Shoots it forward."),
                Row::toggle("Invincible vehicle", invincible).description("The vehicle you're in takes no damage."),
            ],
        )
    }
}

impl TrainerMenu {
    /// The world page, showing what is on now.
    fn world_page(&self, g: &Game<'_>) -> Page {
        let (h, m) = g.clock();
        let mut rows = alloc::vec![Row::action("Teleport to waypoint").description("Takes you to the waypoint on your map.")];
        for (name, hour) in TIMES {
            rows.push(Row::action(name).detail(alloc::format!("{hour}:00")));
        }
        rows.push(Row::toggle("Freeze time", g.is_clock_frozen()).description(alloc::format!("Now {h}:{m:02}.")));
        rows.push(Row::submenu("Weather"));
        rows.push(Row::toggle("Slow motion", g.slow_motion().is_some()));
        rows.push(Row::action("Clear area").description("Removes the traffic and people around you."));
        rows.push(
            Row::toggle("Slow time in menu", self.menu_slow)
                .description("The world all but stands still while this menu is open (no grey screen)."),
        );
        Page::new(WORLD, "World", rows)
    }
}

impl MenuHandler for TrainerMenu {
    fn open(&mut self, g: &Game<'_>) -> Result<Page> {
        // The vehicle catalog is logged the first time the menu opens, so any run that opens the
        // menu has it (before, only opening the spawn page wrote it).
        if self.vehicles.is_empty() {
            self.vehicles = g.vehicle_models();
        }
        self.log_missing();
        Ok(Page::new(
            MAIN,
            "GTA VI Trainer",
            alloc::vec![
                Row::submenu("Spawn vehicle").description("Pick a vehicle to spawn next to you."),
                Row::submenu("Player").description("Health, invincibility, ammo, stamina, speed."),
                Row::submenu("Vehicle").description("Repair, flip, boost, invincibility."),
                Row::submenu("Weapons").description("Pick a weapon to carry."),
                Row::submenu("World").description("Waypoint teleport, time, weather, slow motion."),
            ],
        ))
    }

    fn event(&mut self, g: &Game<'_>, menu: &mut Menu, event: Event) -> Result<()> {
        let on_off = |on: bool| if on { "on" } else { "off" };
        match event {
            Event::Selected { page: MAIN, row: MAIN_SPAWN } => {
                if self.vehicles.is_empty() {
                    self.vehicles = g.vehicle_models();
                }
                self.log_missing();
                self.shown_cats = SPAWN_CATEGORIES
                    .iter()
                    .map(|(name, _)| *name)
                    .filter(|name| !self.category(name).is_empty())
                    .collect();
                let mut rows: Vec<Row> = self
                    .shown_cats
                    .iter()
                    .map(|name| Row::submenu(*name).detail(alloc::format!("{}", self.category(name).len())))
                    .collect();
                rows.push(Row::submenu("All vehicles").description("Every vehicle in the game, with a search field."));
                menu.push(Page::new(SPAWN_CATS, "Spawn vehicle", rows));
            }
            Event::Selected { page: SPAWN_CATS, row } if row < self.shown_cats.len() => {
                let name = self.shown_cats[row];
                let found = self.category(name);
                self.cat_listed = found.iter().map(|(v, _)| v.model).collect();
                // "Brand - Model - game name", alphabetical (`category`).
                let rows = found.iter().map(|(_, row)| Row::action(row.clone())).collect();
                menu.push(Page::new(CATEGORY, name, rows));
            }
            Event::Selected { page: SPAWN_CATS, .. } => {
                let rows = self.list("");
                menu.push(Page::new(SPAWN, "All vehicles", rows).with_search());
            }
            Event::Selected { page: CATEGORY, row } => {
                if let Some(&model) = self.cat_listed.get(row) {
                    spawn(g, model)?;
                }
            }
            Event::Selected { page: MAIN, row: MAIN_PLAYER } => menu.push(self.player_page(g)?),
            Event::Selected { page: MAIN, row: MAIN_VEHICLE } => menu.push(Self::vehicle_page(g)),
            Event::Selected { page: MAIN, row: MAIN_WEAPONS } => {
                let me = g.player()?;
                let available: Vec<WeaponModel> = g
                    .weapons()
                    .into_iter()
                    .filter(|w| me.can_take_weapon(w.weapon).unwrap_or(false) || me.has_weapon(w.weapon).unwrap_or(false))
                    .collect();
                self.all_weapons = available.iter().map(|w| w.weapon).collect();
                // Each category's picks the game has, in the list's order; a weapon goes in the
                // first category that names it.
                let mut placed: Vec<Weapon> = Vec::new();
                let mut missing: Vec<&str> = Vec::new();
                self.weapon_cats.clear();
                for &(cat, names) in WEAPON_CATEGORIES {
                    let mut picks: Vec<(WeaponModel, &'static str)> = Vec::new();
                    for &(name, what) in names {
                        let n = name.to_lowercase();
                        match available.iter().find(|w| w.name.to_lowercase() == n && !placed.contains(&w.weapon)) {
                            Some(w) => {
                                placed.push(w.weapon);
                                picks.push((w.clone(), what));
                            }
                            None => missing.push(name),
                        }
                    }
                    if !picks.is_empty() {
                        // Alphabetical by what each row shows.
                        picks.sort_by_key(|(w, what)| if what.is_empty() { w.label() } else { String::from(*what) }.to_lowercase());
                        self.weapon_cats.push((cat, picks));
                    }
                }
                let mut other: Vec<(WeaponModel, &'static str)> =
                    available.iter().filter(|w| !placed.contains(&w.weapon)).map(|w| (w.clone(), "")).collect();
                other.sort_by_key(|(w, _)| w.label().to_lowercase());
                if !other.is_empty() {
                    self.weapon_cats.push(("Other", other));
                }
                if !missing.is_empty() {
                    viper::log!("weapons page: no weapon named {missing:?} (left out)");
                }
                if !self.told_weapons {
                    self.told_weapons = true;
                    let names: Vec<String> = available.iter().map(|w| alloc::format!("{} ({})", w.label(), w.group)).collect();
                    for chunk in names.chunks(12) {
                        viper::log!("catalog weapons: {}", chunk.join(" | "));
                    }
                }
                let mut rows: Vec<Row> = self
                    .weapon_cats
                    .iter()
                    .map(|(cat, picks)| Row::submenu(*cat).detail(alloc::format!("{}", picks.len())))
                    .collect();
                rows.push(Row::submenu("All weapons").description("Every weapon you can carry."));
                menu.push(Page::new(WEAPONS, "Weapons", rows));
            }
            Event::Selected { page: WEAPONS, row } if row < self.weapon_cats.len() => {
                let (cat, picks) = &self.weapon_cats[row];
                self.weapons = picks.iter().map(|(w, _)| w.weapon).collect();
                // What it is on the left, the game's name on the right (as the vehicle pages show
                // a model and its make); a weapon of no category shows its game name alone.
                let rows = picks
                    .iter()
                    .map(|(w, what)| if what.is_empty() { Row::action(w.label()) } else { Row::action(*what).detail(w.label()) })
                    .collect();
                menu.push(Page::new(WEAPON_CAT, *cat, rows));
            }
            Event::Selected { page: MAIN, row: MAIN_WORLD } => menu.push(self.world_page(g)),
            Event::Selected { page: WORLD, row: WORLD_TELEPORT } => {
                g.player()?.teleport_to_waypoint()?;
                say(g, "Teleporting to the waypoint");
            }
            Event::Selected { page: WORLD, row } if (1..=TIMES.len()).contains(&row) => {
                let (name, hour) = TIMES[row - 1];
                g.set_clock(hour, 0)?;
                say(g, &alloc::format!("{name} ({hour}:00)"));
            }
            Event::Toggled { page: WORLD, row: WORLD_FREEZE, on } => {
                g.freeze_clock(on);
                say(g, &alloc::format!("Freeze time: {}", on_off(on)));
            }
            Event::Toggled { page: WORLD, row: WORLD_MENU_SLOW, on } => {
                self.menu_slow = on;
                say(g, &alloc::format!("Slow time in menu: {}", on_off(on)));
            }
            Event::Toggled { page: WORLD, row: WORLD_SLOW, on } => {
                self.slow_on = on;
                g.set_slow_motion(on.then_some(SLOW))?;
                say(g, &alloc::format!("Slow motion: {}", on_off(on)));
            }
            Event::Selected { page: WORLD, row: WORLD_CLEAR } => {
                let (vehicles, people) = g.clear_area(CLEAR_RADIUS)?;
                say(g, &alloc::format!("Cleared {vehicles} vehicles and {people} people"));
            }
            Event::Selected { page: WORLD, row: WORLD_WEATHER } => {
                let types = g.weather_types();
                let held = g.held_weather();
                self.weathers = types.iter().map(|&(h, _)| h).collect();
                let mut rows = alloc::vec![Row::action("Natural").description("The weather changes by itself.")];
                rows.extend(types.iter().map(|&(h, name)| {
                    let label = if name.is_empty() { alloc::format!("{h:#010x}") } else { name.into() };
                    Row::action(label).detail(if held == Some(h) { "current" } else { "" })
                }));
                menu.push(Page::new(WEATHER, "Weather", rows));
            }
            Event::Selected { page: WEATHER, row: 0 } => {
                g.clear_weather();
                say(g, "Weather: natural");
            }
            Event::Selected { page: WEATHER, row } => {
                if let Some(&h) = self.weathers.get(row - 1) {
                    g.set_weather(h)?;
                    let name = menu.page().and_then(|p| p.rows.get(row)).map(|r| r.label.clone()).unwrap_or_default();
                    say(g, &alloc::format!("Weather: {name}"));
                }
            }
            Event::Selected { page: WEAPONS, .. } => {
                let mut all: Vec<WeaponModel> = g.weapons().into_iter().filter(|w| self.all_weapons.contains(&w.weapon)).collect();
                all.sort_by_key(|w| w.label().to_lowercase());
                self.all_weapons = all.iter().map(|w| w.weapon).collect();
                let rows = all.iter().map(|w| Row::action(w.label()).detail(w.group.clone())).collect();
                menu.push(Page::new(WEAPONS_ALL, "All weapons", rows));
            }
            Event::Selected { page: WEAPONS_ALL, row } => {
                if let Some(&w) = self.all_weapons.get(row) {
                    g.player()?.give_weapon(w, MENU_AMMO)?;
                    let name = menu.page().and_then(|p| p.rows.get(row)).map(|r| r.label.clone()).unwrap_or_default();
                    say(g, &alloc::format!("{name}: {MENU_AMMO} rounds"));
                }
            }
            Event::Selected { page: WEAPON_CAT, row } => {
                if let Some(&w) = self.weapons.get(row) {
                    g.player()?.give_weapon(w, MENU_AMMO)?;
                    let name = menu.page().and_then(|p| p.rows.get(row)).map(|r| r.label.clone()).unwrap_or_default();
                    say(g, &alloc::format!("{name}: {MENU_AMMO} rounds"));
                }
            }
            Event::Selected { page: VEHICLE, row } => {
                let what = with_vehicle(g, |v| match row {
                    VEHICLE_REPAIR => v.repair().map(|_| "Repaired"),
                    VEHICLE_FLIP => v.flip_upright().map(|_| "Flipped upright"),
                    VEHICLE_BOOST => v.boost(BOOST_SPEED).map(|_| "Boost"),
                    _ => Ok(""),
                })?;
                say(g, what);
            }
            Event::Toggled { page: VEHICLE, row: VEHICLE_INVINCIBLE, on } => {
                with_vehicle(g, |v| v.set_invincible(on))?;
                say(g, &alloc::format!("Invincible vehicle: {}", on_off(on)));
            }
            Event::Search { page: SPAWN, text } => {
                let rows = self.list(&text);
                if let Some(page) = menu.page_mut() {
                    page.set_rows(rows);
                }
            }
            Event::Selected { page: SPAWN, row } => {
                if let Some(&model) = self.listed.get(row) {
                    spawn(g, model)?;
                }
            }
            Event::Selected { page: PLAYER, row: PLAYER_HEAL } => {
                g.player()?.heal()?;
                say(g, "Healed");
            }
            Event::Toggled { page: PLAYER, row: PLAYER_NEVER_WANTED, on } => {
                g.player()?.never_wanted(on)?;
                self.never_wanted = on;
                say(g, &alloc::format!("Never wanted: {}", on_off(on)));
            }
            Event::Toggled { page: PLAYER, row: PLAYER_PERFECT_AIM, on } => {
                self.perfect_aim = on;
                aim_at(g, on);
                if !on {
                    self.aim_watch.off();
                }
                let [r, l] = [AIM_RIGHT.load(Ordering::Relaxed), AIM_LEFT.load(Ordering::Relaxed)];
                viper::log!("perfect aim: {}; hand weapons {r:#x} / {l:#x}", on_off(on));
                say(g, &alloc::format!("Perfect aim: {}", on_off(on)));
            }
            Event::Toggled { page: PLAYER, row: PLAYER_WEAPONS, on } => {
                self.weapons_anywhere = on;
                if on {
                    let me = g.player()?;
                    let was = me.weapons_allowed()?;
                    viper::log!("weapons anywhere: on; the game had weapons {}", match was {
                        Some(true) => "allowed",
                        Some(false) => "switched OFF here",
                        None => "unknown (no weapon component)",
                    });
                    me.allow_weapons()?;
                }
                say(g, &alloc::format!("Weapons anywhere: {}", on_off(on)));
            }
            Event::Toggled { page: PLAYER, row, on } => {
                let me = g.player()?;
                let what = match row {
                    PLAYER_INVINCIBLE => me.set_invincible(on).map(|_| "Invincible"),
                    PLAYER_AMMO => me.set_infinite_ammo(on).map(|_| "Infinite ammo"),
                    PLAYER_STAMINA => me.set_infinite_stamina(on).map(|_| "Infinite stamina"),
                    PLAYER_RUN => me.set_run_speed(if on { FAST_RUN } else { 1.0 }).map(|_| "Fast run"),
                    _ => return Ok(()),
                }?;
                say(g, &alloc::format!("{what}: {}", on_off(on)));
            }
            _ => {}
        }
        Ok(())
    }

    fn tick(&mut self, g: &Game<'_>, open: bool) {
        // Perfect aim follows weapon switches (a new weapon is a new object).
        if self.perfect_aim {
            self.aim_watch.tick(g);
            aim_at(g, true);
            self.aim_log.tick();
        }
        // Time all but stops while the menu is open; the player's own slow motion (if on) or
        // normal speed comes back when it closes.
        let want = open && self.menu_slow;
        if want != self.menu_slowed {
            let scale = if want { Some(MENU_SLOW) } else { self.slow_on.then_some(SLOW) };
            if g.set_slow_motion(scale).is_ok() {
                self.menu_slowed = want;
            }
        }
        // Seat the player in the vehicle the game's cheat placed, once it is there.
        let model = PENDING_MODEL.load(Ordering::Relaxed);
        if model != 0 {
            let left = PENDING_TICKS.load(Ordering::Relaxed);
            let done = |why: &str| {
                PENDING_MODEL.store(0, Ordering::Relaxed);
                viper::log!("cheat vehicle {model:#018x}: {why}");
            };
            if left == 0 {
                done("not found near the player in time, left as the game placed it");
            } else {
                PENDING_TICKS.store(left - 1, Ordering::Relaxed);
                if let Ok(me) = g.player() {
                    if me.vehicle().ok().flatten().is_some() {
                        done("the player is already in a vehicle");
                    } else if let Ok(car) = g.nearest_vehicle_of(Model::from_hash(model), SEAT_RADIUS_M) {
                        remember_spawned(&car);
                        // The cheat puts it where it likes (often in the air): in front of the
                        // player instead, on the ground, facing the way the player faces.
                        place_in_front(&me, &car);
                        match me.enter(&car) {
                            Ok(()) => done("player seated"),
                            // Refused right after it appears: try again on a later tick.
                            Err(_) if left > 1 => {}
                            Err(e) => {
                                // Last try: put the player beside its driver's door.
                                if let (Ok(at), Ok(h)) = (car.position(), car.heading()) {
                                    let side = viper::__private::rt::math::forward(h + core::f32::consts::FRAC_PI_2);
                                    let _ = me.teleport(at + side * DOOR_SIDE_M);
                                }
                                done(&alloc::format!("could not seat the player ({e}), put beside it"));
                            }
                        }
                    }
                }
            }
        }
        // No police for getting into a vehicle the trainer spawned: off since 2026-11-27 (the spawned
        // car counts as the player's once marked, `make_owned`; the user wants wanted levels back and
        // "Never wanted" on the Player page instead). Kept for `SPAWNED_GUARD`.
        if let (true, Ok(me)) = (SPAWNED_GUARD, g.player()) {
            let inside = me.vehicle().ok().flatten();
            let now_in = inside.as_ref().map(|v| v.id());
            if now_in != self.last_vehicle {
                self.last_vehicle = now_in;
                self.in_spawned = inside.as_ref().is_some_and(was_spawned);
            }
            if self.in_spawned {
                // In a spawned vehicle: guarded the whole time, and the grace starts afresh.
                self.guard_left = WANTED_GUARD_TICKS;
            }
            if self.guard_left > 0 {
                if !self.in_spawned {
                    self.guard_left -= 1;
                }
                if let Ok(level) = me.wanted_level() {
                    if level > 0 && me.clear_wanted_level().is_ok() {
                        self.wanted_cleared += 1;
                        if self.wanted_cleared <= 10 || self.wanted_cleared.is_power_of_two() {
                            viper::log!(
                                "spawned vehicle: the game raised the wanted level to {level} ({}); cleared ({} times so far)",
                                if self.in_spawned { "while in it" } else { "just after getting out" },
                                self.wanted_cleared
                            );
                        }
                    }
                }
            }
        }
        // Keep the player's weapons switched on where the game's scripts turn them off.
        if self.weapons_anywhere {
            if let Ok(me) = g.player() {
                if me.weapons_allowed() == Ok(Some(false)) && me.allow_weapons().is_ok() {
                    self.weapons_reenabled += 1;
                    if self.weapons_reenabled <= 5 || self.weapons_reenabled.is_power_of_two() {
                        viper::log!("weapons anywhere: the game had switched weapons off, switched back on ({} times)", self.weapons_reenabled);
                    }
                }
            }
        }
    }
}

/// The `vehicle` setting.
enum Choice {
    Hash(Model),
    Name(String),
}

/// The model of the nearest vehicle, or the first cheat-table model when none is near.
fn nearest_vehicle_model(g: &Game<'_>) -> Result<Model> {
    match g.nearest_vehicle(COPY_RADIUS_M) {
        Ok(v) => v.model(),
        Err(Error::NotFound) => Ok(vehicle::CHEAT_TABLE[0]),
        Err(e) => Err(e),
    }
}
