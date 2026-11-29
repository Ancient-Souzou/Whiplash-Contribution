//! Raw calls into the game, at the addresses in [`viper_layout::game`].
//!
//! Entities are plain addresses here (`usize`); the `viper` SDK wraps them in typed handles that
//! check liveness before every use. Everything in this module must run inside the hook, on the
//! runtime's home thread, of a patched, verified game, which is what makes the `unsafe` blocks sound:
//! the patcher checked the bytes at every address used.

use alloc::boxed::Box;
use alloc::vec::Vec;

use viper_layout::game::{self as g, archetype, entity, inventory as inv, pool, vehicle_params as vp};
use viper_layout::Site;

use crate::link::game_addr;
use crate::math::{self, Vec3};

/// Unaligned read from game memory.
///
/// # Safety
/// `a` must be readable for `size_of::<T>()` bytes.
#[inline]
pub unsafe fn rd<T: Copy>(a: usize) -> T {
    core::ptr::read_unaligned(a as *const T)
}

/// Unaligned write to game memory.
///
/// # Safety
/// `a` must be writable for `size_of::<T>()` bytes.
#[inline]
pub unsafe fn wr<T: Copy>(a: usize, v: T) {
    core::ptr::write_unaligned(a as *mut T, v)
}

/// A pointer that could be a live heap or image object (user space, 8-aligned).
pub fn plausible(p: usize) -> bool {
    (0x1_0000..0x7FFF_FFFF_0000).contains(&p) && p & 7 == 0
}

/// The game function at a verified site, as a typed pointer.
macro_rules! game_fn {
    ($site:expr, fn($($a:ty),*) $(-> $r:ty)?) => {{
        let s: Site = $site;
        debug_assert!(s.is_known());
        // SAFETY: the patcher verified the function's bytes for this build.
        // Also used inside unsafe blocks, where this inner block is redundant.
        #[allow(unused_unsafe)]
        let f = unsafe { core::mem::transmute::<usize, extern "C" fn($($a),*) $(-> $r)?>(game_addr(s.rva)) };
        f
    }};
}

/// A 16-aligned, zeroed scratch block for the game's request structs.
#[repr(C, align(16))]
struct Block<const N: usize>([u8; N]);

impl<const N: usize> Block<N> {
    fn new() -> Self {
        Self([0; N])
    }
    fn put<T: Copy>(&mut self, off: usize, v: T) {
        assert!(off + core::mem::size_of::<T>() <= N);
        unsafe { core::ptr::write_unaligned(self.0.as_mut_ptr().add(off) as *mut T, v) }
    }
    fn ptr(&mut self) -> *mut u8 {
        self.0.as_mut_ptr()
    }
}

// --- Entities ------------------------------------------------------------------------------------------

/// The local player's `CPed*`, or 0 while there is none (loading, menus).
pub fn local_ped() -> usize {
    unsafe { rd::<usize>(game_addr(g::LOCAL_PLAYER_PED)) }
}

/// An entity's ECS id.
///
/// # Safety
/// `ent` must be a live entity.
pub unsafe fn entity_id(ent: usize) -> u32 {
    rd::<u32>(ent + entity::ID)
}

/// World position of an entity.
///
/// # Safety
/// `ent` must be a live entity.
pub unsafe fn position(ent: usize) -> Vec3 {
    let b = ent + entity::POSITION;
    let (x, y, z) = (rd::<f32>(b), rd::<f32>(b + 4), rd::<f32>(b + 8));
    let (cx, cy) = (rd::<i16>(b + 12), rd::<i16>(b + 14));
    Vec3::new(x + entity::POSITION_CELL * cx as f32, y + entity::POSITION_CELL * cy as f32, z)
}

/// Heading of an entity (radians, see [`crate::math`]).
///
/// # Safety
/// `ent` must be a live entity.
pub unsafe fn heading(ent: usize) -> f32 {
    let f = ent + entity::FORWARD;
    math::heading_of(Vec3::new(rd::<f32>(f), rd::<f32>(f + 4), 0.0))
}

/// The 64-bit model hash of an entity (0 if it has no archetype).
///
/// # Safety
/// `ent` must be a live entity.
pub unsafe fn model_of(ent: usize) -> u64 {
    let arch = rd::<usize>(ent + entity::ARCHETYPE);
    if arch == 0 {
        0
    } else {
        rd::<u64>(arch + archetype::MODEL_HASH)
    }
}

#[repr(C, align(16))]
struct Float4([f32; 4]);

/// Moves a ped through its own `SetPosition` virtual. `warp` places it without a transition.
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn set_ped_position(ped: usize, p: Vec3, warp: bool) {
    let vt = rd::<usize>(ped);
    let f: extern "C" fn(usize, *const Float4, u8, u8, u8) = core::mem::transmute(rd::<usize>(vt + g::VT_SET_POSITION as usize));
    let v = Float4([p.x, p.y, p.z, 0.0]);
    f(ped, &v, 1, 1, warp as u8);
}

/// Turns a ped through its own `SetHeading` virtual.
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn set_ped_heading(ped: usize, h: f32) {
    let vt = rd::<usize>(ped);
    let f: extern "C" fn(usize, f32) = core::mem::transmute(rd::<usize>(vt + g::VT_SET_HEADING as usize));
    f(ped, h);
}

/// Which entity pool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pool {
    Peds,
    Vehicles,
    /// Vehicle model infos (not entities: slots hold no generation that matters).
    VehicleModels,
}

impl Pool {
    fn global(self) -> u32 {
        match self {
            Pool::Peds => g::PED_POOL,
            Pool::Vehicles => g::VEHICLE_POOL,
            Pool::VehicleModels => g::VEHICLE_MODEL_POOL,
        }
    }

    /// `(pool object, storage, stride, capacity)` if the pool exists.
    fn parts(self) -> Option<(usize, usize, usize, usize)> {
        unsafe {
            let p = rd::<usize>(game_addr(self.global()));
            if p == 0 {
                return None;
            }
            let storage = rd::<usize>(p + pool::STORAGE);
            let stride = rd::<u32>(p + pool::STRIDE) as usize;
            let cap = rd::<u32>(p + pool::CAPACITY) as usize;
            (storage != 0 && stride != 0).then_some((p, storage, stride, cap))
        }
    }

