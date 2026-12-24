#requires -Version 7.0
[CmdletBinding()]
param(
    [string]$OutputPath = (Join-Path $PSScriptRoot 'dist'),
    [string]$Version,
    [Alias('Target')][string[]]$Targets = @('windows/amd64', 'linux/amd64', 'darwin/amd64', 'darwin/arm64'),
    [switch]$SmokeTest,
    [string]$ExtractHostPath
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if (-not $Version) { $Version = & (Join-Path $PSScriptRoot 'scripts/release-version.ps1') }
$map = @{
    'windows/amd64' = @{ Binary = 'loci.exe'; Extension = 'zip' }
    'linux/amd64' = @{ Binary = 'loci'; Extension = 'tar.gz' }
    'darwin/amd64' = @{ Binary = 'loci'; Extension = 'tar.gz' }
    'darwin/arm64' = @{ Binary = 'loci'; Extension = 'tar.gz' }
}
$Targets = @($Targets | ForEach-Object { $_ -split ',' } | ForEach-Object { $_.Trim() } | Where-Object { $_ } | Select-Object -Unique)
$outputRoot = [IO.Path]::GetFullPath($OutputPath)
$expected = @{}
foreach ($target in $Targets) {
    if (-not $map.ContainsKey($target)) { throw "Unsupported target: $target" }
    $expected["loci_${Version}_$($target.Replace('/', '_')).$($map[$target].Extension)"] = $map[$target]
}
$archives = @($expected.Keys | Sort-Object | ForEach-Object {
    $path = Join-Path $outputRoot $_
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { throw "Missing requested archive: $_" }
    Get-Item -LiteralPath $path
})
$checksumLines = @(Get-Content (Join-Path $outputRoot 'SHA256SUMS'))
$checksums = @{}
foreach ($line in $checksumLines) {
    if ($line -notmatch '^([0-9a-fA-F]{64})  ([^/\\]+)$') { throw "Invalid checksum line: $line" }
    if ($checksums.ContainsKey($Matches[2])) { throw "Duplicate checksum entry: $($Matches[2])" }
    $checksums[$Matches[2]] = $Matches[1].ToLowerInvariant()
}
if ((@($checksums.Keys | Sort-Object) -join "`n") -ne (@($expected.Keys | Sort-Object) -join "`n")) {
    throw 'Checksum entries do not match requested targets.'
}
foreach ($archive in $archives) {
    if ($checksums[$archive.Name] -ne (Get-FileHash $archive -Algorithm SHA256).Hash.ToLowerInvariant()) { throw "Checksum mismatch: $($archive.Name)" }
    $binary = $expected[$archive.Name].Binary
    if ($archive.Extension -eq '.zip') {
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $zip = [IO.Compression.ZipFile]::OpenRead($archive.FullName)
        try { $entries = @($zip.Entries | ForEach-Object { $_.FullName }) } finally { $zip.Dispose() }
    } else {
        $entries = @(& tar -tzf $archive.FullName | ForEach-Object { $_ -replace '^\./', '' } | Where-Object { $_ })
    }
    if ($entries.Count -ne 1 -or $entries[0] -ne $binary) { throw "$($archive.Name) has unexpected contents." }
}

if ($SmokeTest -or $ExtractHostPath) {
    $os = if ($IsWindows) { 'windows' } elseif ($IsLinux) { 'linux' } elseif ($IsMacOS) { 'darwin' } else { throw 'Unsupported host OS.' }
    $arch = switch ([Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()) {
        'X64' { 'amd64'; break }
        'Arm64' { 'arm64'; break }
        default { throw 'Unsupported host architecture.' }
    }
    $target = "$os/$arch"
    if (-not $Targets -contains $target) { throw "No archive for host target: $target" }
    $archive = Join-Path $outputRoot "loci_${Version}_$($target.Replace('/', '_')).$($map[$target].Extension)"
    $destination = if ($ExtractHostPath) { [IO.Path]::GetFullPath($ExtractHostPath) } else { Join-Path $outputRoot ".smoke-$PID" }
    New-Item -ItemType Directory $destination -Force | Out-Null
    try {
        if ($map[$target].Extension -eq 'zip') { Expand-Archive $archive $destination -Force } else { & tar -xzf $archive -C $destination }
        $binary = Join-Path $destination $map[$target].Binary
        if (-not (Test-Path $binary)) { throw 'Host binary was not extracted.' }
        if ($SmokeTest) {
            $actual = (& $binary --version 2>&1 | Out-String).Trim()
            if ($LASTEXITCODE -ne 0 -or $actual -ne "loci $Version") { throw "Smoke test failed: $actual" }
        }
    } finally { if (-not $ExtractHostPath) { Remove-Item $destination -Recurse -Force -ErrorAction SilentlyContinue } }
}
Write-Host "Verified Rust archives and SHA256SUMS." -ForegroundColor Green
