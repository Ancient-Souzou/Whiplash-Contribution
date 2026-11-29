//! The game, as actions see it.
//!
//! [`Game`] is a token: actions receive `&Game`, and only the runtime can make one, inside the hook
//! on the game's cheat-input handler, on VIper's home thread (see `runtime`). Every handle ([`Player`], [`Ped`], [`Vehicle`]) borrows from it, so a handle can't
//! be kept past the action that obtained it, and each handle re-checks that its entity still exists
//! before every use.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::marker::PhantomData;
use core::ops::Deref;

use viper_rt::engine::{self, Pool, VehicleParams};
use viper_rt::layout::game::{archetype, damage, vehicle_params, SEAT_DRIVER, WANTED_MAX_LEVEL as MAX_WANTED_LEVEL};
use viper_rt::math::{self, Vec3};

use crate::{Error, Model, Result, Weapon};

/// How long a given weapon may take to appear in the inventory before the draw is abandoned.
const ARM_TIMEOUT_MS: u64 = 6000;
/// How often invincibility is checked and re-applied if the game changed it.
const INVINCIBLE_CHECK_MS: u64 = 1000;
const NO_DAMAGE: [f32; damage::TYPES] = [0.0; damage::TYPES];

/// Work that outlives one action: params the world still points at, weapons waiting to be drawn.
#[derive(Default)]
pub(crate) struct State {
    vehicle_params: Vec<(Box<VehicleParams>, u64)>,
    arming: Vec<Arming>,
    invincible: Option<Invincible>,
    abilities: Abilities,
    world: World,
    teleport: Option<Teleport>,
}

/// World settings a mod holds: missions and other game systems reset them, so they are re-applied.
#[derive(Default)]
struct World {
    clock_frozen: bool,
    weather: Option<u32>,
    time_scale: Option<f32>,
    checked: u64,
}

/// A teleport waiting for the ground under its destination to load.
struct Teleport {
    ped: usize,
    slot: u32,
    x: f32,
    y: f32,
    /// The height the player waits at.
    high: f32,
    since: u64,
}

/// How long a teleport waits for the ground to load before leaving the player where they are.
const TELEPORT_WAIT_MS: u64 = 5000;

/// Player abilities set by a mod, kept on the player's current ped: the game resets some of them
/// (a new ped after a death, ped events), so they are re-applied.
#[derive(Default)]
struct Abilities {
    infinite_ammo: bool,
    infinite_stamina: bool,
    /// Sprint multiplier, when set.
    run: Option<f32>,
    /// The ped they were last applied to, and when.
    ped: usize,
    slot: u32,
    checked: u64,
}

impl Abilities {
    fn any(&self) -> bool {
        self.infinite_ammo || self.infinite_stamina || self.run.is_some()
    }

    /// Applies what is on to `ped` (live).
    unsafe fn apply(&self, ped: usize) {
        if self.infinite_ammo {
            engine::set_infinite_ammo(ped, true);
        }
        if self.infinite_stamina && !engine::infinite_stamina(ped) {
            engine::set_infinite_stamina(ped, true);
        }
        if let Some(m) = self.run {
            engine::set_run_multiplier(ped, m);
        }
    }
}

/// Invincibility as set by a mod: kept on the player's current ped.
struct Invincible {
    ped: usize,
    slot: u32,
    /// The ped's multipliers before, restored when it is switched off.
    saved: [f32; damage::TYPES],
    checked: u64,
}

impl Invincible {
    /// Starts it on `ped` (live), saving the ped's own multipliers.
    unsafe fn apply(ped: usize, slot: u32, now: u64) -> Self {
        let saved = engine::damage_multipliers(ped).unwrap_or([1.0; damage::TYPES]);
        // Already all zero (e.g. switched on twice): restoring that would keep it on.
        let saved = if saved == NO_DAMAGE { [1.0; damage::TYPES] } else { saved };
        engine::set_damage_multipliers(ped, &NO_DAMAGE);
        Self { ped, slot, saved, checked: now }
    }
}

struct Arming {
    ped: usize,
    slot: u32,
    weapon: Weapon,
    since: u64,
}

