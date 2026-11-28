//! What a mod registers: named actions with default hotkeys.

use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use viper_rt::config::{self, Config, SECTION_KEYS, SECTION_MOD};
use viper_rt::keys::{parse_binding, Chord, Hotkeys};

use crate::menu::MenuHandler;
use crate::{Game, Result};

pub(crate) type ActionFn = Box<dyn FnMut(&Game<'_>) -> Result<()>>;

pub(crate) struct Action {
    pub(crate) name: String,
    pub(crate) default: Option<Chord>,
    pub(crate) run: ActionFn,
}

/// The registration handle `viper::register!` passes to the mod.
pub struct Mod {
    pub(crate) actions: Vec<Action>,
    /// The mod's menu: the index of its open/close action, and the handler.
    pub(crate) menu: Option<(usize, Box<dyn MenuHandler>)>,
    config: Config,
    pub(crate) problems: Vec<String>,
}

impl Mod {
    pub(crate) fn new(config: Config) -> Self {
        Self {
            actions: Vec::new(),
            menu: None,
            config,
            problems: Vec::new(),
        }
    }

    /// Registers an action, run inside the hook when its hotkey is pressed.
    ///
    /// `name` identifies the action in the log and in the config file, where `[keys] name = "..."`
    /// rebinds it (or `"none"` unbinds it). Use lower-case letters, digits and `_`. `key` is the
    /// default binding: a [`Key`](crate::Key) or a [`Chord`] such as `Chord::new(Key::F5).ctrl()`.
    ///
    /// An action returning an error has it logged; [`Error::ModelStreaming`](crate::Error) makes
    /// VIper run the action again shortly.
    pub fn action<F>(&mut self, name: &str, key: impl Into<Chord>, run: F) -> &mut Self
    where
        F: FnMut(&Game<'_>) -> Result<()> + 'static,
    {
        self.add(name, Some(key.into()), Box::new(run))
    }

    /// Registers the mod's menu, opened and closed with `key` (rebindable as `[keys] menu = "..."`).
    /// While it is open, the player's key presses go to the menu (arrows or numpad to move, Enter
    /// to select, Backspace or Escape to go back, letters and digits to search) and no hotkey
    /// action runs. One menu per mod.
    pub fn menu(&mut self, key: impl Into<Chord>, handler: impl MenuHandler + 'static) -> &mut Self {
        if self.menu.is_some() {
            self.problems.push("a second menu was registered; keeping the first".to_string());
            return self;
        }
        let before = self.actions.len();
        self.add("menu", Some(key.into()), Box::new(|_| Ok(())));
        if self.actions.len() > before {
            self.menu = Some((before, Box::new(handler)));
        }
        self
    }

    /// Registers an action with no default hotkey; bind it in the config file.
    pub fn unbound_action<F>(&mut self, name: &str, run: F) -> &mut Self
    where
        F: FnMut(&Game<'_>) -> Result<()> + 'static,
    {
        self.add(name, None, Box::new(run))
    }

    fn add(&mut self, name: &str, default: Option<Chord>, run: ActionFn) -> &mut Self {
        let valid = !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
        if !valid {
            self.problems.push(alloc::format!(
                "action name `{name}` is not lower-case letters, digits and `_`; not registered"
            ));
        } else if self.actions.iter().any(|a| a.name == name) {
            self.problems
                .push(alloc::format!("action `{name}` registered twice; keeping the first"));
        } else {
            self.actions.push(Action {
                name: name.to_string(),
                default,
                run,
            });
        }
        self
    }

    /// A free-form setting from the config's `[mod]` section.
    pub fn setting(&self, key: &str) -> Option<&str> {
        self.config.get(&alloc::format!("{SECTION_MOD}.{key}"))
    }

    /// A `[mod]` setting as a number (decimal or `0x` hex). A malformed value is logged and ignored.
    pub fn setting_u64(&mut self, key: &str) -> Option<u64> {
        let v = self.setting(key)?;
        match config::parse_u64(v) {
            Some(n) => Some(n),
            None => {
                let v = v.to_string();
                self.problems.push(alloc::format!("`mod.{key}` = {v} is not a number; ignored"));
                None
            }
        }
    }

    /// A `[mod]` setting as a boolean. A malformed value is logged and ignored.
    pub fn setting_bool(&mut self, key: &str) -> Option<bool> {
        let v = self.setting(key)?;
        match config::parse_bool(v) {
            Some(b) => Some(b),
            None => {
                let v = v.to_string();
                self.problems.push(alloc::format!("`mod.{key}` = {v} is not true/false; ignored"));
                None
            }
        }
    }

    /// The hotkeys after config overrides, one binding per action (same order), plus complaints.
    /// With `strict`, a `[keys]` entry naming no action of this mod is one of them (not when other
    /// mods share the config).
    pub(crate) fn bindings(&self, strict: bool) -> (Hotkeys, Vec<String>) {
        let mut hk = Hotkeys::new();
        let mut bad = Vec::new();
        let overrides = self.config.section(SECTION_KEYS);
        for a in &self.actions {
            let chord = match overrides.iter().find(|(k, _)| *k == a.name) {
                Some((_, v)) => match parse_binding(v) {
                    Ok(c) => c,
                    Err(e) => {
                        bad.push(alloc::format!("`keys.{}` = {v}: {e}; keeping the default", a.name));
                        a.default
                    }
                },
                None => a.default,
            };
            hk.add(chord);
        }
        for (k, _) in overrides.iter().filter(|_| strict) {
            if !self.actions.iter().any(|a| a.name == *k) {
                bad.push(alloc::format!("`keys.{k}`: no action has that name"));
            }
        }
        for (i, j) in hk.conflicts() {
            bad.push(alloc::format!(
                "`{}` and `{}` share a hotkey; both will run",
                self.actions[i].name,
                self.actions[j].name
            ));
        }
        (hk, bad)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use viper_rt::keys::{Key, KeyState};

    fn with_config(text: &str) -> Mod {
        let (c, p) = Config::parse(text);
        assert!(p.is_empty(), "{p:?}");
        Mod::new(c)
    }

    struct Down(&'static [Key]);
    impl KeyState for Down {
        fn is_down(&self, k: Key) -> bool {
            self.0.contains(&k)
        }
    }

    #[test]
    fn defaults_and_overrides() {
        let mut m = with_config("[keys]\nspawn = \"Ctrl+F5\"\nclear = none\n");
        m.action("spawn", Key::F5, |_| Ok(()))
            .action("give", Key::F6, |_| Ok(()))
            .action("clear", Key::F7, |_| Ok(()));
        m.unbound_action("extra", |_| Ok(()));
        let (mut hk, bad) = m.bindings(true);
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(hk.binding(0), Some(Chord::new(Key::F5).ctrl()));
        assert_eq!(hk.binding(1), Some(Chord::new(Key::F6)));
        assert_eq!(hk.binding(2), None);
        assert_eq!(hk.binding(3), None);
        assert_eq!(hk.poll(&Down(&[Key::F5])), Vec::<usize>::new(), "plain F5 no longer bound");
        assert_eq!(hk.poll(&Down(&[Key::Ctrl, Key::F5, Key::F6])), vec![0]);
    }

    #[test]
    fn bad_overrides_are_reported() {
        let mut m = with_config("keys.spawn = F99\nkeys.nope = F1\nkeys.give = F5\n");
        m.action("spawn", Key::F5, |_| Ok(())).action("give", Key::F6, |_| Ok(()));
        let (hk, bad) = m.bindings(true);
        assert_eq!(hk.binding(0), Some(Key::F5.into()), "default kept");
        assert_eq!(bad.len(), 3, "{bad:?}");
        assert!(bad[0].contains("keys.spawn") && bad[1].contains("keys.nope") && bad[2].contains("share a hotkey"));
    }

    #[test]
    fn other_mods_keys_are_not_complaints() {
        let mut m = with_config("keys.spawn = F99\nkeys.other_mods_action = F1\n");
        m.action("spawn", Key::F5, |_| Ok(()));
        let (_, bad) = m.bindings(false);
        assert_eq!(bad.len(), 1, "only the bad key: {bad:?}");
        assert!(bad[0].contains("keys.spawn"));
    }

    #[test]
    fn names_are_checked() {
        let mut m = with_config("");
        m.action("Spawn Car", Key::F5, |_| Ok(()))
            .action("ok_1", Key::F6, |_| Ok(()))
            .action("ok_1", Key::F7, |_| Ok(()));
        assert_eq!(m.actions.len(), 1);
        assert_eq!(m.problems.len(), 2);
    }

    #[test]
    fn mod_settings() {
        let mut m = with_config("[mod]\nvehicle = 0x10\nflag = yes\nbroken = zz\n");
        assert_eq!(m.setting("vehicle"), Some("0x10"));
        assert_eq!(m.setting_u64("vehicle"), Some(16));
        assert_eq!(m.setting_bool("flag"), Some(true));
        assert_eq!(m.setting_u64("broken"), None);
        assert_eq!(m.setting("missing"), None);
        assert_eq!(m.problems.len(), 1);
    }
}