    /// A copy of the live object at `ptr`: its whole pool slot (`stride` bytes, so the read never
    /// leaves the pool's storage). Empty if `ptr` is not a live object of this pool. For comparing
    /// an object's state between two moments.
    pub fn copy_of(self, ptr: usize) -> Vec<u8> {
        let Some((_, _, stride, _)) = self.parts() else {
            return Vec::new();
        };
        if self.slot_of(ptr).is_none() {
            return Vec::new();
        }
        let mut out = alloc::vec![0u8; stride.min(64 * 1024)];
        // SAFETY: `ptr` is a live slot of the pool's storage, `stride` bytes long.
        unsafe { core::ptr::copy_nonoverlapping(ptr as *const u8, out.as_mut_ptr(), out.len()) };
        out
    }

    /// The slot index and generation of a live object, or `None` if `ptr` is not one. Comparing it
    /// with an earlier value tells whether the object is still the same one.
    pub fn slot_of(self, ptr: usize) -> Option<u32> {
        let (p, storage, stride, cap) = self.parts()?;
        if ptr < storage || !(ptr - storage).is_multiple_of(stride) {
            return None;
        }
        let idx = (ptr - storage) / stride;
        if idx >= cap {
            return None;
        }
        unsafe {
            let flags = rd::<usize>(p + pool::FLAGS);
            if flags == 0 {
                return None;
            }
            let f = rd::<u32>(flags + 4 * idx);
            let mask = rd::<u32>(p + pool::LIVE_MASK);
            ((mask & !f) == 0).then_some(idx as u32 | (f & pool::GENERATION_MASK))
        }
    }

    /// Every live object in the pool.
    pub fn live(self) -> Vec<usize> {
        let Some((p, storage, stride, cap)) = self.parts() else {
            return Vec::new();
        };
        unsafe {
            let flags = rd::<usize>(p + pool::FLAGS);
            if flags == 0 {
                return Vec::new();
            }
            let mask = rd::<u32>(p + pool::LIVE_MASK);
            (0..cap.min(8192))
                .filter(|&i| mask & !rd::<u32>(flags + 4 * i) == 0)
                .map(|i| storage + stride * i)
                .collect()
        }
    }
}

// --- World -------------------------------------------------------------------------------------------------

/// The game clock's hour and minute.
pub fn clock() -> (u32, u32) {
    // SAFETY: the clock struct is pinned by a verified site.
    unsafe {
        let c = game_addr(g::GAME_CLOCK);
        (rd::<u32>(c + g::CLOCK_HOUR), rd::<u32>(c + g::CLOCK_MINUTE))
    }
}

/// Sets the game clock (`hour` < 24, `minute` < 60).
pub fn set_clock(hour: u32, minute: u32) {
    game_fn!(g::CLOCK_SET_TIME, fn(i32, i32, i32))(hour as i32, minute as i32, 0);
}

/// Whether the clock is stopped by the script flag.
pub fn clock_frozen() -> bool {
    // SAFETY: pinned by a verified site.
    unsafe { rd::<u8>(game_addr(g::CLOCK_PAUSED_BY_SCRIPT)) & 1 != 0 }
}

/// Stops (or restarts) the game clock.
pub fn set_clock_frozen(frozen: bool) {
    // SAFETY: pinned by a verified site; a flag byte the game reads each frame.
    unsafe { *(game_addr(g::CLOCK_PAUSED_BY_SCRIPT) as *mut u8) = frozen as u8 };
}

/// The weather types the game has, by name hash, in its own order.
pub fn weather_types() -> Vec<u32> {
    // SAFETY: pinned by verified sites; entries are game data.
    unsafe {
        let count = rd::<u32>(game_addr(g::WEATHER_COUNT)) as usize;
        let types = rd::<usize>(game_addr(g::WEATHER_TYPES));
        if types == 0 {
            return Vec::new();
        }
        (0..count.min(64)).map(|i| rd::<u32>(types + g::WEATHER_TYPE_SIZE * i)).collect()
    }
}

/// The game's index for weather `hash` (types can stand in for others), if it has one.
pub fn weather_index(hash: u32) -> Option<u32> {
    let idx = game_fn!(g::WEATHER_INDEX, fn(u32) -> i32)(hash);
    u32::try_from(idx).ok().filter(|&i| (i as usize) < weather_types().len())
}

/// The index of the weather held with [`set_weather`], if any.
pub fn persisting_weather_index() -> Option<u32> {
    // SAFETY: pinned by a verified site.
    u32::try_from(unsafe { rd::<i32>(game_addr(g::WEATHER_PERSIST)) }).ok()
}

/// The weather type held with [`set_weather`], if any.
pub fn persisting_weather() -> Option<u32> {
    // SAFETY: pinned by verified sites.
    unsafe {
        let i = rd::<i32>(game_addr(g::WEATHER_PERSIST));
        let types = weather_types();
        usize::try_from(i).ok().and_then(|i| types.get(i).copied())
    }
}

/// Changes the weather to `hash` now and holds it. `false` if the game has no such type.
pub fn set_weather(hash: u32) -> bool {
    let Some(idx) = weather_index(hash) else { return false };
    game_fn!(g::WEATHER_RESET_FORCED, fn(u8))(1);
    game_fn!(g::WEATHER_SET_NOW_PERSIST, fn(u32, u8))(idx, 0);
    true
}

/// Lets the weather follow its natural cycle again.
pub fn clear_weather() {
    game_fn!(g::WEATHER_CLEAR_PERSIST, fn())();
}

/// Sets the game's time scale (1.0 normal, smaller is slower). `false` while another system owns
/// time warping.
pub fn set_time_scale(scale: f32) -> bool {
    // SAFETY: pinned by a verified site.
    if unsafe { rd::<u8>(game_addr(g::TIME_WARP_BLOCKED)) } != 0 {
        return false;
    }
    game_fn!(g::TIME_SCALE_SET, fn(f32))(scale.clamp(0.05, 1.0));
    true
}

