# Whiplash contribution: AMD runtime source

An independent source snapshot of the VIctory/AvatarManz-based runtime and modified
optional VIper trainer. This is not an official Whiplash release or a GitHub-linked
upstream fork. Development was AI-assisted.

This repository contains source code. Game files, provider DLLs, saves and prebuilt
executables are not included.

**Start here: [Installation and first run](docs/INSTALL.md).**

## Quick start on Windows

1. Install Rust and Microsoft C++ Build Tools with a Windows SDK; see docs/INSTALL.md.
2. Use **Code -> Download ZIP**, extract it and open the folder containing Cargo.toml.
3. Double-click **Build.bat** and wait for **Build succeeded**.
4. Obtain AMD's signed `amd_fidelityfx_upscaler_dx12.dll`; see docs/INSTALL.md.
5. Double-click **Play.bat**. Enter your game executable path and the folder
   containing that provider DLL when prompted.

Build.bat compiles the runtime; Play.bat launches it with the shared Play preset.
The optional trainer is separate; Play does not install it or copy saves.

Linux/Proton users: community testing reached gameplay. The Windows helpers and
refreshed update have not been validated on Linux. See the Proton notes in docs/INSTALL.md.

## Latest update: November 29

- Dashboard redesign: compact multi-section layout, frame-time and pipeline
  indicators, gameplay averages, configurable placement/scale and optional data
  output. **F1** toggles the panel; **Delete** resets its statistics.
- New fullscreen, splash-display and manual/optional automatic-start code.
  No splash image or music is bundled, and Play keeps automatic start disabled.
- Updated trainer menu/controller handling, aim/recoil camera work, runtime SDK
  and experimental memory-watch support. The trainer remains optional and is
  not installed by Play. Features need independent gameplay validation.
- Reflection and water-pass changes, selective RT-work controls, texture and
  descriptor handling, pipeline cache changes, audio/DSP and shader translation
  work, including additional cross-lane/wave tests. Upstream credits remain in source.
- The Play preset follows the current local configuration, including
  `VICTORY_REFLECT_FIX=1`, `VICTORY_RAY_MISS_WATER=1`, `VICTORY_RT_SKIP_DEAD=0`,
  `VICTORY_RT_SKIP_POSED=1`, and `VICTORY_PRELUDE_RECHECK=0`. The last two remain
  under visual investigation. Disabling the prelude re-check is not a verified
  fix for the reported smeared textures, and earlier texture artifacts may recur.
- Retains the prior default-feature build fixes and portable Windows helpers.

The preset also requests a 16.667 ms frame interval; this does not guarantee
60 FPS. RT remains off in the shared Play setup. `VICTORY_WC_NO_BACK=1` remains
experimental: use `-NoWcNoBack` with the same launch arguments for a controlled
comparison. No universal memory-use or FPS improvement is claimed.

Older downloaded executables/ZIPs do not update automatically. Rebuild this source
before comparing. See [build verification](docs/BUILD-VERIFICATION.txt) and the
[change notes](docs/UPDATE-2026-11-29.md). No new prebuilt executable is published
by this source update. Linux/Proton and gameplay validation are separate.

## Existing fixes and limits

The opt-in unaligned instance-list descriptor work covers staging, per-list and
twin views. Local AMD follow-up no longer showed the original disappearance with
forced-LOD/fade workarounds disabled. This does not repair every streaming/LOD
transition or establish NVIDIA behavior. `VICTORY_CULL_NO_HIZ=1` remains a foliage
depth-test workaround, not a repaired depth pyramid.

LDS initialization/cache corrections and other rendering/memory/guard/journal
changes remain included. Loop-cap folding and the shared descriptor-table cache
remain experimental/off; earlier comparisons did not establish an FPS gain.
RT, lighting/water, distant foliage, long sessions and optional trainer features
need more testing. No stable-release, minimum-RAM or 30 FPS guarantee is established.

Recorded local test PC: i7-13700K, 96 GB RAM, RX 7900 XTX 24 GB, Windows 11 Pro
build 26200. The inherited [upstream README](docs/UPSTREAM.md) covers other
hardware/results and older launchers; use docs/INSTALL.md for this package.

## Repository layout

- **Build.bat / Play.bat**: build and launch entry points.
- **apps/ / crates/**: runtime source and Rust libraries.
- **trainer/**: optional modified trainer source and its build instructions.
- **docs/**: installation guide, technical notes and verification records.
- **scripts/**: PowerShell helpers and inherited launcher scripts.
- **presets/**: shared Play settings and the example TOML configuration.
- **tools/**: repository maintenance (`xtask`) and capture-metadata tools.
- **tests/**: integration fixtures.

Cargo/toolchain files stay at the root for standard Rust and Proton workflows.

## Contents and attribution

Runtime: root Cargo workspace (`apps/`, `crates/`, `tools/xtask/`). Optional trainer:
[trainer](trainer/README.md), with its own build helper/license. Reviewed capture
metadata tools: `tools/rgp/`; no captures or exports are included.

The runtime uses the [GPL license](LICENSE); the trainer retains its
[LGPL license](trainer/LICENSE), and its fonts retain the
[DejaVu license](trainer/crates/viper/menu/DejaVu-LICENSE). Upstream credits and the
[asset policy](docs/asset-policy.md), including the BCPack table exception, apply
to the included components. AI-assisted development used Claude Code, with review
and sharing preparation using Codex.
