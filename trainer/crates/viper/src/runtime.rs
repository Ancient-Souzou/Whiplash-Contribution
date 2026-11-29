//! The dispatcher behind the hook. VIper hooks the game's cheat-input handler to run trainer
//! actions: on the first call it sets up, then on every call it reads the keyboard, detects hotkey
//! presses and runs the actions they are bound to, before the handler itself runs.
//!
//! **Threads.** The game runs the cheat-input handler as a job on any of its worker threads (about
//! eight; measured in the game), about 30 times a second in all. Engine calls are made on one of
//! them at a time, the *home* thread: presses seen on other threads are queued and run on its next
//! call. When the home thread hasn't called for [`HOME_STALE_MS`], the next thread to call becomes
//! home, so presses don't wait while the game schedules the job elsewhere. A queued press is dropped
//! only if no thread calls for [`QUEUED_PRESS_MAX_AGE_MS`] (e.g. while the game loads).

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{RefCell, UnsafeCell};
use core::sync::atomic::{AtomicBool, Ordering};

use viper_rt::config::{Config, Settings};
use viper_rt::keys::{self, Hotkeys, Key, KeyPresses, KeyState};
use viper_rt::ui;
use viper_rt::layout::Link;
use viper_rt::{link, log, sys};

use crate::game::State;
use crate::menu::{Event, Input, Menu, MenuHandler, Row, RowKind, View};
use crate::{Error, Game, Mod};

/// The menu movie (see `menu/Menu.hx`).
static MENU_MOVIE: &[u8] = include_bytes!("../menu/menu.gfx");

const CONFIG_FILE: &str = "viper.toml";
const LOG_FILE: &str = "viper.log";
const MAX_CONFIG_FILE: usize = 64 * 1024;
/// A press queued on another thread is dropped if the home thread doesn't come by within this.
pub const QUEUED_PRESS_MAX_AGE_MS: u64 = 2000;
/// How many home-thread moves get a log line.
const HOME_MOVES_LOGGED: u32 = 5;
/// If the home thread hasn't called for this long, the next thread to call becomes home.
pub const HOME_STALE_MS: u64 = 500;
/// How many distinct foreign thread ids get a log line.
const FOREIGN_THREADS_LOGGED: usize = 8;

/// Which calls may touch the engine: only those on the home thread.
pub(crate) struct ThreadGate {
    home: u32,
    /// When the home thread last called.
    home_seen: u64,
    /// How many times the home thread moved (for the log).
    pub(crate) moves: u32,
    /// `(action, pressed at ms)` seen on other threads.
    queued: Vec<(usize, u64)>,
    foreign_seen: Vec<u32>,
}

/// What a call should do.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Admit {
    /// On the home thread: run these actions (queued ones first) and service pending work.
    Run(Vec<usize>),
    /// On another thread: don't touch the engine. `new_thread` is set the first time a thread id is
    /// seen (up to a limit), for the log.
    Defer { new_thread: bool },
}

impl ThreadGate {
    pub(crate) fn new(home: u32) -> Self {
        Self {
            home,
            home_seen: 0,
            moves: 0,
            queued: Vec::new(),
            foreign_seen: Vec::new(),
        }
    }

    pub(crate) fn admit(&mut self, thread: u32, now: u64, fired: Vec<usize>) -> (Admit, usize) {
        let mut dropped = 0;
        if thread != self.home && now.saturating_sub(self.home_seen) > HOME_STALE_MS {
            // The game stopped running the handler on the home thread (it schedules the job on any
            // worker): this thread takes over, so presses don't wait.
            self.home = thread;
            self.moves += 1;
        }
        if thread == self.home {
            self.home_seen = now;
        }
        if thread != self.home {
            for i in fired {
                if !self.queued.iter().any(|&(q, _)| q == i) {
                    self.queued.push((i, now));
                }
            }
            let new_thread = !self.foreign_seen.contains(&thread) && self.foreign_seen.len() < FOREIGN_THREADS_LOGGED;
            if new_thread {
                self.foreign_seen.push(thread);
            }
            return (Admit::Defer { new_thread }, dropped);
        }
        let mut run = Vec::new();
        for (i, at) in self.queued.drain(..) {
            if now.saturating_sub(at) > QUEUED_PRESS_MAX_AGE_MS {
                dropped += 1;
            } else if !run.contains(&i) {
                run.push(i);
            }
        }
        for i in fired {
            if !run.contains(&i) {
                run.push(i);
            }
        }
        (Admit::Run(run), dropped)
    }
}