impl State {
    /// Advances pending work. Called by the runtime on every hook call.
    pub(crate) fn service(&mut self, now: u64) {
        self.keep_invincible(now);
        self.keep_abilities(now);
        self.keep_world(now);
        self.finish_teleport(now);
        while let Some(i) = self
            .vehicle_params
            .iter()
            .position(|(_, t)| now.saturating_sub(*t) >= vehicle_params::KEEP_MS)
        {
            let (p, _) = self.vehicle_params.swap_remove(i);
            p.cleanup();
        }
        self.arming.retain(|a| {
            if Pool::Peds.slot_of(a.ped) != Some(a.slot) {
                return false;
            }
            // SAFETY: the slot check above proves the ped is still the same live ped.
            unsafe {
                let inv = engine::inventory(a.ped);
                if inv == 0 {
                    return false;
                }
                let item = engine::find_item(inv, a.weapon.hash());
                if item == 0 {
                    if now.saturating_sub(a.since) > ARM_TIMEOUT_MS {
                        crate::log!("{} never appeared in the inventory; not drawing it", a.weapon);
                        return false;
                    }
                    return true;
                }
                if engine::weapons_enabled(a.ped) == Some(false) {
                    engine::enable_weapons(a.ped);
                }
                let direct = engine::draw_item(a.ped, item);
                crate::log!("drawing {} ({} request)", a.weapon, if direct { "equip" } else { "script" });
            }
            false
        });
    }
}

impl State {
    /// Re-applies the held world settings about once a second.
    fn keep_world(&mut self, now: u64) {
        let w = &mut self.world;
        if (!w.clock_frozen && w.weather.is_none() && w.time_scale.is_none()) || now.saturating_sub(w.checked) < INVINCIBLE_CHECK_MS {
            return;
        }
        w.checked = now;
        if w.clock_frozen && !engine::clock_frozen() {
            engine::set_clock_frozen(true);
        }
        if let Some(h) = w.weather {
            // Compare indexes: the game may hold a type that stands in for the one asked for.
            if engine::weather_index(h).is_some_and(|i| engine::persisting_weather_index() != Some(i)) {
                engine::set_weather(h);
            }
        }
        if let Some(s) = w.time_scale {
            engine::set_time_scale(s);
        }
    }

    /// Puts a teleported player on the ground once its collision has loaded.
    fn finish_teleport(&mut self, now: u64) {
        let Some(t) = &self.teleport else { return };
        if Pool::Peds.slot_of(t.ped) != Some(t.slot) {
            self.teleport = None;
            return;
        }
        let probe = Vec3::new(t.x, t.y, t.high + 50.0);
        if let Some(z) = engine::ground_z(probe) {
            // SAFETY: the slot check above proved the ped is live.
            unsafe { engine::set_ped_position(t.ped, Vec3::new(t.x, t.y, z + 1.0), true) };
            crate::log!("teleport: on the ground at ({:.1}, {:.1}, {:.1})", t.x, t.y, z + 1.0);
            self.teleport = None;
        } else if now.saturating_sub(t.since) > TELEPORT_WAIT_MS {
            crate::log!("teleport: the ground didn't load in time; staying at height {:.1}", t.high);
            self.teleport = None;
        }
    }

    /// Re-applies the player abilities about once a second, and at once on a new player ped.
    fn keep_abilities(&mut self, now: u64) {
        let a = &mut self.abilities;
        if !a.any() {
            return;
        }
        let ped = engine::local_ped();
        let Some(slot) = Pool::Peds.slot_of(ped) else { return };
        if (ped, slot) != (a.ped, a.slot) || now.saturating_sub(a.checked) >= INVINCIBLE_CHECK_MS {
            // SAFETY: `slot_of` proved `ped` is a live ped.
            unsafe { a.apply(ped) };
            (a.ped, a.slot, a.checked) = (ped, slot, now);
        }
    }

    /// Keeps invincibility on the player: on a new player ped (after a death or a character change)
    /// at once, and about once a second if something reset the multipliers.
    fn keep_invincible(&mut self, now: u64) {
        let Some(inv) = &mut self.invincible else { return };
        let ped = engine::local_ped();
        let Some(slot) = Pool::Peds.slot_of(ped) else { return };
        // SAFETY: `slot_of` proved `ped` is a live ped.
        unsafe {
            if (ped, slot) != (inv.ped, inv.slot) {
                *inv = Invincible::apply(ped, slot, now);
                crate::log!("invincibility applied to the new player ped");
            } else if now.saturating_sub(inv.checked) >= INVINCIBLE_CHECK_MS {
                inv.checked = now;
                if engine::damage_multipliers(ped) != Some(NO_DAMAGE) {
                    engine::set_damage_multipliers(ped, &NO_DAMAGE);
                    crate::log!("invincibility re-applied (the game had changed it)");
                }
            }
        }
    }
}

/// Proof that code runs inside an action, inside the hook, on VIper's home thread. Not `Send`, not `Sync`, and
/// only the runtime creates one.
pub struct Game<'r> {
    state: &'r RefCell<State>,
    now: u64,
    _main_thread: PhantomData<*const ()>,
}

impl<'r> Game<'r> {
    pub(crate) fn new(state: &'r RefCell<State>, now: u64) -> Self {
        Self {
            state,
            now,
            _main_thread: PhantomData,
        }
    }

