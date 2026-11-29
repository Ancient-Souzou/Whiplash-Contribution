# Installation and first run

These steps compile the Windows runtime; no Rust experience is required.
The trainer is optional and has its own build instructions.

## 1. Install tools once

Install [Rust through rustup](https://rust-lang.org/install), using the default
Windows MSVC options. The repository automatically selects Rust **1.98.1**.
Install [Microsoft C++ Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/).
Select **Desktop development with C++**, the **MSVC x64/x86 tools**, and a
**Windows SDK**. Visual Studio with these components also works. Reopen any
terminal after installation; a separate editor is not required.

## 2. Download and build

Choose **Code -> Download ZIP** on GitHub and extract it. Open the folder with
`Cargo.toml`, `Build.bat` and `Play.bat` (sometimes one folder inside the extraction).
Double-click **Build.bat**. The first build downloads the toolchain/dependencies
and can take several minutes. The helper finds MSVC and the SDK automatically.
Wait for **Build succeeded**. The executable is:

```text
target\x86_64-pc-windows-msvc\diag\victory.exe
```

Alternatively, open PowerShell in the extracted source folder and run:

```powershell
.\scripts\Build-Diagnostics.ps1
```

Warnings alone do not mean failure. If it fails, copy the **first error** and
command, rather than only the final exit-code line. Do not edit Cargo.toml to
make diagnostics a default feature as a workaround.

## 3. Obtain the FidelityFX provider

Download the SDK from the [official AMD FSR SDK releases](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/releases).
The inherited setup references **SDK 2.4.0**. After extracting it, locate:

```text
Kits\FidelityFX\signedbin\amd_fidelityfx_upscaler_dx12.dll
```

The launcher needs the **folder containing that DLL**, not the DLL path itself,
not your graphics-driver folder, and not a Vulkan (`_vk`) provider. For example,
if the file is `D:\Whiplash\fidelityfx\amd_fidelityfx_upscaler_dx12.dll`,
the provider folder is `D:\Whiplash\fidelityfx`.

Game files, provider DLLs and saves are not supplied here. Renaming an unrelated
DLL does not make it compatible. Different provider versions have not been
comprehensively tested with this layer.

## 4. Start with the shared Play preset

Double-click **Play.bat** and paste these paths when asked:

1. Your `game_scarlett_master.exe` file.
2. The folder containing `amd_fidelityfx_upscaler_dx12.dll`.

Do not add quotes in these prompts. Or, from PowerShell in the source folder:

```powershell
.\scripts\Launch.ps1 -GameExe "D:\Game\game_scarlett_master.exe" -FidelityFxDir "D:\Whiplash\fidelityfx"
```

Replace both example paths with yours. Keep quotes when writing a command.
Do not enter the old `<your-provider>` or `<your-executable>` placeholders literally.

The preset selects Series X, 4K FSR performance output, RT off and no frame
generation. It enables the unaligned-list fix, foliage workaround and experimental
write-combined copy-back optimization. It requests a 16.667 ms frame interval,
which does not guarantee 60 FPS. This differs from the project's
1440p/RT-on research target. Use the same preset for meaningful comparisons.

The launcher clears inherited VICTORY settings for this run, applies
`presets/current-amd.json`, and prints the preset hash and key switches.
Shell settings are restored afterward. By default it uses cache/state under
`%LOCALAPPDATA%\Whiplash-Contribution`. It does not migrate saves from another
installation. Add `-DataRoot "D:\WhiplashData"` for another location; keep that
folder outside the source repository and never upload it.

Print preset settings without launching or revealing your game/provider paths:

```powershell
.\scripts\Launch.ps1 -ShowSettings
```

For a controlled comparison, add `-NoWcNoBack` to the same launch command to
disable the new optimization. Report correctness differences as well as FPS.

Building alone does not activate these settings. An old BAT file, a direct
`victory.exe` command, or a third-party launcher profile may use different flags.
The original local Run Test.bat harness is not distributed: it has local paths,
capture locations and changing A/B experiments. The inherited `scripts/play.ps1`
is historical; use root Play.bat or Launch.ps1 for this shared preset.

## Dashboard and optional presentation

**F1** shows/hides the dashboard. **Delete** resets its statistics. Gameplay
averages can wait for loading/settling to finish; an initial waiting indicator is
not an error. Placement, scale and logging controls are described in the source
and [change notes](UPDATE-2026-11-29.md). Fullscreen stretch is enabled by
the Play preset. Splash-display code is included, but no local splash artwork or
music is packaged. Automatic start is off; press the game's start button manually.

The current preset includes experimental reflection/RT-work settings. In
particular, selective posed-work skipping and the disabled texture prelude
re-check need more visual testing. Check water, characters, distant objects and
texture detail; report regressions along with the source/preset hashes.

## Optional build options

```powershell
# Without diagnostics; still writes to the diag output folder:
.\scripts\Build-Diagnostics.ps1 -NoDiagnostics

# Release profile; select the corresponding output when launching:
.\scripts\Build-Diagnostics.ps1 -Profile release
.\scripts\Launch.ps1 -Build release -GameExe "D:\Game\game_scarlett_master.exe" -FidelityFxDir "D:\Whiplash\fidelityfx"
```

`-Offline` works only after dependencies/toolchain are available. Select a separate
reviewed executable using `-VictoryExe "D:\Build\victory.exe"`.
For the optional trainer see [trainer/README.md](../trainer/README.md). The runtime
build and Play helpers never compile it or patch the game.

## Troubleshooting

| Symptom | Next step |
|---|---|
| Cargo not found | Install Rust and reopen the terminal. |
| MSVC, link.exe or kernel32.lib missing | Install C++ tools and the Windows SDK; try an x64 MSVC developer shell. |
| Provider missing | Select the folder with the exact DX12 DLL listed above. |
| Runtime missing | Build first; verify diag versus release and which source folder you opened. |
| host_made, entities or ab feature errors | Download this updated source and rebuild. The initial snapshot had feature-gating bugs. |
| Script blocked | Review the file; for a trusted download use Properties -> Unblock if available. BAT wrappers use a process-scoped execution-policy argument. |
| Exit code 1 | Provide preceding log lines and say whether you stopped it manually. This code alone does not prove a crash. |
| Low FPS/high memory | Record scene, preset hash, frame time, system/process RAM, swap activity and VRAM. |

## Linux and Proton

This is Windows/MSVC source. Community testing reached gameplay under
**GE-Proton11-14-x86_64**. Linux compatibility and this refreshed update have not
been independently validated. The Windows helpers are not Linux shell scripts;
no native Linux build procedure is claimed here.

The supplied `victory-proton` script was read, not executed. A profile selects a
repository/branch and its own `VAR=VALUE` settings. It does not read our JSON
preset automatically. Environment variables already set take priority over the
profile; on AMD it adds its own pipeline-skip default if the profile lacks one.
That Linux/RADV default differs from our Windows preset. Do not blindly replace
it with Windows-specific pipeline workarounds.

For an existing profile named `ancient-souzou`, its documented commands are:

```bash
./victory-proton -p ancient-souzou update
./victory-proton -p ancient-souzou status
./victory-proton -p ancient-souzou run --no-update
```

Read the update output: local modifications, divergent history or network failure
can leave the old checkout in use. Confirm the printed source commit changed.
Its `run` command rebuilds the selected source using release/default features.
The refreshed source fixes that configuration. Building separately with
`build --features diagnostics` does not make the next normal `run` diagnostic:
that command builds again without those feature arguments. Ask the launcher
maintainer to support forwarding them if you need diagnostic instrumentation.

A controlled one-setting comparison supported by this script is:

```bash
VICTORY_JOIN_COPIES=1 ./victory-proton -p ancient-souzou run --no-update
```

This changes only that flag; it does not apply the entire Play preset. Compare
with the same scene/commit and its previous effective value. The original test
log explicitly had JOIN_COPIES off while our preset enabled it. Inspect profile
settings locally and compare with `presets/current-amd.json`; report only relevant
VICTORY settings, not your entire environment. No native Linux build is claimed.
The external launcher may itself change, so these notes describe the supplied
copy rather than every version.

One 16 GB test showed substantial memory pressure and multi-second frames. This
is not a verified minimum-RAM requirement or proof of a leak. Report exact Proton,
Linux/Mesa and runtime commit versions, hardware, profile settings, resolution,
scene, frame time, RAM/swap/VRAM. Redact personal paths and credentials in logs.

The repository layout groups helpers under scripts/, guides under docs/, example
configuration under presets/, and maintenance code under tools/. Build.bat and
Play.bat remain at the repository root; the Proton launcher still finds Cargo.toml
and target outputs there. For older shell commands, use the new scripts/ paths.