/// The player's map waypoint (x, y), if one is set.
pub fn waypoint() -> Option<(f32, f32)> {
    // SAFETY: pinned by a verified site; plain reads of the waypoint slot.
    unsafe {
        let m = rd::<usize>(game_addr(g::WAYPOINT_MGR));
        if m == 0 || (rd::<usize>(m + g::waypoint::BLIP) == 0 && rd::<u8>(m + g::waypoint::SET_FLAG) == 0) {
            return None;
        }
        let (x, y) = (rd::<f32>(m + g::waypoint::X), rd::<f32>(m + g::waypoint::Y));
        (x.is_finite() && y.is_finite()).then_some((x, y))
    }
}

/// The terrain height at (x, y) from the height map (`None` while it isn't loaded).
pub fn terrain_height(x: f32, y: f32) -> Option<f32> {
    let h = game_fn!(g::HEIGHTMAP_HEIGHT, fn(f32, f32) -> f32)(x, y);
    (h != 0.0 && h.is_finite()).then_some(h)
}

/// The ground height below `from`, if its collision is loaded.
pub fn ground_z(from: Vec3) -> Option<f32> {
    #[repr(C, align(16))]
    struct Float4([f32; 4]);
    let pos = Float4([from.x, from.y, from.z, 0.0]);
    let mut z = 0.0f32;
    let mut normal = Float4([0.0; 4]);
    let found = game_fn!(g::GROUND_Z, fn(*const Float4, *mut f32, *mut Float4) -> bool)(&pos, &mut z, &mut normal);
    (found && z.is_finite()).then_some(z)
}

/// Whether an entity is ambient (spawned by the world, not by a mission or for the player).
///
/// # Safety
/// `ent` must be a live ped or vehicle.
pub unsafe fn is_ambient(ent: usize) -> bool {
    let population = (rd::<u32>(ent + g::ENTITY_POPULATION) >> 18) & 0xF;
    (1..=5).contains(&population) && game_fn!(g::ENTITY_SCRIPT_OWNER, fn(usize) -> usize)(ent) == 0
}

/// Queues the ambient vehicles and peds within `radius` m of `center` for deletion, skipping the
/// player, `keep` (e.g. the player's vehicle), and anything a mission owns. Returns (vehicles, peds).
///
/// # Safety
/// `keep` may be 0; otherwise a live vehicle.
pub unsafe fn clear_area(center: Vec3, radius: f32, player: usize, keep: usize) -> (u32, u32) {
    // Ped deletion does some cleanup at once, alongside the game's own thread: a few per call.
    const MAX_VEHICLES: u32 = 30;
    const MAX_PEDS: u32 = 10;
    let r2 = radius * radius;
    let near = |e: usize| {
        let p = position(e);
        let (dx, dy, dz) = (p.x - center.x, p.y - center.y, p.z - center.z);
        dx * dx + dy * dy + dz * dz <= r2
    };
    let (mut vehicles, mut peds) = (0, 0);
    let delete_vehicle = game_fn!(g::VEHICLE_DELETE, fn(usize, u32));
    let occupied = game_fn!(g::VEHICLE_NONRANDOM_OCCUPANT, fn(u32) -> bool);
    for v in Pool::Vehicles.live() {
        if vehicles >= MAX_VEHICLES {
            break;
        }
        if v != keep && near(v) && is_ambient(v) && !occupied(entity_id(v)) {
            delete_vehicle(v, 0);
            vehicles += 1;
        }
    }
    let deletable = game_fn!(g::PED_CAN_BE_DELETED, fn(usize, u8, u8, u8, u8, u8, u8) -> bool);
    let delete_ped = game_fn!(g::PED_DELETE, fn(usize));
    for p in Pool::Peds.live() {
        if peds >= MAX_PEDS {
            break;
        }
        if p != player && near(p) && is_ambient(p) && deletable(p, 0, 0, 0, 0, 0, 0) {
            delete_ped(p);
            peds += 1;
        }
    }
    (vehicles, peds)
}

// --- Vehicles ----------------------------------------------------------------------------------------------

/// Repairs the vehicle fully (the game applies it on the next frame), restores every part and
/// cleans it.
///
/// # Safety
/// `veh` must be a live `CVehicle`.
pub unsafe fn repair_vehicle(veh: usize) {
    game_fn!(g::VEHICLE_REQUEST_FIX, fn(usize))(veh);
    let parts = game_fn!(g::VEHICLE_PART_HEALTH, fn(u32) -> usize)(entity_id(veh));
    if parts != 0 {
        let count = rd::<u32>(parts + g::VEH_PARTS_COUNT) as usize;
        let list = rd::<usize>(parts + g::VEH_PARTS);
        if list != 0 {
            let restore = game_fn!(g::VEHICLE_PART_RESTORE, fn(usize));
            for i in 0..count.min(256) {
                restore(list + g::VEH_PART_SIZE * i);
            }
        }
    }
    let drawable = rd::<usize>(veh + g::ENTITY_DRAWABLE);
    if drawable != 0 {
        let params = game_fn!(g::ENTITY_SHADER_PARAMS, fn(usize) -> usize)(drawable);
        if params != 0 {
            game_fn!(g::SHADER_SET_DIRT, fn(usize, f32, u8))(params, 0.0, 0);
        }
    }
}

/// Puts the vehicle back on its wheels, keeping its heading. `false` if this vehicle class doesn't
/// use the expected heading setter.
///
/// # Safety
/// `veh` must be a live `CVehicle`.
pub unsafe fn flip_upright(veh: usize) -> bool {
    let vt = rd::<usize>(veh);
    let slot = rd::<usize>(vt + g::VT_SET_HEADING as usize);
    if slot != game_addr(g::CVEHICLE_SET_HEADING.rva) {
        return false;
    }
    let heading = heading(veh);
    let set_heading: extern "C" fn(usize, f32) = core::mem::transmute(slot);
    set_heading(veh, heading);
    game_fn!(g::VEHICLE_PLACE_ON_GROUND, fn(usize))(veh);
    true
}