    /// Shows a short message on screen, the way the game shows its own hints; it stays up for a
    /// time that follows its length.
    pub fn notify(&self, text: &str) -> Result<()> {
        if engine::show_text(text) {
            Ok(())
        } else {
            Err(Error::NotInGame)
        }
    }

    /// The game clock: (hour, minute).
    pub fn clock(&self) -> (u32, u32) {
        engine::clock()
    }

    /// Sets the time of day.
    pub fn set_clock(&self, hour: u32, minute: u32) -> Result<()> {
        if hour >= 24 || minute >= 60 {
            return Err(Error::InvalidArgument("the time is 0:00 to 23:59"));
        }
        engine::set_clock(hour, minute);
        Ok(())
    }

    /// Stops the clock (`true`) or lets it run again. Held until switched off.
    pub fn freeze_clock(&self, frozen: bool) {
        engine::set_clock_frozen(frozen);
        let mut s = self.state.borrow_mut();
        s.world.clock_frozen = frozen;
        s.world.checked = self.now;
    }

    /// Whether the clock is stopped.
    pub fn is_clock_frozen(&self) -> bool {
        engine::clock_frozen()
    }

    /// The weather types the game has: (name hash, name). The name is empty for types VIper doesn't
    /// know a name for.
    pub fn weather_types(&self) -> Vec<(u32, &'static str)> {
        use viper_rt::layout::game::WEATHER_NAMES;
        engine::weather_types()
            .into_iter()
            .map(|h| (h, WEATHER_NAMES.iter().find(|&&(n, _)| n == h).map_or("", |&(_, name)| name)))
            .collect()
    }

    /// Changes the weather now (`hash` from [`Game::weather_types`]) and holds it until
    /// [`Game::clear_weather`].
    pub fn set_weather(&self, hash: u32) -> Result<()> {
        if !engine::set_weather(hash) {
            return Err(Error::InvalidArgument("the game has no such weather"));
        }
        let mut s = self.state.borrow_mut();
        s.world.weather = Some(hash);
        s.world.checked = self.now;
        Ok(())
    }

    /// The weather held with [`Game::set_weather`], if any.
    pub fn held_weather(&self) -> Option<u32> {
        self.state.borrow().world.weather
    }

    /// Lets the weather change by itself again.
    pub fn clear_weather(&self) {
        engine::clear_weather();
        self.state.borrow_mut().world.weather = None;
    }

    /// Slow motion: `Some(scale)` slows the game down (0.05 to 1.0; 0.3 is a common choice), `None`
    /// restores normal speed. Held until switched off.
    pub fn set_slow_motion(&self, scale: Option<f32>) -> Result<()> {
        if let Some(s) = scale {
            if !(0.05..=1.0).contains(&s) {
                return Err(Error::InvalidArgument("the slow-motion scale is 0.05 to 1.0"));
            }
        }
        if !engine::set_time_scale(scale.unwrap_or(1.0)) {
            return Err(Error::Refused("the game is controlling time right now"));
        }
        self.state.borrow_mut().world.time_scale = scale;
        Ok(())
    }

    /// The slow-motion scale set with [`Game::set_slow_motion`], if any.
    pub fn slow_motion(&self) -> Option<f32> {
        self.state.borrow().world.time_scale
    }

    /// The player's map waypoint (x, y), if one is set.
    pub fn waypoint(&self) -> Option<(f32, f32)> {
        engine::waypoint()
    }

    /// Removes the ambient vehicles and people within `radius` metres of the player (not the
    /// player's vehicle, nothing a mission owns). Returns how many (vehicles, people) were removed;
    /// people are removed a few at a time, so repeat for a crowded area.
    pub fn clear_area(&self, radius: f32) -> Result<(u32, u32)> {
        if !(0.0..=500.0).contains(&radius) {
            return Err(Error::InvalidArgument("the radius is 0 to 500 m"));
        }
        let me = self.player()?;
        let ped = me.live()?;
        let keep = me.vehicle()?.map_or(0, |v| v.ptr);
        // SAFETY: `live` checked the ped; `keep` is the player's live vehicle or 0.
        Ok(unsafe { engine::clear_area(engine::position(ped), radius, ped, keep) })
    }

