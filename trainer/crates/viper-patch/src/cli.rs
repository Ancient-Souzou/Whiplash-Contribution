//! The `mods` command: lists the mods in the mods folder, in link order.
//!
//! (This build has no `store` or `update` commands: the updater, the mod store and the mirror
//! lookup were removed. Mods are DLLs you build yourself and put in the mods folder.)
//!
//! It works on the VIper folder: the folder of the running program (the game folder), or the one
//! given with `--dir`.

use std::path::{Path, PathBuf};

use crate::mods;

pub const HELP: &str = "\
MODS (every .dll in the mods folder next to the game is linked into the game; delete it to remove it):
  mods                       list the mods in the mods folder
  --dir DIR                  the game folder, if not this program's
";

/// The folder of the running program.
pub fn program_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Runs a command if `args` starts with one. `None`: not one of these commands. `Some(code)`:
/// done, with this exit code.
pub fn dispatch(args: &[String]) -> Option<i32> {
    let cmd = args.first()?.as_str();
    if cmd != "mods" {
        return None;
    }
    let mut dir = None;
    let mut it = args[1..].iter();
    while let Some(a) = it.next() {
        if a == "--dir" {
            match it.next() {
                Some(d) => dir = Some(PathBuf::from(d)),
                None => return Some(fail("--dir needs a folder")),
            }
        }
    }
    let dir = dir.unwrap_or_else(program_dir);
    Some(match list_mods(&dir) {
        Ok(()) => 0,
        Err(e) => fail(&e),
    })
}

fn fail(m: &str) -> i32 {
    eprintln!("error: {m}");
    1
}

fn list_mods(dir: &Path) -> Result<(), String> {
    let found = mods::scan(dir)?;
    if found.is_empty() {
        println!("no mods in {} (the built-in trainer is used)", mods::dir(dir).display());
        return Ok(());
    }
    println!("mods in {}, in link order:", mods::dir(dir).display());
    for m in found {
        let file = m.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let settings = if m.config.is_empty() { "" } else { "  + settings" };
        println!("  {file:<32} {:>7} KiB{settings}", m.dll.len().div_ceil(1024));
    }
    Ok(())
}