/// Sets the vehicle moving at `speed` m/s along its forward direction.
///
/// # Safety
/// `veh` must be a live `CVehicle`.
pub unsafe fn set_forward_speed(veh: usize, speed: f32) -> bool {
    #[repr(C, align(16))]
    struct Float4([f32; 4]);
    let phys = game_fn!(g::PHYSICS_COMPONENT, fn(u32) -> usize)(entity_id(veh));
    if phys == 0 {
        return false;
    }
    let f = rd::<[f32; 4]>(veh + entity::FORWARD);
    let v = Float4([f[0] * speed, f[1] * speed, f[2] * speed, 0.0]);
    game_fn!(g::PHYSICS_SET_VELOCITY, fn(usize, *const Float4))(phys, &v);
    true
}

/// The vehicle's damage-proof bits, or `None` if it has no health component.
///
/// # Safety
/// `veh` must be a live `CVehicle`.
pub unsafe fn vehicle_damage_proof(veh: usize) -> Option<u8> {
    let hc = game_fn!(g::HEALTH_COMPONENT, fn(u32) -> usize)(entity_id(veh));
    (hc != 0).then(|| rd::<u8>(hc + g::VEH_DAMAGE_PROOF))
}

/// Sets the vehicle's damage-proof bits (all of [`g::VEH_DAMAGE_PROOF_ALL`]: no damage at all).
/// `false` if it has no health component.
///
/// # Safety
/// `veh` must be a live `CVehicle`.
pub unsafe fn set_vehicle_damage_proof(veh: usize, bits: u8) -> bool {
    let world = rd::<usize>(game_addr(g::ECS_WORLD));
    if world == 0 {
        return false;
    }
    let hc = game_fn!(g::HEALTH_COMPONENT_CREATE, fn(usize, usize) -> usize)(world, veh);
    if hc == 0 {
        return false;
    }
    let b = (hc + g::VEH_DAMAGE_PROOF) as *mut u8;
    *b = (*b & !g::VEH_DAMAGE_PROOF_ALL) | (bits & g::VEH_DAMAGE_PROOF_ALL);
    true
}

// --- Player abilities ------------------------------------------------------------------------------------

/// The ped's death state ([`g::death_state`]).
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn death_state(ped: usize) -> u8 {
    game_fn!(g::PED_DEATH_STATE, fn(u32) -> u8)(entity_id(ped))
}

/// Heals the ped to full health, getting it up first if it is downed. `false` if it is dying or
/// dead (a heal doesn't bring it back).
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn heal(ped: usize) -> bool {
    match death_state(ped) {
        s if s >= g::death_state::DYING => return false,
        g::death_state::DOWNED => {
            game_fn!(g::PED_REVIVE_DOWNED, fn(usize))(ped);
            game_fn!(g::PED_SET_DOWNED, fn(usize, u32))(ped, 0);
        }
        _ => {}
    }
    let max = game_fn!(g::PED_GET_MAX_HEALTH, fn(usize) -> f32)(ped);
    game_fn!(g::PED_SET_HEALTH, fn(usize, f32, u8))(ped, max, 1);
    true
}

/// Infinite ammo: shots use no ammo (so weapons never reload) and reserve ammo never runs out.
/// `false` if the ped has no inventory.
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn set_infinite_ammo(ped: usize, on: bool) -> bool {
    let inv = inventory(ped);
    if inv == 0 {
        return false;
    }
    game_fn!(g::INV_SET_INFINITE_CLIP, fn(usize, u8))(inv + inv::QUERY, on as u8);
    game_fn!(g::INV_SET_INFINITE_AMMO, fn(usize, u8))(inv + inv::QUERY, on as u8);
    let comp = game_fn!(g::PED_COMPONENT_15, fn(usize) -> usize)(ped);
    if comp != 0 {
        let flags = (comp + g::PED_COMP15_FLAGS) as *mut u32;
        let bit = g::PED_COMP15_INFINITE_CLIP;
        *flags = if on { *flags | bit } else { *flags & !bit };
    }
    true
}

/// Whether the ped's stamina never drains.
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn infinite_stamina(ped: usize) -> bool {
    game_fn!(g::PED_INFINITE_STAMINA, fn(usize) -> bool)(ped)
}

/// Makes the ped's stamina never drain (or drain normally again).
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn set_infinite_stamina(ped: usize, on: bool) {
    game_fn!(g::PED_SET_CONFIG_FLAG, fn(usize, u32, u8))(ped, g::CONFIG_FLAG_INFINITE_STAMINA, on as u8);
}

/// Sets the player's sprint multiplier (clamped to 0..=[`g::RUN_MULTIPLIER_MAX`]). `false` if the
/// ped has no player component.
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn set_run_multiplier(ped: usize, mult: f32) -> bool {
    let comp = game_fn!(g::PED_COMPONENT_51, fn(u32) -> usize)(entity_id(ped));
    if comp == 0 {
        return false;
    }
    *((comp + g::PLAYER_RUN_MULTIPLIER) as *mut f32) = mult.clamp(0.0, g::RUN_MULTIPLIER_MAX);
    true
}

// --- Damage ----------------------------------------------------------------------------------------------

/// The ped's damage multipliers, or `None` if it has none set (all 1.0).
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn damage_multipliers(ped: usize) -> Option<[f32; g::damage::TYPES]> {
    let comp = game_fn!(g::PED_COMPONENT_32, fn(u32) -> usize)(entity_id(ped));
    if comp == 0 {
        return None;
    }
    let block = rd::<usize>(comp + g::damage::MULTIPLIERS);
    if block == 0 {
        return None;
    }
    let mut out = [1.0; g::damage::TYPES];
    for (t, v) in out.iter_mut().enumerate() {
        *v = rd::<f32>(block + g::damage::FIRST + g::damage::STRIDE * t);
    }
    Some(out)
}

/// Sets the ped's damage multiplier for each damage type.
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn set_damage_multipliers(ped: usize, values: &[f32; g::damage::TYPES]) {
    let set = game_fn!(g::PED_SET_DAMAGE_MULTIPLIER, fn(usize, i32, f32));
    for (t, &v) in values.iter().enumerate() {
        set(ped, t as i32, v);
    }
}

