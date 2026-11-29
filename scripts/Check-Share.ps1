# Read-only gate for the sanitized sharing tree. Never uploads or edits files.
[CmdletBinding()]
param([string]$Root = (Split-Path -Parent $PSScriptRoot))
$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path -LiteralPath $Root).Path
$files = New-Object 'System.Collections.Generic.List[System.IO.FileInfo]'
$pending = New-Object 'System.Collections.Generic.Queue[string]'
$pending.Enqueue($Root)
$issues = New-Object 'System.Collections.Generic.List[string]'
while ($pending.Count) {
    foreach ($item in Get-ChildItem -LiteralPath $pending.Dequeue() -Force) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { $issues.Add('Reparse point: ' + $item.Name); continue }
        if ($item.PSIsContainer) {
            if ($item.Name -notin @('.git','target','__pycache__')) { $pending.Enqueue($item.FullName) }
        } else { $files.Add($item) }
    }
}
$patterns = @{
    'personal home path' = '(?i)(?:[A-Z]:[\\/]Users[\\/]|/(?:home|Users)/)(?!<|PUBLIC\b|Default\b|Shared\b|\.\.(?![a-z0-9_.-]))[a-z0-9_.-]+'
    'credential token' = '(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{30,}|AKIA[A-Z0-9]{16}|sk-proj-[A-Za-z0-9_-]{20,})'
    'private-key header' = '-----BEGIN (?:RSA |EC |OPENSSH |DSA )?PRIVATE KEY-----'
    'personal Windows SID' = 'S-1-5-21-(?:[0-9]+-){2,}[0-9]+'
}
# Generic account/host words are not personal identifiers in source prose.
$identities = @($env:USERNAME,$env:COMPUTERNAME) | Where-Object { $_ -and $_.Length -ge 3 -and $_ -notin @('runner','runneradmin','User','SYSTEM','Administrator','DESKTOP','localhost') }
$actual = @{}
foreach ($file in $files) {
    $rel = $file.FullName.Substring($Root.Length + 1).Replace('\','/')
    if ($rel -match '(?i)(^|/)(keys|store|saves?|cache|captures?|logs?|\.aws|\.ssh)(/|$)|(^|/)\.env($|\.)|\.(exe|dll|pdb|log|dmp|rdc|rgp|zip|bundle|pem|pfx|p12)$') {
        $issues.Add('Excluded file/path: ' + $rel)
    }
    $bytes = [IO.File]::ReadAllBytes($file.FullName)
    $texts = @([Text.Encoding]::UTF8.GetString($bytes),[Text.Encoding]::Unicode.GetString($bytes),[Text.Encoding]::BigEndianUnicode.GetString($bytes))
    foreach ($category in $patterns.Keys) {
        if (@($texts | Where-Object { $_ -match $patterns[$category] }).Count) { $issues.Add($category + ': ' + $rel) }
    }
    foreach ($identity in $identities) {
        $pattern = '(?i)(?<![a-z0-9])' + [regex]::Escape($identity) + '(?![a-z0-9])'
        if (@($texts | Where-Object { $_ -match $pattern }).Count) { $issues.Add('Local identity: ' + $rel) }
    }
    if ($rel -ne 'docs/SOURCE-MANIFEST.json') { $actual[$rel] = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant() }
}
$manifestPath = Join-Path $Root 'docs/SOURCE-MANIFEST.json'
if (-not (Test-Path -LiteralPath $manifestPath)) { $issues.Add('Missing source manifest') }
else {
    $manifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
    foreach ($p in $manifest.sha256.PSObject.Properties) {
        if (-not $actual.ContainsKey($p.Name) -or $actual[$p.Name] -ne $p.Value) { $issues.Add('Manifest mismatch: ' + $p.Name) }
    }
    foreach ($rel in $actual.Keys) {
        if ($null -eq $manifest.sha256.PSObject.Properties[$rel]) { $issues.Add('File absent from manifest: ' + $rel) }
    }
}
if ($issues.Count) {
    $issues | Sort-Object -Unique | ForEach-Object { Write-Output $_ }
    throw 'Sharing check FAILED. Review/fix the sanitized copy and refresh its manifest before uploading.'
}
Write-Output "Sharing check PASSED: $($files.Count) files; identity/credential/path checks and source hashes match."