struct Runtime {
    m: Mod,
    hotkeys: Hotkeys,
    settings: Settings,
    gate: ThreadGate,
    state: RefCell<State>,
    /// Actions waiting for a model: `(action index, first attempt ms)`.
    retries: Vec<(usize, u64)>,
    menu: Option<MenuRuntime>,
}

enum Phase {
    Uninit,
    Running(Box<Runtime>),
    Off,
}

/// Only touched inside the hook, by one thread at a time: `BUSY` keeps out concurrent and
/// re-entrant calls (its acquire/release orders the accesses).
struct MainThread(UnsafeCell<Phase>);
unsafe impl Sync for MainThread {}

static PHASE: MainThread = MainThread(UnsafeCell::new(Phase::Uninit));
static BUSY: AtomicBool = AtomicBool::new(false);

/// Entry from the hook. `register` is the mod's registration function.
///
/// # Safety
/// `link` must be the mod's exported link block; call only from the hook entry.
pub unsafe fn dispatch(link: *const Link, register: fn(&mut Mod), name: &str, version: &str) {
    if BUSY.swap(true, Ordering::Acquire) {
        return; // another thread is inside, or re-entered from inside an action
    }
    let phase = &mut *PHASE.0.get();
    match phase {
        Phase::Uninit => {
            link::install(link);
            *phase = init(register, name, version);
        }
        Phase::Running(rt) => rt.step(sys::now_ms()),
        Phase::Off => {}
    }
    BUSY.store(false, Ordering::Release);
}

fn init(register: fn(&mut Mod), name: &str, version: &str) -> Phase {
    if !link::is_linked() {
        // A mod image that was never patched in: stay out of the way.
        return Phase::Off;
    }
    let mut problems: Vec<String> = Vec::new();
    let (mut cfg, p) = Config::parse(core::str::from_utf8(link::config_text()).unwrap_or(""));
    problems.extend(p.iter().map(|p| alloc::format!("embedded config {p}")));
    let dir = sys::exe_dir();
    let file = sys::read_file(&sys::WidePath::join(&[&dir], CONFIG_FILE), MAX_CONFIG_FILE);
    if let Some(text) = &file {
        let (c, p) = Config::parse(&String::from_utf8_lossy(text));
        problems.extend(p.iter().map(|p| alloc::format!("{CONFIG_FILE} {p}")));
        cfg.merge(c);
    }
    let (settings, bad) = Settings::from_config(&cfg);
    problems.extend(bad);
    // One of several mods: each logs to its own file, `mods\<name>.log`.
    let (index, count) = link::slot();
    let log_path = if count > 1 {
        sys::WidePath::join(&[&dir], &alloc::format!("mods\\{name}.log"))
    } else {
        sys::WidePath::join(&[&dir], LOG_FILE)
    };
    log::init(settings.log_file.then_some(&log_path));
    crate::log!(
        "GTA VI Trainer (VIper {}) running {name} {version} (mod {} of {count}); game timestamp {:#010x}",
        env!("CARGO_PKG_VERSION"),
        index + 1,
        link::game_timestamp()
    );
    crate::log!(
        "config: embedded {} bytes, {CONFIG_FILE} {}",
        link::config_text().len(),
        if file.is_some() { "read" } else { "not found" }
    );
    if !settings.enabled {
        crate::log!("viper.enabled = false: not running any actions");
        return Phase::Off;
    }

    let mut m = Mod::new(cfg);
    register(&mut m);
    problems.append(&mut m.problems);
    // viper.toml is read by every mod: with others linked, `[keys]` lines for their actions are
    // not this mod's mistakes.
    let (hotkeys, bad) = m.bindings(count == 1);
    problems.extend(bad);
    for p in &problems {
        crate::log!("config: {p}");
    }
    for (i, a) in m.actions.iter().enumerate() {
        match hotkeys.binding(i) {
            Some(c) => crate::log!("action `{}` on {c}", a.name),
            None => crate::log!("action `{}` (unbound)", a.name),
        }
    }
    let home = sys::thread_id();
    crate::log!("running actions on thread {home} (the thread of the first cheat-input call)");
    let mut m = m;
    let menu = m.menu.take();
    Phase::Running(Box::new(Runtime {
        m,
        hotkeys,
        settings,
        gate: ThreadGate::new(home),
        state: RefCell::new(State::default()),
        retries: Vec::new(),
        menu: menu.map(|(index, handler)| MenuRuntime {
            index,
            handler,
            menu: Menu::new(),
            presses: KeyPresses::new(),
            queued: Vec::new(),
            movie: None,
            failed: false,
            shown: None,
            told_open: false,
        }),
    }))
}