    /// The local player. [`Error::NotInGame`] while there is none.
    pub fn player(&self) -> Result<Player<'_>> {
        let ped = Ped::from_ptr(engine::local_ped()).ok_or(Error::NotInGame)?;
        Ok(Player {
            ped,
            state: self.state,
            now: self.now,
        })
    }

    /// Spawns a vehicle of a loaded vehicle model at `at`, facing `heading` (radians), and returns it.
    ///
    /// If the model isn't streamed in this returns [`Error::ModelStreaming`]; returned from an
    /// action, that makes VIper retry the action until the model is in or `viper.model_wait_ms`
    /// has passed. Models of vehicles around the player are always loaded. For any other model,
    /// [`Game::spawn_vehicle_cheat`] loads it itself.
    pub fn spawn_vehicle(&self, model: Model, at: Vec3, heading: f32) -> Result<Vehicle<'_>> {
        if !at.is_finite() || !heading.is_finite() {
            return Err(Error::InvalidArgument("position and heading must be finite"));
        }
        let info = engine::lookup_model(model.hash()).ok_or(Error::UnknownModel)?;
        if info.kind != archetype::TYPE_VEHICLE {
            return Err(Error::WrongModelKind);
        }
        if !engine::model_loaded(info.id) {
            return Err(Error::ModelStreaming);
        }
        let (ptr, params) = engine::create_vehicle(info.id, at, heading).ok_or(Error::Refused("vehicle creation"))?;
        if let Some(p) = params {
            self.state.borrow_mut().vehicle_params.push((p, self.now));
        }
        let v = Vehicle::from_ptr(ptr).ok_or(Error::Refused("vehicle creation"))?;
        crate::log!("spawned {model} at ({:.1}, {:.1}, {:.1})", at.x, at.y, at.z);
        Ok(v)
    }

    /// The closest vehicle to the player within `max_distance` metres, other than the one the player
    /// is in.
    pub fn nearest_vehicle(&self, max_distance: f32) -> Result<Vehicle<'_>> {
        if max_distance.is_nan() || max_distance < 0.0 {
            return Err(Error::InvalidArgument("max_distance must be >= 0"));
        }
        let me = self.player()?;
        let here = me.position()?;
        let mine = me.vehicle()?.map(|v| v.ptr);
        let mut best: Option<(f32, usize)> = None;
        for v in Pool::Vehicles.live() {
            if Some(v) == mine {
                continue;
            }
            // SAFETY: `live` only lists live pool slots.
            let d = unsafe { engine::position(v) }.distance(here);
            if d <= max_distance && best.is_none_or(|(b, _)| d < b) {
                best = Some((d, v));
            }
        }
        best.and_then(|(_, v)| Vehicle::from_ptr(v)).ok_or(Error::NotFound)
    }

    /// The closest vehicle of `model` to the player within `max_distance` metres, other than the
    /// one the player is in (e.g. the one [`Game::spawn_vehicle_cheat`] just placed).
    pub fn nearest_vehicle_of(&self, model: Model, max_distance: f32) -> Result<Vehicle<'_>> {
        let me = self.player()?;
        let here = me.position()?;
        let mine = me.vehicle()?.map(|v| v.ptr);
        let mut best: Option<(f32, usize)> = None;
        for v in Pool::Vehicles.live() {
            // SAFETY: `live` only lists live pool slots.
            if Some(v) == mine || unsafe { engine::model_of(v) } != model.hash() {
                continue;
            }
            let d = unsafe { engine::position(v) }.distance(here);
            if d <= max_distance && best.is_none_or(|(b, _)| d < b) {
                best = Some((d, v));
            }
        }
        best.and_then(|(_, v)| Vehicle::from_ptr(v)).ok_or(Error::NotFound)
    }

    /// Spawns a vehicle through the game's own vehicle cheat: the game loads the model (even one
    /// that isn't streamed in) and places the vehicle next to the player shortly after this returns.
    ///
    /// Differences from [`Game::spawn_vehicle`]: no handle is returned (the vehicle appears a moment
    /// later), the player is not seated, the previous cheat vehicle is removed, and, like the game's
    /// built-in cheats, it **increments the game's "cheats used" stat**, which may affect
    /// achievements.
    pub fn spawn_vehicle_cheat(&self, model: Model) -> Result<()> {
        let info = engine::lookup_model(model.hash()).ok_or(Error::UnknownModel)?;
        if info.kind != archetype::TYPE_VEHICLE {
            return Err(Error::WrongModelKind);
        }
        self.player()?;
        engine::cheat_spawn_vehicle(model.hash());
        crate::log!("asked the game's vehicle cheat for {model}");
        Ok(())
    }

    /// The highest wanted level the game currently allows (6 by default).
    pub fn max_wanted_level(&self) -> u32 {
        engine::max_wanted_level()
    }

    /// Sets the highest wanted level (0..=6). 0 means nobody can become wanted. Missions may set
    /// their own maximum, which replaces this.
    pub fn set_max_wanted_level(&self, max: u32) -> Result<()> {
        if max > MAX_WANTED_LEVEL {
            return Err(Error::InvalidArgument("the highest wanted level is 6"));
        }
        engine::set_max_wanted_level(max);
        Ok(())
    }
}

