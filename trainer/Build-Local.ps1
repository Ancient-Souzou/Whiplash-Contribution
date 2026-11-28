[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
# Run in an x64 MSVC developer shell. Builds only the local trainer and patcher.
$root = $PSScriptRoot
$mod = Join-Path $root 'mods/examples/trainer'
$target = 'x86_64-pc-windows-msvc'
$rustFlagsBefore = $env:CARGO_ENCODED_RUSTFLAGS
$plainFlagsBefore = $env:RUSTFLAGS
$defaultModBefore = $env:VIPER_DEFAULT_MOD
$defaultConfigBefore = $env:VIPER_DEFAULT_CONFIG
$debugBefore = $env:CARGO_PROFILE_RELEASE_DEBUG
$env:CARGO_PROFILE_RELEASE_DEBUG = '0'
try {
    Remove-Item Env:RUSTFLAGS -ErrorAction SilentlyContinue
    Remove-Item Env:CARGO_ENCODED_RUSTFLAGS -ErrorAction SilentlyContinue
    # TOML literal strings preserve Windows paths and spaces.
    if ($root.Contains("'")) { throw 'Use a source folder without apostrophes for this build helper.' }
    $flags = @('-C','link-arg=/NOENTRY','-C','link-arg=/NODEFAULTLIB','-C','link-arg=/DYNAMICBASE',"--remap-path-prefix=$root=trainer", "--remap-path-prefix=$env:USERPROFILE=C:\build",'-C','link-arg=/DEBUG:NONE')
    $tomlFlags = '[' + (($flags | ForEach-Object { "'" + $_ + "'" }) -join ',') + ']'
    Push-Location -LiteralPath $mod
    try {
        cargo build --locked --release --target $target --config "target.$target.rustflags=$tomlFlags"
        if ($LASTEXITCODE -ne 0) { throw 'Trainer build failed.' }
    } finally { Pop-Location }
    $env:VIPER_DEFAULT_MOD = Join-Path $mod "target/$target/release/viper_trainer.dll"
    $env:VIPER_DEFAULT_CONFIG = Join-Path $mod 'viper.toml'
    $env:CARGO_ENCODED_RUSTFLAGS = @("--remap-path-prefix=$root=trainer", "--remap-path-prefix=$env:USERPROFILE=C:\build",'-C','link-arg=/DEBUG:NONE') -join [char]31
    Push-Location -LiteralPath $root
    try {
        cargo build --locked --release -p viper-patch --target $target
        if ($LASTEXITCODE -ne 0) { throw 'Patcher build failed.' }
    } finally { Pop-Location }
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $rustFlagsBefore
    $env:RUSTFLAGS = $plainFlagsBefore
    $env:VIPER_DEFAULT_MOD = $defaultModBefore
    $env:VIPER_DEFAULT_CONFIG = $defaultConfigBefore
    $env:CARGO_PROFILE_RELEASE_DEBUG = $debugBefore
}