impl Runtime {
    fn step(&mut self, now: u64) {
        // Reading the key table is safe on any thread; edges are tracked here, so it doesn't matter
        // how often the handler runs per keyboard update.
        let table = keys::read_game_keyboard();
        let mut fired = self.hotkeys.poll_at(&table, now);
        if let Some(mr) = &mut self.menu {
            if mr.menu.is_open() {
                // The menu takes the keyboard: collect its presses (on any thread), and let only the
                // menu's own key through as a hotkey.
                let shift = table.is_down(Key::Shift);
                mr.queued.extend(mr.presses.poll(&table, now).into_iter().map(|k| (k, shift)));
                fired.retain(|&i| i == mr.index);
            }
        }
        let thread = sys::thread_id();
        let moves = self.gate.moves;
        let (admit, dropped) = self.gate.admit(thread, now, fired);
        if self.gate.moves != moves && self.gate.moves <= HOME_MOVES_LOGGED {
            crate::log!("actions now run on thread {thread} (the previous one stopped calling)");
        }
        if dropped > 0 {
            crate::log!("dropped {dropped} hotkey press(es) queued on another thread for over {QUEUED_PRESS_MAX_AGE_MS} ms");
        }
        let run = match admit {
            Admit::Defer { new_thread } => {
                if new_thread {
                    crate::log!("the cheat-input handler also ran on thread {thread}; presses seen there are queued for the home thread");
                }
                return;
            }
            Admit::Run(run) => run,
        };

        self.state.borrow_mut().service(now);
        let retries = core::mem::take(&mut self.retries);
        for (i, since) in retries {
            self.run(i, since, now);
        }
        let menu_index = self.menu.as_ref().map(|mr| mr.index);
        for i in run {
            if Some(i) == menu_index {
                self.toggle_menu(now);
            } else if self.menu.as_ref().is_some_and(|mr| mr.menu.is_open()) {
                // A press queued before the menu opened.
            } else if !self.retries.iter().any(|&(r, _)| r == i) {
                self.run(i, now, now);
            }
        }
        self.drive_menu(now);
        if let Some(mr) = &mut self.menu {
            let game = Game::new(&self.state, now);
            mr.handler.tick(&game, mr.menu.is_open());
            let open = mr.menu.is_open();
            if open != mr.told_open {
                mr.told_open = open;
                crate::log!("{}", if open { "menu: open" } else { "menu: closed" });
            }
        }
    }

    fn toggle_menu(&mut self, now: u64) {
        let Some(mr) = &mut self.menu else { return };
        if mr.menu.is_open() {
            mr.menu.close();
            return;
        }
        let game = Game::new(&self.state, now);
        if mr.failed {
            // The menu can't be drawn: don't let an invisible menu take the keyboard.
            crate::log!("menu: not opened, it can't be shown (see the earlier `menu:` line)");
            let _ = game.notify("GTA VI Trainer: the menu can't be shown in this game build");
            return;
        }
        match mr.handler.open(&game) {
            Ok(page) => {
                mr.menu.open(page);
                mr.presses.sync(&keys::read_game_keyboard());
                mr.queued.clear();
            }
            Err(e) => crate::log!("menu: can't open: {e}"),
        }
    }