/// A ped (person) in the world.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ped<'g> {
    ptr: usize,
    slot: u32,
    _game: PhantomData<&'g ()>,
}

impl Ped<'_> {
    fn from_ptr(ptr: usize) -> Option<Self> {
        if ptr == 0 {
            return None;
        }
        Pool::Peds.slot_of(ptr).map(|slot| Self {
            ptr,
            slot,
            _game: PhantomData,
        })
    }

    /// Whether the ped still exists.
    pub fn is_alive(&self) -> bool {
        Pool::Peds.slot_of(self.ptr) == Some(self.slot)
    }

    fn live(&self) -> Result<usize> {
        if self.is_alive() {
            Ok(self.ptr)
        } else {
            Err(Error::EntityGone)
        }
    }

    pub fn position(&self) -> Result<Vec3> {
        // SAFETY: `live` checked the ped.
        Ok(unsafe { engine::position(self.live()?) })
    }

    /// Heading in radians (0 = north, counter-clockwise).
    pub fn heading(&self) -> Result<f32> {
        Ok(unsafe { engine::heading(self.live()?) })
    }

    /// The point `distance` metres in front of the ped, at its height.
    pub fn ahead(&self, distance: f32) -> Result<Vec3> {
        Ok(self.position()? + math::forward(self.heading()?) * distance)
    }

    /// Moves the ped (instantly).
    pub fn teleport(&self, to: Vec3) -> Result<()> {
        if !to.is_finite() {
            return Err(Error::InvalidArgument("position must be finite"));
        }
        unsafe { engine::set_ped_position(self.live()?, to, true) };
        Ok(())
    }

    /// Turns the ped to face `heading` (radians).
    pub fn set_heading(&self, heading: f32) -> Result<()> {
        if !heading.is_finite() {
            return Err(Error::InvalidArgument("heading must be finite"));
        }
        unsafe { engine::set_ped_heading(self.live()?, math::wrap_angle(heading)) };
        Ok(())
    }

    pub fn model(&self) -> Result<Model> {
        Ok(Model::from_hash(unsafe { engine::model_of(self.live()?) }))
    }

    /// The vehicle the ped is in, if any.
    pub fn vehicle(&self) -> Result<Option<Vehicle<'_>>> {
        Ok(unsafe { engine::ped_vehicle(self.live()?) }.and_then(Vehicle::from_ptr))
    }
}

/// The local player: a [`Ped`] plus what only the player has.
#[derive(Clone, Copy)]
pub struct Player<'g> {
    ped: Ped<'g>,
    state: &'g RefCell<State>,
    now: u64,
}

impl<'g> Deref for Player<'g> {
    type Target = Ped<'g>;
    fn deref(&self) -> &Ped<'g> {
        &self.ped
    }
}

impl core::fmt::Debug for Player<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("Player").field(&self.ped).finish()
    }
}

