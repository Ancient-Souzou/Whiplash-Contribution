# Whiplash contribution: current local AMD source

A sanitized snapshot of the contributor's current VIctory/AvatarManz-based runtime
and modified local VIper trainer source. This repository is an independent source
snapshot, not an official Whiplash build or a GitHub-linked upstream fork.
Runtime build selected: 2026-11-28T11:30:53-06:00 (America/Chicago). Uncommitted source edits
are included. Source and the prebuilt binary are snapshots, not an attestation of
a reproducible source-to-binary build. Source may be newer than the executable.

## Contents

- Runtime Cargo workspace at the repository root (`apps/`, `crates/`, `xtask/`).
- `trainer/`: optional modified local trainer/SDK/runtime/patcher source, with
  its own license and local build helper. Not the original distribution bundle.
- `presets/current-amd.json` and `Launch.ps1`: portable current play configuration.
- `tools/rgp/`: reviewed capture-metadata tools, without captures or exports.
- `docs/SHARING-SNAPSHOT.txt` and `docs/PRIVACY-REPORT.json`: scope and checks.
- `README.upstream.md`: inherited historical documentation, not current results.

## Notable work and status

Unaligned instance-list views: the opt-in AMD descriptor fix covers staging,
per-list and twin views. A local follow-up no longer showed the original
disappearance with the forced-LOD/fade workarounds disabled. This does not fix
all streaming/LOD transitions or establish behavior on NVIDIA.

LDS initialization/cache corrections and current rendering/memory/guard/journal
work are retained. Upstream ports retain their original attribution.
Loop-cap folding is experimental/off: large offline compiler improvements did
not produce an FPS improvement in the tested CPU-bound stationary scene.
The shared descriptor-table cache is experimental/off: the recorded address-
and content-keyed comparisons did not establish a performance improvement.
Foliage depth-test bypass remains an enabled workaround, not a repaired pyramid.
RT, water/lighting, distant foliage, long-session behavior and optional trainer
features need more testing. This is not a stable release or a 30 FPS claim.

Recorded local test PC: i7-13700K, 96 GB RAM, RX 7900 XTX 24 GB, Windows 11 Pro
build 26200. Historical inherited README hardware/results refer to upstream.

## Build and run

Install the toolchain selected by `rust-toolchain.toml` and MSVC x64 C++ tools /
Windows SDK. In an x64 MSVC developer shell run `./Build-Diagnostics.ps1`.
The helper uses locked dependencies, disables PDB output and remaps local build
paths. It was syntax-checked, not run as a new compilation during packaging.
Future build outputs still need their own privacy review before publication.

PowerShell: `./Launch.ps1 -GameExe <your-executable> -FidelityFxDir <your-provider>`.
An optional `-VictoryExe` selects a separately downloaded runtime and `-DataRoot`
selects fresh local cache/state storage. Defaults use the contributor preset:
Series X, FSR 4K performance output, RT off, no frame generation. This differs
from the project's 1440p/RT-on research target. No saves are migrated/copied.
The FSR provider, system runtime dependencies and game files are user-supplied.

For the optional trainer use `trainer/Build-Local.ps1`; see its README. It builds
the trainer mod then the patcher. No trainer/game patch is installed automatically.

## Attribution, privacy and distribution

Runtime derives from VIctory and the AvatarManz fork, with integrated community
changes. Preserve `LICENSE`, source credits and `docs/asset-policy.md` (including
the separately documented BCPack format-table exception). The trainer retains
its LGPL license and DejaVu font licensing. These components are not relicensed
as exclusively the contributor's work. Development was AI-assisted with Claude
Code; review and privacy packaging used Codex.

No original Git history/config, keys, store/publisher, patched game executables,
saves, credentials, captures, machine snapshots, PDBs or dependency caches are
included. A new optional local Git history contains only this sanitized snapshot
and neutral contributor metadata. Public upstream attribution remains.
Compiled runtime downloads belong in Releases; source belongs in this tree.

Packaging integration: xtask/src/policy.rs adds exact-path allowlist entries for
the optional trainer UI/fonts and the reviewed Python helper source. No runtime
or trainer behavior was changed. Asset hashes are recorded in
docs/OPTIONAL-COMPONENT-ASSETS.json. The original BCPack exception is retained.

The asset checker text-size ceiling is raised from 640 to 704 KiB because the
unchanged current shader translator is about 649 KiB. Type, content and encoded-
data checks remain enabled; this is a tooling-only change, not a runtime fix.