// --- Models ----------------------------------------------------------------------------------------------

/// A vehicle model the game defines: its hash and the text labels of its name and make.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VehicleModelEntry {
    pub hash: u64,
    pub name_label: u32,
    pub make_label: u32,
}

/// Every vehicle model the game defines, whether or not it is streamed in. Walk it on the thread
/// that runs actions (the pool has no lock; it only changes while content loads).
pub fn vehicle_models() -> Vec<VehicleModelEntry> {
    Pool::VehicleModels
        .live()
        .into_iter()
        .filter_map(|mi| unsafe {
            if rd::<u8>(mi + archetype::MODEL_TYPE) & archetype::MODEL_TYPE_MASK != archetype::TYPE_VEHICLE {
                return None;
            }
            Some(VehicleModelEntry {
                hash: rd::<u64>(mi + archetype::MODEL_HASH),
                name_label: rd::<u32>(mi + g::vehicle_model::NAME_LABEL),
                make_label: rd::<u32>(mi + g::vehicle_model::MAKE_LABEL),
            })
        })
        .collect()
}

/// The text for a label in the player's language, or `None` if no loaded text block has it.
pub fn text(label: u32) -> Option<alloc::string::String> {
    const MAX: usize = 512;
    let p = game_fn!(g::TEXT_GET_STRING, fn(u32, u8) -> *const u8)(label, 1);
    if p.is_null() {
        return None;
    }
    // SAFETY: a NUL-terminated string in a loaded text block; copied at once, bounded.
    let bytes = unsafe {
        let mut n = 0;
        while n < MAX && *p.add(n) != 0 {
            n += 1;
        }
        core::slice::from_raw_parts(p, n)
    };
    (!bytes.is_empty()).then(|| alloc::string::String::from_utf8_lossy(bytes).into_owned())
}

/// What a model hash resolves to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelInfo {
    pub id: u32,
    pub kind: u8,
}

/// Looks a 64-bit model hash up. `None` if the game has no such model.
pub fn lookup_model(hash: u64) -> Option<ModelInfo> {
    let f = game_fn!(g::GET_ARCHETYPE_FROM_HASH, fn(u64, *mut u32, u8) -> usize);
    let mut id = archetype::INVALID_MODEL_ID;
    let arch = f(hash, &mut id, 0);
    if arch == 0 || id & archetype::INVALID_MODEL_ID == archetype::INVALID_MODEL_ID {
        return None;
    }
    let kind = unsafe { rd::<u8>(arch + archetype::MODEL_TYPE) } & archetype::MODEL_TYPE_MASK;
    Some(ModelInfo { id, kind })
}

/// Whether a model's data is streamed in.
pub fn model_loaded(id: u32) -> bool {
    game_fn!(g::HAS_MODEL_LOADED, fn(u32) -> u8)(id) != 0
}

// --- Vehicles --------------------------------------------------------------------------------------------

/// The params block of a created vehicle. The world entity manager keeps a pointer to it for a
/// while, so it must live [`vp::KEEP_MS`] before [`VehicleParams::cleanup`].
#[repr(C, align(32))]
pub struct VehicleParams([u8; vp::SIZE]);

impl VehicleParams {
    fn addr(&mut self) -> usize {
        self.0.as_mut_ptr() as usize
    }

    /// Releases what the game put in the block, in the order the game's own creator does.
    pub fn cleanup(mut self: Box<Self>) {
        let p = self.addr();
        let sub_dtor = game_fn!(g::VEH_PARAMS_SUB_DTOR, fn(usize));
        let release = game_fn!(g::VEH_PARAMS_RELEASE, fn(usize));
        let free = game_fn!(g::GAME_FREE, fn(usize));
        unsafe {
            let q = p + vp::SUB_OBJECT;
            wr::<u64>(q + vp::SUB_OBJECT_TAG, vp::SUB_OBJECT_TAG_VALUE);
            sub_dtor(q);
            wr::<u64>(p + vp::BUFFER_A_TAG, vp::BUFFER_A_TAG_VALUE);
            wr::<u32>(p + vp::BUFFER_A_LEN, 0);
            let a = rd::<usize>(p + vp::BUFFER_A);
            if a != 0 {
                free(a);
            }
            wr::<u32>(p + vp::BUFFER_A_CAP, 0);
            wr::<u64>(p + vp::BUFFER_A, 0);
            release(rd::<usize>(p + vp::RESOURCE));
            wr::<u32>(p + vp::BUFFER_B_LEN, 0);
            let b = rd::<usize>(p + vp::BUFFER_B);
            if b != 0 {
                free(b);
            }
        }
    }
}

/// Creates a vehicle synchronously, the way vehicle population does, with the params filled like
/// the game's script vehicle creator. Returns the `CVehicle*` and, when the world kept a pointer to
/// them, the params (to clean up later). `None` if the game refused (pool full, model not loaded).
///
/// The model must be a loaded vehicle model (see [`lookup_model`], [`model_loaded`]).
pub fn create_vehicle(model_id: u32, at: Vec3, heading: f32) -> Option<(usize, Option<Box<VehicleParams>>)> {
    let ctor = game_fn!(g::VEH_PARAMS_CTOR, fn(usize));
    let create = game_fn!(g::CREATE_VEHICLE_FROM_PARAMS, fn(usize) -> usize);
    let register = game_fn!(g::WORLD_REGISTER_NEW_ENTITY, fn(usize, usize, usize, i32) -> u8);
    // On the heap: the world manager keeps a pointer to the params after registration.
    let mut params = Box::new(VehicleParams([0; vp::SIZE]));
    let p = params.addr();
    ctor(p);
    let [r, f, u] = math::basis(heading);
    unsafe {
        for &(off, v) in vp::DEFAULTS {
            match v {
                vp::Value::U8(x) => wr(p + off, x),
                vp::Value::U16(x) => wr(p + off, x),
                vp::Value::U32(x) => wr(p + off, x),
                vp::Value::F32(x) => wr(p + off, x),
            }
        }
        wr::<u32>(p + vp::MODEL_ID, model_id);
        wr::<u64>(p + vp::KIND, vp::KIND_VALUE);
        wr::<u16>(p + vp::ENTITY_TYPE, vp::ENTITY_TYPE_VALUE);
        for (i, row) in [r, f, u, at].into_iter().enumerate() {
            wr::<[f32; 4]>(p + vp::MATRIX + 16 * i, [row.x, row.y, row.z, 0.0]);
        }
        let counter = game_addr(g::VEHICLE_COUNTER);
        let c = rd::<u32>(counter).wrapping_add(1);
        wr::<u32>(counter, c);
        wr::<u32>(p + vp::COUNTER, c);
        wr::<u8>(p + vp::HAS_VARIATION, 0);
    }
    let veh = create(p);
    if veh == 0 {
        params.cleanup();
        return None;
    }
    // As vehicle population does next: hand the vehicle (and its params) to the world entity
    // manager, which finishes setting it up.
    let world = unsafe { rd::<usize>(game_addr(g::WORLD_ENTITY_MANAGER)) };
    if world != 0 && register(world, veh, p, -1) != 0 {
        Some((veh, Some(params)))
    } else {
        params.cleanup();
        Some((veh, None))
    }
}

