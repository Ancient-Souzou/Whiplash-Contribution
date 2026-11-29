[CmdletBinding()]
param([string]$GameExe, [string]$FidelityFxDir, [string]$VictoryExe,
      [string]$DataRoot, [ValidateSet('diag','release')][string]$Build = 'diag',
      [switch]$NoWcNoBack, [switch]$ShowSettings)
$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $PSScriptRoot
$presetPath = Join-Path $repoRoot 'presets/current-amd.json'
$settings = Get-Content -LiteralPath $presetPath -Raw | ConvertFrom-Json
if ($NoWcNoBack) { $settings.VICTORY_WC_NO_BACK = '0' }
foreach ($p in $settings.PSObject.Properties) {
    if ($p.Name -notmatch '^VICTORY_[A-Z0-9_]+$') { throw 'Unexpected preset key.' }
}
$presetHash = (Get-FileHash -LiteralPath $presetPath -Algorithm SHA256).Hash.ToLowerInvariant()
Write-Host "Play preset: current-amd.json; SHA256 $presetHash"
$manifestPath = Join-Path $repoRoot 'docs/SOURCE-MANIFEST.json'
if (Test-Path -LiteralPath $manifestPath) {
    Write-Host ('Source manifest SHA256 ' + (Get-FileHash -LiteralPath $manifestPath -Algorithm SHA256).Hash.ToLowerInvariant())
}
Write-Host "VICTORY_JOIN_COPIES=$($settings.VICTORY_JOIN_COPIES) VICTORY_RAW_UNALIGNED=$($settings.VICTORY_RAW_UNALIGNED) VICTORY_CULL_NO_HIZ=$($settings.VICTORY_CULL_NO_HIZ) VICTORY_WC_NO_BACK=$($settings.VICTORY_WC_NO_BACK)"
if ($ShowSettings) {
    $settings.PSObject.Properties | Sort-Object Name | ForEach-Object { Write-Output ($_.Name + '=' + [string]$_.Value) }
    return
}
if (-not $VictoryExe) { $VictoryExe = Join-Path $repoRoot "target/x86_64-pc-windows-msvc/$Build/victory.exe" }
if (-not (Test-Path -LiteralPath $VictoryExe -PathType Leaf)) { throw 'Runtime not found. Run Build.bat first, or pass -VictoryExe. See docs/INSTALL.md.' }
if (-not $GameExe) { $GameExe = (Read-Host 'Full path to your game_scarlett_master.exe (do not add quotation marks)').Trim().Trim('"') }
if (-not $FidelityFxDir) { $FidelityFxDir = (Read-Host 'Full path to the folder containing amd_fidelityfx_upscaler_dx12.dll').Trim().Trim('"') }
$game = (Resolve-Path -LiteralPath $GameExe).Path
$provider = (Resolve-Path -LiteralPath $FidelityFxDir).Path
if (-not (Test-Path -LiteralPath $game -PathType Leaf)) { throw 'GameExe must be an executable file, not a folder.' }
if (-not (Test-Path -LiteralPath (Join-Path $provider 'amd_fidelityfx_upscaler_dx12.dll') -PathType Leaf)) {
    throw 'The provider folder must contain amd_fidelityfx_upscaler_dx12.dll. See docs/INSTALL.md for the official AMD download.'
}
$exe = (Resolve-Path -LiteralPath $VictoryExe).Path
if (-not $DataRoot) { $DataRoot = Join-Path $env:LOCALAPPDATA 'Whiplash-Contribution' }
$old = @{}
Get-ChildItem Env:VICTORY_* | ForEach-Object { $old[$_.Name] = $_.Value }
Push-Location -LiteralPath $repoRoot
try {
    Get-ChildItem Env:VICTORY_* | ForEach-Object { Remove-Item -LiteralPath ('Env:' + $_.Name) }
    foreach ($p in $settings.PSObject.Properties) { Set-Item -LiteralPath ('Env:' + $p.Name) -Value ([string]$p.Value) }
    $env:VICTORY_GAME_DIR = Split-Path -Parent $game
    $env:VICTORY_FIDELITYFX_DIR = $provider
    $env:VICTORY_CACHE_DIR = Join-Path $DataRoot 'cache'
    $env:VICTORY_DATA_DIR = Join-Path $DataRoot 'state'
    & $exe run $game --execute --console series-x
    $runExit = $LASTEXITCODE
} finally {
    Pop-Location
    Get-ChildItem Env:VICTORY_* | ForEach-Object { Remove-Item -LiteralPath ('Env:' + $_.Name) }
    foreach ($name in $old.Keys) { Set-Item -LiteralPath ('Env:' + $name) -Value $old[$name] }
}
exit $runExit
