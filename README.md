# Whiplash contribution: sanitized AMD source

An independent source snapshot of our VIctory/AvatarManz-based runtime and modified
optional VIper trainer. This is not an official Whiplash release or a GitHub-linked
upstream fork. Development was AI-assisted.

**Start here: [Installation and first run](INSTALL.md).**

## Quick start on Windows

1. Install Rust and Microsoft C++ Build Tools with a Windows SDK; see INSTALL.md.
2. Use **Code -> Download ZIP**, extract it and open the folder containing Cargo.toml.
3. Double-click **Build.bat** and wait for **Build succeeded**.
4. Obtain AMD's signed `amd_fidelityfx_upscaler_dx12.dll`; see INSTALL.md.
5. Double-click **Play.bat**. Enter your game executable path and the folder
   containing that provider DLL when prompted. These paths are yours, not ours.

The BAT wrappers invoke local PowerShell helpers. Their execution-policy argument
applies only to those processes, not system policy. Game/provider files are
user-supplied. The optional trainer is separate; Play does not install it or copy saves.

Linux/Proton users: community testing reached gameplay, but our Windows helpers
and refreshed update are not Linux-validated. Read the Proton notes in INSTALL.md.

## This update

- Fixes default-feature compilation: pixel probes, title-base tracking and two
  A/B overrides now respect diagnostics. Diagnostics remain optional.
- Includes the newer local write-combined-memory copy-back optimization with
  attribution to MTrv0/VIctory-AMD-UM / Belobug #477. The Play preset enables
  `VICTORY_WC_NO_BACK=1`. This remains experimental: stale CPU readbacks or
  inconsistent overlapping copies are possible. Add `-NoWcNoBack` to Launch.ps1
  with the same other arguments to compare it disabled.
- Adds sampled timings for descriptor-table preparation. Instrumentation has a
  cost; this is not a demonstrated performance improvement on other machines.
- Updates our modified local trainer source. Its camera-block recoil scan is
  disabled because local experiments did not establish a benefit. Perfect aim
  remains experimental.
- Adds beginner setup/troubleshooting, build-tool detection, provider validation,
  active-preset output and an automatic sanitized-tree check.

Older downloaded executables/ZIPs do not update automatically. Rebuild this source
before comparing. See [build verification](docs/BUILD-VERIFICATION.txt) for what
was actually tested. No newly compiled executable is published by this update.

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
build 26200. The inherited [upstream README](README.upstream.md) covers other
hardware/results and older launchers; use INSTALL.md for this package.

## Contents and attribution

Runtime: root Cargo workspace (`apps/`, `crates/`, `xtask/`). Optional trainer:
[trainer](trainer/README.md), with its own build helper/license. Reviewed capture
metadata tools: `tools/rgp/`; no captures or exports are included.

Preserve the runtime GPL license, source credits, trainer LGPL license, DejaVu
font license and [asset policy](docs/asset-policy.md), including the BCPack table
exception. This is not exclusively our original code. AI-assisted development
used Claude Code; review and sharing preparation used Codex.

## Sanitized updates

The working game/build folders remain separate from this sharing tree. No game
binaries, trainer binaries, saves, credentials, original Git metadata/history,
captures, PDBs or dependency caches are included. Public upstream credits remain.

Before each update, review its diff, refresh the source manifest and run
`./Check-Share.ps1`. It rejects excluded files, personal home paths, known local
identity strings, credential patterns and hash mismatches. Automated checks support
review; they cannot guarantee all personal data is detected. Follow
[the update procedure](docs/SHARING-WORKFLOW.txt). Compiled binaries need their own
privacy review; a source privacy pass does not cover arbitrary build outputs.