/// The vehicle a ped is in, if any.
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn ped_vehicle(ped: usize) -> Option<usize> {
    let id = entity_id(ped);
    let info_comp = game_fn!(g::PED_COMPONENT_51, fn(u32) -> usize);
    let veh_of = game_fn!(g::VEHICLE_FROM_ID, fn(u32) -> usize);
    let c = info_comp(id);
    if c != 0 {
        let info = rd::<usize>(c + g::PED_VEHICLE_INFO);
        if info != 0 && rd::<u8>(info + g::VEHICLE_INFO_FLAGS) & g::VEHICLE_INFO_IN_VEHICLE != 0 {
            let v = veh_of(rd::<u32>(info + g::VEHICLE_INFO_VEHICLE_ID));
            if v != 0 {
                return Some(v);
            }
        }
    }
    // The ped vehicle component is set at once by a seat change, before the info above.
    let vc = game_fn!(g::PED_COMPONENT_71, fn(u32) -> usize)(id);
    if vc != 0 && rd::<u32>(vc + g::PED_VEHCOMP_FLAGS) & g::PED_VEHCOMP_IN_VEHICLE != 0 {
        let v = rd::<usize>(vc + g::PED_VEHCOMP_VEHICLE) & !0xF;
        if v != 0 && Pool::Vehicles.slot_of(v).is_some() {
            return Some(v);
        }
    }
    None
}

/// Seats a ped in a vehicle at once. Returns `false` if the ped has no vehicle component.
///
/// # Safety
/// `ped` and `veh` must be a live `CPed` and `CVehicle`.
pub unsafe fn seat_ped(ped: usize, veh: usize, seat: u32) -> bool {
    // The game's own command: clears the ped's tasks first, which a direct seat call doesn't.
    game_fn!(g::PED_INTO_VEHICLE, fn(usize, usize, u8, u32))(ped, veh, 0, seat);
    ped_vehicle(ped) == Some(veh)
}

// --- Weapons -------------------------------------------------------------------------------------------

/// A weapon item the game defines: its hash, display-name label and group hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WeaponEntry {
    pub hash: u32,
    pub name_label: u32,
    pub group: u32,
}

/// Every weapon item the game defines (weapons that are items, so they can be in an inventory).
pub fn weapon_items() -> Vec<WeaponEntry> {
    // SAFETY: the registry is pinned by a verified read site; entries are game data, read in place.
    unsafe {
        let registry = rd::<usize>(game_addr(g::ITEMDEF_REGISTRY));
        if registry == 0 {
            return Vec::new();
        }
        let entries = rd::<usize>(registry + g::ITEMDEF_ENTRIES);
        let count = rd::<u16>(registry + g::ITEMDEF_COUNT) as usize;
        if entries == 0 {
            return Vec::new();
        }
        let find = game_fn!(g::WEAPON_INFO_FIND, fn(u32) -> usize);
        let label = game_fn!(g::ITEMDEF_NAME_LABEL, fn(u32, *mut u32, u8) -> bool);
        let mut out = Vec::new();
        for i in 0..count {
            let rec = entries + g::ITEMDEF_ENTRY_SIZE * i + g::ITEMDEF_ENTRY_REC;
            if rd::<u32>(rec + g::ITEMDEF_REC_TYPE) != g::ITEM_TYPE_WEAPON {
                continue;
            }
            let hash = rd::<u32>(rec + g::ITEMDEF_REC_HASH);
            if g::HIDDEN_WEAPONS.contains(&hash) {
                continue;
            }
            let info = find(hash);
            if info == 0 {
                continue;
            }
            let data = rd::<usize>(info + g::WEAPON_INFO_DATA);
            let group = if data == 0 { 0 } else { rd::<u32>(data + g::WEAPON_DATA_GROUP) };
            let mut name_label = hash;
            label(hash, &mut name_label, 0);
            out.push(WeaponEntry { hash, name_label, group });
        }
        out
    }
}

/// Whether the ped can take the weapon now (it fits, and it doesn't have it already).
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn can_take_weapon(ped: usize, hash: u32) -> bool {
    let inv = inventory(ped);
    let info = game_fn!(g::WEAPON_INFO_FIND, fn(u32) -> usize)(hash);
    inv != 0 && info != 0 && game_fn!(g::INV_CAN_ADD_WEAPON, fn(usize, usize, u8) -> bool)(inv + inv::QUERY, info, 0)
}

/// Shows a short message on screen. `false` if the game's message queue isn't up.
pub fn show_text(text: &str) -> bool {
    // SAFETY: the queue global is pinned by a verified read site.
    let queue = unsafe { rd::<usize>(game_addr(g::UI_MSG_QUEUE)) };
    if queue == 0 {
        return false;
    }
    let mut s: Vec<u8> = text.bytes().filter(|&b| b != 0).take(250).collect();
    s.push(0);
    game_fn!(g::UI_SHOW_TEXT, fn(usize, *const u8))(queue, s.as_ptr());
    true
}

