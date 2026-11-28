[CmdletBinding()]
param([Parameter(Mandatory=$true)][string]$GameExe,
      [Parameter(Mandatory=$true)][string]$FidelityFxDir,
      [string]$VictoryExe,
      [string]$DataRoot)
$ErrorActionPreference = 'Stop'
$game = (Resolve-Path -LiteralPath $GameExe).Path
$provider = (Resolve-Path -LiteralPath $FidelityFxDir).Path
if (!$VictoryExe) { $VictoryExe = Join-Path $PSScriptRoot 'target/x86_64-pc-windows-msvc/diag/victory.exe' }
$exe = (Resolve-Path -LiteralPath $VictoryExe).Path
if (!$DataRoot) { $DataRoot = Join-Path $env:LOCALAPPDATA 'Whiplash-Contribution' }
$settings = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'presets/current-amd.json') -Raw | ConvertFrom-Json
Get-ChildItem Env:VICTORY_* | ForEach-Object { Remove-Item -LiteralPath ('Env:' + $_.Name) }
foreach ($p in $settings.PSObject.Properties) { Set-Item -LiteralPath ('Env:' + $p.Name) -Value ([string]$p.Value) }
$env:VICTORY_GAME_DIR = Split-Path -Parent $game
$env:VICTORY_FIDELITYFX_DIR = $provider
$env:VICTORY_CACHE_DIR = Join-Path $DataRoot 'cache'
$env:VICTORY_DATA_DIR = Join-Path $DataRoot 'state'
& $exe run $game --execute --console series-x
exit $LASTEXITCODE
