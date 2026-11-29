[CmdletBinding()]
param([ValidateSet('diag','release')][string]$Profile = 'diag',
      [switch]$NoDiagnostics, [switch]$Offline)
$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
$names = @('PATH','LIB','INCLUDE','CARGO_PROFILE_DIAG_DEBUG','CARGO_PROFILE_RELEASE_DEBUG','CARGO_ENCODED_RUSTFLAGS','RUSTFLAGS')
$before = @{}
foreach ($name in $names) { $before[$name] = [Environment]::GetEnvironmentVariable($name, 'Process') }
Push-Location -LiteralPath $repoRoot
try {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        $cargoBin = Join-Path $env:USERPROFILE '.cargo/bin'
        if (Test-Path -LiteralPath (Join-Path $cargoBin 'cargo.exe')) { $env:PATH = "$cargoBin;$env:PATH" }
    }
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        throw 'Rust/Cargo was not found. Install Rust from https://rust-lang.org/install, then reopen this window. See docs/INSTALL.md.'
    }
    # An existing x64 developer shell works; otherwise locate the installed tools.
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
    if (Test-Path -LiteralPath $vswhere) {
        $vsRoot = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
        if ($vsRoot) {
            $version = (Get-Content -LiteralPath (Join-Path $vsRoot 'VC/Auxiliary/Build/Microsoft.VCToolsVersion.default.txt') -Raw).Trim()
            $vc = Join-Path $vsRoot "VC/Tools/MSVC/$version"
            $sdk = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits/10'
            $sdkVersion = Get-ChildItem -LiteralPath (Join-Path $sdk 'Lib') -Directory -ErrorAction SilentlyContinue |
                Where-Object { (Test-Path -LiteralPath (Join-Path $_.FullName 'um/x64/kernel32.lib')) -and
                               (Test-Path -LiteralPath (Join-Path $_.FullName 'ucrt/x64/ucrt.lib')) } |
                Sort-Object Name -Descending | Select-Object -First 1 -ExpandProperty Name
            if (-not $sdkVersion) { throw 'Windows SDK x64 libraries are missing. Modify C++ Build Tools and install a Windows SDK. See docs/INSTALL.md.' }
            $env:PATH = "$(Join-Path $vc 'bin/Hostx64/x64');$(Join-Path $sdk "bin/$sdkVersion/x64");$env:PATH"
            $env:LIB = "$(Join-Path $vc 'lib/x64');$(Join-Path $sdk "Lib/$sdkVersion/ucrt/x64");$(Join-Path $sdk "Lib/$sdkVersion/um/x64")"
            $env:INCLUDE = "$(Join-Path $vc 'include');$(Join-Path $sdk "Include/$sdkVersion/ucrt");$(Join-Path $sdk "Include/$sdkVersion/um");$(Join-Path $sdk "Include/$sdkVersion/shared")"
        }
    }
    if (-not (Get-Command link.exe -ErrorAction SilentlyContinue) -or -not $env:LIB) {
        throw 'MSVC x64 tools were not found. Install Desktop development with C++ and a Windows SDK, or use an x64 developer shell. See docs/INSTALL.md.'
    }
    Remove-Item Env:RUSTFLAGS -ErrorAction SilentlyContinue
    $env:CARGO_PROFILE_DIAG_DEBUG = '0'
    $env:CARGO_PROFILE_RELEASE_DEBUG = '0'
    $env:CARGO_ENCODED_RUSTFLAGS = @("--remap-path-prefix=$repoRoot=source", "--remap-path-prefix=$env:USERPROFILE=C:\build", '-C', 'link-arg=/DEBUG:NONE') -join [char]31
    $buildArgs = @('build','--locked','--profile',$Profile,'-p','victory','--bin','victory','--target','x86_64-pc-windows-msvc')
    if (-not $NoDiagnostics) { $buildArgs += @('--features','diagnostics') }
    if ($Offline) { $buildArgs += '--offline' }
    Write-Host "Building runtime ($Profile); diagnostics enabled: $(-not $NoDiagnostics)"
    & cargo @buildArgs
    if ($LASTEXITCODE -ne 0) { throw "Cargo failed with exit code $LASTEXITCODE. Copy the FIRST error message, not only this final line." }
    Write-Host "Build succeeded: target/x86_64-pc-windows-msvc/$Profile/victory.exe"
} finally {
    Pop-Location
    foreach ($name in $names) { [Environment]::SetEnvironmentVariable($name, $before[$name], 'Process') }
}