/// Whether the game defines a weapon (by its joaat name hash), whether or not its data is loaded.
pub fn weapon_exists(hash: u32) -> bool {
    // SAFETY: the registry global is pinned by a verified read site.
    let registry = unsafe { rd::<usize>(game_addr(g::ITEMDEF_REGISTRY)) };
    if registry == 0 {
        return false;
    }
    let rec = game_fn!(g::ITEMDEF_FIND, fn(usize, u32) -> usize)(registry, hash);
    // SAFETY: a record the game returned.
    rec != 0 && unsafe { rd::<u32>(rec + g::ITEMDEF_REC_TYPE) } == g::ITEM_TYPE_WEAPON
}

/// The 16-byte handle the game's script functions take for an entity.
///
/// # Safety
/// `ent` must be a live entity.
pub unsafe fn script_handle(ent: usize) -> [u64; 2] {
    let mut h = [0u64; 2];
    game_fn!(g::ENTITY_TO_SCRIPT_HANDLE, fn(usize, *mut [u64; 2], i32))(ent, &mut h, 2);
    h
}

/// A ped's inventory, or 0.
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn inventory(ped: usize) -> usize {
    game_fn!(g::INVENTORY_GET, fn(u32) -> usize)(entity_id(ped))
}

/// The inventory item for a weapon hash, or 0.
///
/// # Safety
/// `inv` must be a live inventory.
pub unsafe fn find_item(inventory: usize, hash: u32) -> usize {
    let c = rd::<usize>(inventory + inv::CONTAINER);
    if plausible(c) {
        let n = rd::<u32>(c + inv::MAP_GROUP_COUNT) as usize;
        let groups = rd::<usize>(c + inv::MAP_GROUPS);
        if (1..=4096).contains(&n) && plausible(groups) {
            for gi in 0..n {
                let grp = groups + gi * inv::MAP_GROUP_SIZE;
                for j in 0..16 {
                    if rd::<u8>(grp + j) >= 0x80 {
                        continue;
                    }
                    let item = rd::<usize>(grp + 16 + j * 24 + 16);
                    if !plausible(item) {
                        continue;
                    }
                    let def = rd::<usize>(item + inv::ITEM_DEF);
                    if plausible(def) && rd::<u32>(def + inv::DEF_HASH) == hash {
                        return item;
                    }
                }
            }
            return 0;
        }
    }
    // No readable map: ask the game.
    let (mut slot, mut mode) = (-1i32, -1i32);
    game_fn!(g::INV_FIND_ITEM_BY_DEF, fn(usize, *const u32, *mut i32, *mut i32) -> usize)(
        inventory + inv::QUERY,
        &hash,
        &mut slot,
        &mut mode,
    )
}

/// Queues a weapon item with `ammo` into an inventory, the way pickups do. Returns whether the
/// inventory accepted the request; the item appears shortly after.
///
/// # Safety
/// `inv` must be a live inventory and `hash` a weapon the game knows.
pub unsafe fn add_weapon_item(inventory: usize, hash: u32, ammo: u32) -> bool {
    let add = game_fn!(g::INV_ADD_WEAPON, fn(usize, *mut u32, *const u8, *const u8));
    let mut req = Block::<{ inv::GIVE_REQ_SIZE }>::new();
    req.put(inv::GIVE_WEAPON_HASH, hash);
    req.put(inv::GIVE_REASON, inv::REASON_PICKUP);
    req.put(inv::GIVE_AMMO, ammo.min(i32::MAX as u32) as i32);
    req.put(inv::GIVE_SLOT_HINT, inv::SLOT_NONE);
    let mut cb = Block::<{ inv::CALLBACK_SIZE }>::new();
    let mut txn = 0u32;
    add(inventory + inv::QUERY, &mut txn, req.ptr(), cb.ptr());
    txn != 0
}

/// A ped's weapon manager, or 0.
unsafe fn weapon_manager(ped: usize) -> usize {
    game_fn!(g::PED_WEAPON_MGR_COMPONENT, fn(u32) -> usize)(entity_id(ped))
}

/// Whether the ped may hold weapons (`None` if it has no weapon manager).
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn weapons_enabled(ped: usize) -> Option<bool> {
    let wm = weapon_manager(ped);
    (wm != 0).then(|| rd::<u8>(wm + g::WEAPON_MGR_ENABLED) & g::WEAPON_MGR_ENABLED_BIT != 0)
}

/// Lets the ped hold weapons, through the game's own setter. Without it no weapon object is created
/// when a weapon is equipped.
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn enable_weapons(ped: usize) {
    let h = script_handle(ped);
    if h[0] != 0 {
        game_fn!(g::PED_SET_WEAPONS_ENABLED, fn(*const [u64; 2], u64))(&h, 1);
    }
}

/// Asks the ped to draw an inventory item into its right hand. Tries the equip component's request
/// first (what works for the local player), then the script equip function. Returns whether the
/// direct request was accepted.
///
/// # Safety
/// `ped` must be a live `CPed` and `item` one of its inventory items.
pub unsafe fn draw_item(ped: usize, item: usize) -> bool {
    let id = entity_id(ped);
    let equip = game_fn!(g::EQUIP_COMPONENT, fn(u32) -> usize)(id);
    let wm = weapon_manager(ped);
    let key = (item + inv::ITEM_KEY) as *const u8;
    if equip != 0 && wm != 0 {
        let mut req = Block::<{ inv::EQUIP_REQ_SIZE }>::new();
        req.put(
            0,
            if rd::<u8>(wm + g::WEAPON_MGR_EQUIP_MODE) & 0x10 != 0 {
                1u32
            } else {
                2u32
            },
        );
        req.put(4, 3u32);
        req.put(0x0D, 1u8);
        req.put(0x0E, 1u8);
        if game_fn!(g::EQUIP_REQUEST, fn(usize, *const u8, u32, *mut u8) -> u8)(equip + inv::EQUIP_TARGET, key, 0, req.ptr()) != 0 {
            return true;
        }
    }
    let (k0, k1) = (rd::<u64>(item + inv::ITEM_KEY), rd::<u64>(item + inv::ITEM_KEY + 8));
    let key4: [u32; 4] = [(k0 >> 32) as u32, k0 as u32, (k1 >> 32) as u32, k1 as u32];
    // (ped, key, a3 = 0, slot = 0, instant = false, force = true, mode = 0)
    game_fn!(g::EQUIP_INVENTORY_WEAPON, fn(usize, *const u32, i32, i32, u8, u8, i32))(ped, key4.as_ptr(), 0, 0, 0, 1, 0);
    false
}