    /// Applies the menu's queued key presses and shows the result.
    fn drive_menu(&mut self, now: u64) {
        let Some(mr) = &mut self.menu else { return };
        let MenuRuntime { handler, menu, queued, .. } = mr;
        for (key, shift) in core::mem::take(queued) {
            let Some(input) = Input::from_key(key, shift) else { continue };
            match menu.input(input) {
                None | Some(Event::Closed) => {}
                Some(event) => {
                    let game = Game::new(&self.state, now);
                    if let Err(e) = handler.event(&game, menu, event) {
                        crate::log!("menu: {e}");
                    }
                }
            }
            if !menu.is_open() {
                break;
            }
        }
        mr.render();
    }

    /// Runs action `i`, first attempted at `since`.
    fn run(&mut self, i: usize, since: u64, now: u64) {
        let game = Game::new(&self.state, now);
        let a = &mut self.m.actions[i];
        match (a.run)(&game) {
            Ok(()) => {
                if since != now {
                    crate::log!("action `{}` done after waiting {} ms", a.name, now - since);
                }
            }
            Err(Error::ModelStreaming) if now.saturating_sub(since) < self.settings.model_wait_ms => {
                if since == now {
                    crate::log!("action `{}`: waiting for a model to stream in", a.name);
                }
                self.retries.push((i, since));
            }
            Err(Error::ModelStreaming) => crate::log!("action `{}` failed: {}", a.name, Error::ModelNotLoaded),
            Err(e) => crate::log!("action `{}` failed: {e}", a.name),
        }
    }
}

/// A mod's menu while the game runs.
struct MenuRuntime {
    /// The index of the action that opens and closes it.
    index: usize,
    handler: Box<dyn MenuHandler>,
    menu: Menu,
    presses: KeyPresses,
    /// Presses seen while open, `(key, shift held)`, applied on the home thread.
    queued: Vec<(Key, bool)>,
    movie: Option<ui::Movie>,
    /// The movie couldn't be created; the menu works but isn't shown.
    failed: bool,
    /// What the movie shows now (`None`: hidden).
    shown: Option<View>,
    /// Whether the menu was open when last told (`menu: open` / `menu: closed` in the log, which
    /// the VIctory runtime reads to let a controller drive the menu).
    told_open: bool,
}

impl MenuRuntime {
    /// Brings the movie up to date with the menu.
    fn render(&mut self) {
        let view = self.menu.view();
        if view == self.shown || self.failed {
            return;
        }
        if view.is_some() && self.movie.is_none() {
            // SAFETY: on the home thread, inside the hook.
            // Each linked mod has its own scene and movie name.
            let (slot, count) = link::slot();
            let name = if count > 1 { alloc::format!("viper_menu_{slot}") } else { "viper_menu".into() };
            match unsafe { ui::Movie::create(MENU_MOVIE, &name, slot) } {
                Ok(m) => {
                    crate::log!("menu: movie loaded (view {:.0}x{:.0})", m.extent.0, m.extent.1);
                    self.movie = Some(m);
                }
                Err(e) => {
                    crate::log!("menu: can't be shown: {e}");
                    self.failed = true;
                    // An invisible menu would still take the keyboard: close it.
                    self.menu.close();
                    return;
                }
            }
        }
        let Some(movie) = &mut self.movie else { return };
        if view.is_some() && !movie.on_screen() {
            if !movie.ready() {
                return; // the game runs the movie's first frame first: try again next call
            }
            match movie.show() {
                Ok(()) => crate::log!("menu: on screen"),
                Err(e) => {
                    crate::log!("menu: can't be shown: {e}");
                    self.failed = true;
                    self.menu.close();
                    return;
                }
            }
        }
        let done = match &view {
            Some(v) => {
                let counter = alloc::format!("{}/{}", v.position, v.count);
                let rows = encode_rows(&v.rows);
                let highlighted = v.highlighted.map_or(-1, |h| h as i32);
                movie.invoke(
                    "root.viper_set",
                    &[
                        ui::Arg::Str(&v.title),
                        v.search.as_deref().map_or(ui::Arg::Null, ui::Arg::Str),
                        ui::Arg::Str(&counter),
                        ui::Arg::Str(&rows),
                        ui::Arg::Int(highlighted),
                        ui::Arg::Str(&v.description),
                    ],
                )
            }
            None => movie.invoke("root.viper_hide", &[]),
        };
        match done {
            // Not ready yet (the game runs the movie's first frame first): try again next call.
            None => {}
            Some(ok) => {
                if !ok {
                    crate::log!("menu: the movie didn't take the update");
                } else if self.shown.is_none() && view.is_some() {
                    crate::log!("menu: shown");
                }
                self.shown = view;
            }
        }
    }
}