impl Player<'_> {
    /// Gives the player a weapon with `ammo` rounds and draws it.
    ///
    /// The weapon goes into the inventory the way a pickup does; the draw follows once the item
    /// appears (usually within a moment). Giving a weapon the player has adds the ammo.
    pub fn give_weapon(&self, weapon: Weapon, ammo: u32) -> Result<()> {
        if !engine::weapon_exists(weapon.hash()) {
            return Err(Error::UnknownWeapon);
        }
        let ped = self.live()?;
        // SAFETY: `live` checked the ped.
        unsafe {
            let inv = engine::inventory(ped);
            if inv == 0 {
                return Err(Error::NoInventory);
            }
            let had = engine::find_item(inv, weapon.hash()) != 0;
            if !engine::add_weapon_item(inv, weapon.hash(), ammo) && !had {
                return Err(Error::Refused("the inventory did not take the weapon"));
            }
        }
        self.state.borrow_mut().arming.push(Arming {
            ped,
            slot: self.slot,
            weapon,
            since: self.now,
        });
        crate::log!("gave {weapon} with {ammo} rounds");
        Ok(())
    }

    /// Whether the game lets the player hold weapons now. The game's scripts switch this off in
    /// some places (at home, for instance); with it off no weapon can be drawn. `None` if the
    /// player has no weapon component.
    pub fn weapons_allowed(&self) -> Result<Option<bool>> {
        Ok(unsafe { engine::weapons_enabled(self.live()?) })
    }

    /// The weapon objects in the player's hands, `[right, left]` (0 = none), as the game's own
    /// accuracy code sees them. Addresses, for a mod's patched code to compare with; they change
    /// whenever the player switches weapons.
    pub fn hand_weapon_objects(&self) -> Result<[usize; 2]> {
        Ok(unsafe { engine::hand_weapon_objects(self.live()?) })
    }

    /// The player's ped and weapon manager addresses (diagnostics).
    pub fn addresses(&self) -> Result<(usize, usize)> {
        let ped = self.live()?;
        Ok((ped, unsafe { engine::weapon_manager_of(ped) }))
    }

    /// Empties the player's weapon recoil (the reticle's bloom while firing).
    pub fn clear_recoil(&self) -> Result<()> {
        unsafe { engine::clear_recoil(self.live()?) };
        Ok(())
    }

    /// Lets the player hold weapons again, through the game's own setter (a script may switch it
    /// off again later).
    pub fn allow_weapons(&self) -> Result<()> {
        unsafe { engine::enable_weapons(self.live()?) };
        Ok(())
    }

    /// Puts the player in the driver's seat of `vehicle`, at once.
    pub fn enter(&self, vehicle: &Vehicle<'_>) -> Result<()> {
        let (ped, veh) = (self.live()?, vehicle.live()?);
        if unsafe { engine::seat_ped(ped, veh, SEAT_DRIVER) } {
            Ok(())
        } else {
            Err(Error::Refused("the player can't be seated"))
        }
    }

    /// Makes the player take no damage at all (`true`) or normal damage again (`false`).
    ///
    /// Every hit the game routes through its damage events (gunfire, melee, explosions, fire,
    /// impacts, falls) is dropped: no health lost, no hit reaction, no death. It stays on across
    /// deaths, character changes and missions that reset it (VIper re-applies it within a second)
    /// until switched off, which restores the player's own damage settings. A few scripted kills
    /// set the player dead directly and still work.
    pub fn set_invincible(&self, on: bool) -> Result<()> {
        let ped = self.live()?;
        let mut state = self.state.borrow_mut();
        // SAFETY: `live` checked the ped.
        unsafe {
            match (on, state.invincible.take()) {
                (true, Some(inv)) if (inv.ped, inv.slot) == (ped, self.slot) => state.invincible = Some(inv),
                (true, _) => state.invincible = Some(Invincible::apply(ped, self.slot, self.now)),
                (false, Some(inv)) if (inv.ped, inv.slot) == (ped, self.slot) => {
                    engine::set_damage_multipliers(ped, &inv.saved)
                }
                (false, _) => {
                    if engine::damage_multipliers(ped) == Some(NO_DAMAGE) {
                        engine::set_damage_multipliers(ped, &[1.0; damage::TYPES]);
                    }
                }
            }
        }
        Ok(())
    }

    /// Whether the player has `weapon`.
    pub fn has_weapon(&self, weapon: Weapon) -> Result<bool> {
        let ped = self.live()?;
        // SAFETY: `live` checked the ped.
        unsafe {
            let inv = engine::inventory(ped);
            Ok(inv != 0 && engine::find_item(inv, weapon.hash()) != 0)
        }
    }

    /// Whether the player can take `weapon` now: it can be carried, fits the player's slots, and
    /// the player doesn't have it already.
    pub fn can_take_weapon(&self, weapon: Weapon) -> Result<bool> {
        let ped = self.live()?;
        // SAFETY: `live` checked the ped.
        Ok(unsafe { engine::can_take_weapon(ped, weapon.hash()) })
    }

    /// Teleports the player (on foot) to the map waypoint: high above it at once, then onto the
    /// ground as soon as the game has loaded it (within a few seconds). [`Error::NotFound`] without a
    /// waypoint.
    pub fn teleport_to_waypoint(&self) -> Result<()> {
        let ped = self.live()?;
        let (x, y) = engine::waypoint().ok_or(Error::NotFound)?;
        if self.vehicle()?.is_some() {
            return Err(Error::Refused("get out of the vehicle first"));
        }
        let high = engine::terrain_height(x, y).map_or(1000.0, |h| h + 10.0);
        // SAFETY: `live` checked the ped.
        unsafe { engine::set_ped_position(ped, Vec3::new(x, y, high), true) };
        self.state.borrow_mut().teleport = Some(Teleport { ped, slot: self.slot, x, y, high, since: self.now });
        crate::log!("teleport: to the waypoint at ({x:.1}, {y:.1}), waiting at height {high:.1}");
        Ok(())
    }

    /// Heals the player to full health, getting them up first if they are down.
    /// [`Error::Refused`] if they are already dying.
    pub fn heal(&self) -> Result<()> {
        let ped = self.live()?;
        // SAFETY: `live` checked the ped.
        if unsafe { engine::heal(ped) } {
            Ok(())
        } else {
            Err(Error::Refused("the player is dying"))
        }
    }

    /// Infinite ammo (`true`): shots use no ammo, so weapons never need reloading, and reserve
    /// ammo never runs out. Kept on across deaths and character changes until switched off.
    pub fn set_infinite_ammo(&self, on: bool) -> Result<()> {
        let ped = self.live()?;
        // SAFETY: `live` checked the ped.
        if !unsafe { engine::set_infinite_ammo(ped, on) } {
            return Err(Error::NoInventory);
        }
        self.keep(|a| a.infinite_ammo = on);
        Ok(())
    }

    /// Whether infinite ammo is on (as set with [`Player::set_infinite_ammo`]).
    pub fn has_infinite_ammo(&self) -> bool {
        self.state.borrow().abilities.infinite_ammo
    }

    /// Infinite stamina (`true`): sprinting, swimming and climbing never tire the player. Kept on
    /// until switched off.
    pub fn set_infinite_stamina(&self, on: bool) -> Result<()> {
        let ped = self.live()?;
        // SAFETY: `live` checked the ped.
        unsafe { engine::set_infinite_stamina(ped, on) };
        self.keep(|a| a.infinite_stamina = on);
        Ok(())
    }

    /// Whether the player's stamina never drains.
    pub fn has_infinite_stamina(&self) -> Result<bool> {
        let ped = self.live()?;
        // SAFETY: `live` checked the ped.
        Ok(unsafe { engine::infinite_stamina(ped) })
    }

    /// Sets how fast the player sprints: 1.0 is normal, up to 2.0. Kept until set back to 1.0.
    pub fn set_run_speed(&self, multiplier: f32) -> Result<()> {
        if !(1.0..=2.0).contains(&multiplier) {
            return Err(Error::InvalidArgument("the run speed is 1.0 to 2.0"));
        }
        let ped = self.live()?;
        // SAFETY: `live` checked the ped.
        if !unsafe { engine::set_run_multiplier(ped, multiplier) } {
            return Err(Error::Refused("the player has no player state"));
        }
        self.keep(|a| a.run = (multiplier != 1.0).then_some(multiplier));
        Ok(())
    }

    /// The run speed set with [`Player::set_run_speed`] (1.0 when not set).
    pub fn run_speed(&self) -> f32 {
        self.state.borrow().abilities.run.unwrap_or(1.0)
    }

    fn keep(&self, f: impl FnOnce(&mut Abilities)) {
        let mut state = self.state.borrow_mut();
        let a = &mut state.abilities;
        f(a);
        (a.ped, a.slot, a.checked) = (self.ptr, self.slot, self.now);
    }

    /// Whether the player takes no damage (set with [`Player::set_invincible`], or by the game).
    pub fn is_invincible(&self) -> Result<bool> {
        let ped = self.live()?;
        // SAFETY: `live` checked the ped.
        Ok(unsafe { engine::damage_multipliers(ped) } == Some(NO_DAMAGE))
    }

    /// The current wanted level (0 = none, up to 6).
    pub fn wanted_level(&self) -> Result<u32> {
        let ped = self.live()?;
        Ok(unsafe { engine::wanted_level(ped) })
    }

    /// Sets the wanted level (0..=6), at once. Raising it above the current maximum raises the
    /// maximum. 0 clears it thoroughly, including the police's tasks on the player. Raising has no
    /// effect while the player is ignored by the police.
    pub fn set_wanted_level(&self, level: u32) -> Result<()> {
        if level > MAX_WANTED_LEVEL {
            return Err(Error::InvalidArgument("the highest wanted level is 6"));
        }
        let ped = self.live()?;
        unsafe { engine::set_wanted_level(ped, level) };
        Ok(())
    }

    /// Clears the wanted level, the way the game's clear-wanted script command does.
    pub fn clear_wanted_level(&self) -> Result<()> {
        let ped = self.live()?;
        unsafe { engine::clear_wanted_level(ped) };
        Ok(())
    }

    /// Whether the police ignore the player's crimes.
    pub fn ignored_by_police(&self) -> Result<bool> {
        let ped = self.live()?;
        unsafe { engine::ignored_by_police(ped) }.ok_or(Error::Refused("the player has no wanted state"))
    }

    /// Makes the police ignore (or stop ignoring) the player's crimes: crimes add no wanted level.
    /// A wanted level the player already has stays.
    pub fn set_ignored_by_police(&self, ignored: bool) -> Result<()> {
        let ped = self.live()?;
        if unsafe { engine::set_ignored_by_police(ped, ignored) } {
            Ok(())
        } else {
            Err(Error::Refused("the player has no wanted state"))
        }
    }

    /// "Never wanted": on, it clears the wanted level, sets the highest wanted level to 0 and makes
    /// the police ignore the player's crimes; off, it restores the maximum (6) and the police's
    /// attention. A mission that sets its own wanted level or maximum overrides it; switch it on
    /// again afterwards.
    pub fn never_wanted(&self, on: bool) -> Result<()> {
        let ped = self.live()?;
        unsafe {
            if on {
                engine::clear_wanted_level(ped);
            }
            engine::set_max_wanted_level(if on { 0 } else { MAX_WANTED_LEVEL });
        }
        self.set_ignored_by_police(on)
    }
}