/// The weapon objects in the ped's hands, `[right, left]`, 0 where a hand holds none: the objects
/// the game's accuracy code takes (`Weapon_GetAccuracySpread`).
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn hand_weapon_objects(ped: usize) -> [usize; 2] {
    let wm = weapon_manager(ped);
    if wm == 0 {
        return [0; 2];
    }
    let get = game_fn!(g::EQUIP_SLOTS_GET_WEAPON, fn(usize, u32) -> usize);
    let slots = wm + g::WEAPON_MGR_EQUIP_SLOTS;
    [get(slots, 0), get(slots, 1)]
}

/// The ped's weapon manager component (0 = none), for diagnostics.
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn weapon_manager_of(ped: usize) -> usize {
    weapon_manager(ped)
}

/// Sets the ped's weapon recoil (the reticle's bloom, 0..1) to 0. Returns whether it had one.
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn clear_recoil(ped: usize) -> bool {
    let wm = weapon_manager(ped);
    if wm == 0 {
        return false;
    }
    wr::<f32>(wm + g::WEAPON_MGR_RECOIL, 0.0);
    true
}

/// What the ped holds, as the HUD reads it (0 = nothing). Not always the weapon's own name hash.
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn held_weapon(ped: usize) -> u32 {
    let wm = weapon_manager(ped);
    if wm == 0 {
        return 0;
    }
    let get = game_fn!(g::EQUIP_SLOTS_GET_WEAPON_HASH, fn(usize, u32) -> u32);
    let slots = wm + g::WEAPON_MGR_EQUIP_SLOTS;
    let (a, b) = (get(slots, 0), get(slots, 1));
    if a != b {
        a ^ b
    } else {
        a
    }
}

// --- Wanted level ---------------------------------------------------------------------------------------

/// The ped's wanted component, or 0 (only players have one).
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn wanted_component(ped: usize) -> usize {
    game_fn!(g::WANTED_COMPONENT, fn(u32) -> usize)(entity_id(ped))
}

/// The ped's wanted level (0 without a wanted component).
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn wanted_level(ped: usize) -> u32 {
    let w = wanted_component(ped);
    if w == 0 {
        0
    } else {
        rd::<i32>(w + g::WANTED_CURRENT_LEVEL).clamp(0, g::WANTED_MAX_LEVEL as i32) as u32
    }
}

/// Clears the player's wanted level the way the clear-wanted script command does.
///
/// # Safety
/// `ped` must be a live player `CPed`.
pub unsafe fn clear_wanted_level(ped: usize) {
    game_fn!(g::WANTED_CLEAR_FOR_PLAYER, fn(usize))(ped);
}

/// Sets the ped's wanted level at once, as the set-wanted script command does:
/// `Wanted_SetLevelForPed(ped, level, 1, 1, 1)`. 0 clears thoroughly.
///
/// # Safety
/// `ped` must be a live player `CPed`.
pub unsafe fn set_wanted_level(ped: usize, level: u32) {
    let level = level.min(g::WANTED_MAX_LEVEL) as i32;
    game_fn!(g::WANTED_SET_LEVEL, fn(usize, i32, u8, u8, u8))(ped, level, 1, 1, 1);
}

/// The highest wanted level the game currently allows.
pub fn max_wanted_level() -> u32 {
    // SAFETY: a game global, pinned by the verified setter.
    let v = unsafe { core::ptr::read_volatile(game_addr(g::WANTED_MAX_LEVEL_GLOBAL) as *const i32) };
    v.clamp(0, g::WANTED_MAX_LEVEL as i32) as u32
}

/// Sets the highest wanted level (clamped to the game's maximum, as the script command does).
/// 0 means the player can't become wanted.
pub fn set_max_wanted_level(max: u32) {
    game_fn!(g::WANTED_SET_MAX_LEVEL, fn(i32))(max.min(g::WANTED_MAX_LEVEL) as i32);
}

/// Whether crimes by the ped are ignored (no wanted points). `None` without a wanted component.
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn ignored_by_police(ped: usize) -> Option<bool> {
    let w = wanted_component(ped);
    (w != 0).then(|| rd::<u32>(w + g::WANTED_FLAGS) & g::WANTED_IGNORE_CRIMES != 0)
}

/// Sets or clears the "crimes ignored" flag. Returns `false` without a wanted component.
///
/// # Safety
/// `ped` must be a live `CPed`.
pub unsafe fn set_ignored_by_police(ped: usize, ignored: bool) -> bool {
    let w = wanted_component(ped);
    if w == 0 {
        return false;
    }
    let f = rd::<u32>(w + g::WANTED_FLAGS);
    wr::<u32>(
        w + g::WANTED_FLAGS,
        if ignored {
            f | g::WANTED_IGNORE_CRIMES
        } else {
            f & !g::WANTED_IGNORE_CRIMES
        },
    );
    true
}

// --- The game's vehicle cheat -----------------------------------------------------------------------------

/// Runs the game's vehicle-cheat effect for a model: it loads the model synchronously and queues the
/// vehicle next to the player (it appears shortly after; no handle). It replaces the previous cheat
/// vehicle and marks the profile as having used cheats, like the game's own cheats.
///
/// The model must be a vehicle model the game knows (see [`lookup_model`]).
pub fn cheat_spawn_vehicle(model_hash: u64) {
    game_fn!(g::CHEAT_SPAWN_VEHICLE, fn(u64))(model_hash);
}
