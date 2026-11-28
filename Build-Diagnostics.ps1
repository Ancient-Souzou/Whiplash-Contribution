[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
# Use an x64 MSVC developer shell; rust-toolchain.toml selects Rust.
$env:CARGO_PROFILE_DIAG_DEBUG = '0'
$env:CARGO_ENCODED_RUSTFLAGS = @("--remap-path-prefix=$PSScriptRoot=source", "--remap-path-prefix=$env:USERPROFILE=C:\build", "-C", "link-arg=/DEBUG:NONE") -join [char]31
Push-Location -LiteralPath $PSScriptRoot
try {
    cargo build --locked --profile diag -p victory --features diagnostics --bin victory --target x86_64-pc-windows-msvc
    if ($LASTEXITCODE -ne 0) { throw "Build failed: $LASTEXITCODE" }
} finally { Pop-Location }