/// A vehicle in the world.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Vehicle<'g> {
    ptr: usize,
    slot: u32,
    _game: PhantomData<&'g ()>,
}

impl Vehicle<'_> {
    /// An identity that outlives this handle: the vehicle's address and pool slot (with its
    /// generation, so a later vehicle in the same slot has another). For remembering vehicles
    /// across calls; compare with a later vehicle's `id`.
    pub fn id(&self) -> (usize, u32) {
        (self.ptr, self.slot)
    }

    fn from_ptr(ptr: usize) -> Option<Self> {
        if ptr == 0 {
            return None;
        }
        Pool::Vehicles.slot_of(ptr).map(|slot| Self {
            ptr,
            slot,
            _game: PhantomData,
        })
    }

    /// Whether the vehicle still exists.
    pub fn is_alive(&self) -> bool {
        Pool::Vehicles.slot_of(self.ptr) == Some(self.slot)
    }

    fn live(&self) -> Result<usize> {
        if self.is_alive() {
            Ok(self.ptr)
        } else {
            Err(Error::EntityGone)
        }
    }

    pub fn position(&self) -> Result<Vec3> {
        Ok(unsafe { engine::position(self.live()?) })
    }

    pub fn heading(&self) -> Result<f32> {
        Ok(unsafe { engine::heading(self.live()?) })
    }

    /// Moves the vehicle (instantly), through the entity's own `SetPosition` virtual (the slot
    /// peds use; the same base-class slot).
    pub fn teleport(&self, to: Vec3) -> Result<()> {
        if !to.is_finite() {
            return Err(Error::InvalidArgument("position must be finite"));
        }
        unsafe { engine::set_ped_position(self.live()?, to, true) };
        Ok(())
    }

    /// Turns the vehicle to face `heading` (radians), through its own `SetHeading` virtual
    /// (`CVEHICLE_SET_HEADING` in the layout).
    pub fn set_heading(&self, heading: f32) -> Result<()> {
        if !heading.is_finite() {
            return Err(Error::InvalidArgument("heading must be finite"));
        }
        unsafe { engine::set_ped_heading(self.live()?, math::wrap_angle(heading)) };
        Ok(())
    }

    pub fn model(&self) -> Result<Model> {
        Ok(Model::from_hash(unsafe { engine::model_of(self.live()?) }))
    }

    /// Repairs the vehicle fully and cleans it, the way the game's own repair does. The repair
    /// shows on the next frame.
    pub fn repair(&self) -> Result<()> {
        // SAFETY: `live` checked the vehicle.
        unsafe { engine::repair_vehicle(self.live()?) };
        Ok(())
    }

    /// Puts the vehicle back on its wheels on the ground, keeping its heading.
    pub fn flip_upright(&self) -> Result<()> {
        // SAFETY: `live` checked the vehicle.
        if unsafe { engine::flip_upright(self.live()?) } {
            Ok(())
        } else {
            Err(Error::Refused("this kind of vehicle can't be flipped"))
        }
    }

    /// Sends the vehicle forward at `speed` metres per second (e.g. 40.0 for about 145 km/h).
    pub fn boost(&self, speed: f32) -> Result<()> {
        if !speed.is_finite() || !(0.0..=150.0).contains(&speed) {
            return Err(Error::InvalidArgument("the speed is 0 to 150 m/s"));
        }
        // SAFETY: `live` checked the vehicle.
        if unsafe { engine::set_forward_speed(self.live()?, speed) } {
            Ok(())
        } else {
            Err(Error::Refused("the vehicle has no physics"))
        }
    }

    /// Makes the vehicle take no damage (`true`) or normal damage again (`false`). The game keeps
    /// the setting for as long as the vehicle exists.
    pub fn set_invincible(&self, on: bool) -> Result<()> {
        let bits = if on { viper_rt::layout::game::VEH_DAMAGE_PROOF_ALL } else { 0 };
        // SAFETY: `live` checked the vehicle.
        if unsafe { engine::set_vehicle_damage_proof(self.live()?, bits) } {
            Ok(())
        } else {
            Err(Error::Refused("the vehicle has no damage state"))
        }
    }

    /// Whether the vehicle takes no damage.
    pub fn is_invincible(&self) -> Result<bool> {
        // SAFETY: `live` checked the vehicle.
        Ok(unsafe { engine::vehicle_damage_proof(self.live()?) } == Some(viper_rt::layout::game::VEH_DAMAGE_PROOF_ALL))
    }
}
