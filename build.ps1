#requires -Version 7.0
[CmdletBinding()]
param(
    [string]$OutputPath = (Join-Path $PSScriptRoot 'dist'),
    [string]$Version,
    [Alias('Target')]
    [string[]]$Targets = @('windows/amd64', 'linux/amd64', 'darwin/amd64', 'darwin/arm64')
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

if (-not $Version) { $Version = & (Join-Path $PSScriptRoot 'scripts/release-version.ps1') }
if ($Version -notmatch '^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$') { throw "Invalid version: $Version" }

$targetMap = @{
    'windows/amd64' = @{ Triple = 'x86_64-pc-windows-msvc'; Binary = 'loci.exe'; Extension = 'zip' }
    'linux/amd64'   = @{ Triple = 'x86_64-unknown-linux-gnu'; Binary = 'loci'; Extension = 'tar.gz' }
    'darwin/amd64'  = @{ Triple = 'x86_64-apple-darwin'; Binary = 'loci'; Extension = 'tar.gz' }
    'darwin/arm64'  = @{ Triple = 'aarch64-apple-darwin'; Binary = 'loci'; Extension = 'tar.gz' }
}
$Targets = @($Targets | ForEach-Object { $_ -split ',' } | ForEach-Object { $_.Trim() } | Where-Object { $_ } | Select-Object -Unique)
if ($Targets.Count -eq 0) { throw 'At least one build target is required.' }
foreach ($target in $Targets) { if (-not $targetMap.ContainsKey($target)) { throw "Unsupported target: $target" } }

$outputRoot = [IO.Path]::GetFullPath($OutputPath)
New-Item -ItemType Directory -Path $outputRoot -Force | Out-Null
$ownershipPath = Join-Path $outputRoot '.loci-release-ownership.json'
$owned = @{}
$ownershipBefore = $null
if (Test-Path -LiteralPath $ownershipPath) {
    $marker = Get-Item -LiteralPath $ownershipPath -Force
    if ($marker.PSIsContainer -or ($marker.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw "Release ownership record must be a regular file: $ownershipPath"
    }
    $ownershipBefore = Get-Content -LiteralPath $ownershipPath -Raw
    $record = $ownershipBefore | ConvertFrom-Json -AsHashtable
    if ($record.schema_version -ne 1 -or $record.files -isnot [System.Collections.IDictionary]) {
        throw "Invalid release ownership record: $ownershipPath"
    }
    foreach ($entry in $record.files.GetEnumerator()) {
        if ($entry.Key -ne 'SHA256SUMS' -and $entry.Key -notmatch '^loci_[0-9A-Za-z.+_-]+\.(zip|tar\.gz)$') {
            throw "Invalid filename in release ownership record: $($entry.Key)"
        }
        if ($entry.Value -isnot [string] -or $entry.Value -notmatch '^[0-9a-f]{64}$') {
            throw "Invalid checksum in release ownership record: $($entry.Key)"
        }
        $owned[$entry.Key] = $entry.Value
    }
}

$plannedNames = @('SHA256SUMS') + @($Targets | ForEach-Object {
    "loci_${Version}_$($_.Replace('/', '_')).$($targetMap[$_].Extension)"
})
function Assert-ReleaseDestinations {
    foreach ($name in $plannedNames) {
        $path = Join-Path $outputRoot $name
        if (Test-Path -LiteralPath $path) {
            $existing = Get-Item -LiteralPath $path -Force
            if ($existing.PSIsContainer -or ($existing.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
                -not $owned.ContainsKey($name) -or
                (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant() -ne $owned[$name]) {
                throw "Refusing to overwrite an unowned or modified release file: $path. Use an empty output directory or move the file aside."
            }
        } elseif ($owned.ContainsKey($name)) {
            throw "Recorded release file is missing: $path. Use an empty output directory or restore the file."
        }
    }
}
Assert-ReleaseDestinations

$stage = Join-Path $outputRoot ".staging-$PID-$([Guid]::NewGuid().ToString('N'))"
New-Item -ItemType Directory -Path $stage | Out-Null
try {
    $archives = @()
    foreach ($target in $Targets) {
        $info = $targetMap[$target]
        $name = "loci_${Version}_$($target.Replace('/', '_'))"
        $binaryStage = Join-Path $stage $target.Replace('/', '_')
        New-Item -ItemType Directory -Path $binaryStage | Out-Null
        $env:LOCI_VERSION = $Version
        Push-Location $PSScriptRoot
        try {
            & cargo build --locked --release --target $info.Triple
            if ($LASTEXITCODE -ne 0) { throw "cargo build failed for $target." }
        } finally { Pop-Location }
        Copy-Item (Join-Path $PSScriptRoot "target\$($info.Triple)\release\$($info.Binary)") (Join-Path $binaryStage $info.Binary)
        $archive = Join-Path $stage "$name.$($info.Extension)"
        if ($info.Extension -eq 'zip') {
            Compress-Archive -Path (Join-Path $binaryStage $info.Binary) -DestinationPath $archive
        } else {
            & tar -czf $archive -C $binaryStage $info.Binary
            if ($LASTEXITCODE -ne 0) { throw "tar failed for $target." }
        }
        $archives += Get-Item $archive
    }

    $checksumPath = Join-Path $stage 'SHA256SUMS'
    Set-Content $checksumPath ($archives | Sort-Object Name | ForEach-Object {
        "$( (Get-FileHash $_ -Algorithm SHA256).Hash.ToLowerInvariant())  $($_.Name)"
    }) -Encoding utf8NoBOM

    & (Join-Path $PSScriptRoot 'verify-dist.ps1') -OutputPath $stage -Version $Version -Targets $Targets
    $ownershipNow = if (Test-Path -LiteralPath $ownershipPath) {
        Get-Content -LiteralPath $ownershipPath -Raw
    } else { $null }
    if ($ownershipNow -cne $ownershipBefore) { throw 'Release ownership record changed during the build.' }
    Assert-ReleaseDestinations
    foreach ($name in $plannedNames) {
        $source = Join-Path $stage $name
        Copy-Item -LiteralPath $source -Destination (Join-Path $outputRoot $name) -Force
        $owned[$name] = (Get-FileHash -LiteralPath $source -Algorithm SHA256).Hash.ToLowerInvariant()
    }
    @{ schema_version = 1; files = $owned } | ConvertTo-Json | Set-Content -LiteralPath $ownershipPath -Encoding utf8NoBOM
} finally {
    Remove-Item -LiteralPath $stage -Recurse -Force
}

Write-Host "Created and verified $($archives.Count) Rust archives." -ForegroundColor Green
