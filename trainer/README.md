# Optional local VIper trainer

This is the modified local trainer source used alongside this VIctory snapshot,
including local menu/game integration and experimental perfect-aim work. It is
not a fresh copy of the original VIper distribution. Current trainer source is
included, including uncommitted changes; not every option is validated.

The updater/launcher/publisher crates are absent from this local workspace.
Original private keys, store directory, publishing workflow/scripts, unused
waypoint store example and original release instructions are excluded. The
remaining workspace, runtime, SDK, layout, patcher and trainer mod sources are
retained. UI sources, built UI movie, fonts and their license are included because
the local build embeds them. No game executable or trainer-patched game is included.

Run `./Build-Local.ps1` from PowerShell in an x64 MSVC developer environment.
This helper builds the local freestanding trainer DLL first, then the patcher
with that DLL/configuration embedded. It never downloads a trainer distribution,
publishes a release, or patches a game automatically. Cargo may obtain locked
Rust dependencies when building. The helper compiled the trainer DLL and patcher during the 2026-11-29 refresh;
no trainer installation or gameplay retest was performed. Preserve the original `LICENSE` (LGPL) and
`crates/viper/menu/DejaVu-LICENSE`; the parent runtime has its separate license.

Perfect aim and camera-kick work remains experimental. Do not present it as a
fully verified feature. Review game-build compatibility before using the patcher
on your own independent copy. The original local game or save is not packaged.

The November 29 source includes menu/controller, runtime SDK, aim/recoil camera
and experimental memory-watch changes. Compilation does not establish that
perfect aim or camera behavior is correct; gameplay testing remains necessary.