/// The rows as the movie takes them: one per line, `kind \t label \t detail`.
fn encode_rows(rows: &[Row]) -> String {
    let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
    let mut out = String::new();
    for (i, r) in rows.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(match r.kind {
            RowKind::Action => "a",
            RowKind::Submenu => "s",
            RowKind::Toggle(false) => "0",
            RowKind::Toggle(true) => "1",
        });
        out.push('\t');
        out.push_str(&clean(&r.label));
        out.push('\t');
        out.push_str(&clean(&r.detail));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_thread_runs_presses_at_once() {
        let mut g = ThreadGate::new(7);
        assert_eq!(g.admit(7, 0, vec![1, 0]), (Admit::Run(vec![1, 0]), 0));
        assert_eq!(g.admit(7, 1, vec![]), (Admit::Run(vec![]), 0));
    }

    #[test]
    fn other_threads_queue_for_the_home_thread() {
        let mut g = ThreadGate::new(7);
        assert_eq!(g.admit(9, 100, vec![2]), (Admit::Defer { new_thread: true }, 0));
        assert_eq!(
            g.admit(9, 110, vec![2, 3]),
            (Admit::Defer { new_thread: false }, 0),
            "a repeat isn't queued twice"
        );
        assert_eq!(
            g.admit(7, 120, vec![3, 4]),
            (Admit::Run(vec![2, 3, 4]), 0),
            "queued first, no duplicates"
        );
        assert_eq!(g.admit(7, 130, vec![]), (Admit::Run(vec![]), 0), "the queue is emptied");
    }

    #[test]
    fn a_quiet_home_thread_hands_over() {
        let mut g = ThreadGate::new(1);
        assert_eq!(g.admit(1, 100, vec![]).0, Admit::Run(vec![]));
        assert_eq!(g.admit(2, 300, vec![5]).0, Admit::Defer { new_thread: true }, "home seen recently");
        assert_eq!(g.admit(3, 100 + HOME_STALE_MS + 1, vec![]).0, Admit::Run(vec![5]), "takes over, runs the queue");
        assert_eq!(g.moves, 1);
        assert!(matches!(g.admit(1, 700, vec![]).0, Admit::Defer { .. }), "the old home is foreign now");
    }

    #[test]
    fn stale_queued_presses_are_dropped() {
        // Only when no thread at all calls for that long (e.g. while the game loads).
        let mut g = ThreadGate::new(1);
        g.admit(1, 0, vec![]);
        g.admit(2, 0, vec![0]);
        assert_eq!(g.admit(1, QUEUED_PRESS_MAX_AGE_MS + 1, vec![1]), (Admit::Run(vec![1]), 1));
    }

    #[test]
    fn foreign_thread_logging_is_bounded() {
        let mut g = ThreadGate::new(0);
        let new: usize = (1..=20)
            .filter(|&t| g.admit(t, 0, vec![]).0 == Admit::Defer { new_thread: true })
            .count();
        assert_eq!(new, FOREIGN_THREADS_LOGGED);
    }
}
