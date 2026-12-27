<#
.SYNOPSIS
Installs LOCI from a GitHub Release, optionally with the LOCI Neovim configuration.

.EXAMPLE
irm https://raw.githubusercontent.com/jecochrane/loci/main/install.ps1 | iex

.EXAMPLE
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/jecochrane/loci/main/install.ps1))) -Version 1.0.1 -WithNvim
#>
[CmdletBinding()]
param(
    # Release to install, such as 1.0.1. Defaults to the latest release.
    [string]$Version,
    # Where to install loci. Defaults to ~/.local/bin.
    [string]$BinDir = (Join-Path $HOME (Join-Path '.local' 'bin')),
    # Also install the LOCI Neovim configuration.
    [switch]$WithNvim,
    # Neovim configuration directory. Defaults to Neovim's.
    [string]$ConfigDir,
    # Back up and replace an existing Neovim configuration.
    [switch]$ReplaceConfig
)

# Run in a child scope so `irm | iex` does not change the caller's session settings.
& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    Set-StrictMode -Version Latest

    $repo = 'jecochrane/loci'
    $nvimConfigRepo = 'https://github.com/jecochrane/nvim-config.git'
    $minNvim = [version]'0.11.2'

    $onWindows = $PSVersionTable.PSEdition -eq 'Desktop' -or $IsWindows
    if ($PSVersionTable.PSEdition -eq 'Desktop') {
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    }

    $arch = [Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
    if ($onWindows) {
        # Windows on ARM runs the x64 build through emulation.
        $target = 'windows_amd64'
    } elseif ($IsMacOS) {
        $target = if ($arch -eq 'Arm64') { 'darwin_arm64' } else { 'darwin_amd64' }
    } elseif ($IsLinux -and $arch -eq 'X64') {
        $target = 'linux_amd64'
    } else {
        throw "No LOCI release is available for this platform ($arch). Build from source instead."
    }
    $binaryName = if ($onWindows) { 'loci.exe' } else { 'loci' }

    function Get-NvimConfigDir {
        # Staging and backup paths are siblings, so drop trailing separators.
        if ($ConfigDir) { return $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($ConfigDir).TrimEnd('\', '/') }
        $appName = if ($env:NVIM_APPNAME) { $env:NVIM_APPNAME } else { 'nvim' }
        $base = if ($env:XDG_CONFIG_HOME) { $env:XDG_CONFIG_HOME }
            elseif ($onWindows) { $env:LOCALAPPDATA }
            else { Join-Path $HOME '.config' }
        [IO.Path]::GetFullPath((Join-Path $base $appName))
    }

    # Check Neovim prerequisites before changing anything.
    if ($WithNvim) {
        $missing = @()
        if (-not (Get-Command git -ErrorAction SilentlyContinue)) {
            $missing += 'Git (https://git-scm.com/downloads)'
        }
        $nvim = Get-Command nvim -ErrorAction SilentlyContinue
        $nvimVersion = $null
        if ($nvim) {
            $first = (& $nvim.Source --version | Select-Object -First 1)
            if ($first -match 'v(\d+\.\d+\.\d+)') { $nvimVersion = [version]$Matches[1] }
        }
        if (-not $nvimVersion -or $nvimVersion -lt $minNvim) {
            $missing += "Neovim $minNvim or newer (https://github.com/neovim/neovim/releases)"
        }
        if ($missing) {
            throw "Install these first, then rerun:`n  $($missing -join "`n  ")"
        }
        $nvimDir = Get-NvimConfigDir
        $hasConfig = (Test-Path -LiteralPath $nvimDir) -and
            @(Get-ChildItem -LiteralPath $nvimDir -Force).Count -gt 0
        if ($hasConfig -and -not $ReplaceConfig) {
            throw "$nvimDir already contains a Neovim configuration. Pass -ReplaceConfig to back it up and replace it."
        }
    }

    $base = if ($Version) {
        "https://github.com/$repo/releases/download/v$($Version.TrimStart('v'))"
    } else {
        "https://github.com/$repo/releases/latest/download"
    }
    $temp = Join-Path ([IO.Path]::GetTempPath()) ("loci-install-" + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $temp | Out-Null
    try {
        $sumsPath = Join-Path $temp 'SHA256SUMS'
        try {
            Invoke-WebRequest -UseBasicParsing -Uri "$base/SHA256SUMS" -OutFile $sumsPath
        } catch {
            throw "Could not download $base/SHA256SUMS. Check the version and your connection. $($_.Exception.Message)"
        }
        $entry = Get-Content -LiteralPath $sumsPath |
            ForEach-Object { if ($_ -match "^([0-9a-f]{64})\s+\*?(loci_[^\s]+_$($target)\.(zip|tar\.gz))$") { $Matches } } |
            Select-Object -First 1
        if (-not $entry) { throw "The release has no $target archive." }
        $assetName = $entry[2]
        $archive = Join-Path $temp $assetName

        Write-Host "Downloading $assetName"
        Invoke-WebRequest -UseBasicParsing -Uri "$base/$assetName" -OutFile $archive
        $actual = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actual -ne $entry[1]) {
            throw "Checksum mismatch for $assetName (expected $($entry[1]), got $actual)."
        }

        $extracted = Join-Path $temp 'extracted'
        New-Item -ItemType Directory -Path $extracted | Out-Null
        if ($assetName.EndsWith('.zip')) {
            Expand-Archive -LiteralPath $archive -DestinationPath $extracted
        } else {
            & tar -xzf $archive -C $extracted
            if ($LASTEXITCODE -ne 0) { throw "Could not extract $assetName." }
        }
        $newBinary = Join-Path $extracted $binaryName
        if (-not (Test-Path -LiteralPath $newBinary -PathType Leaf)) {
            throw "$assetName does not contain $binaryName."
        }

        $binPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($BinDir)
        New-Item -ItemType Directory -Path $binPath -Force | Out-Null
        $dest = Join-Path $binPath $binaryName
        $same = (Test-Path -LiteralPath $dest -PathType Leaf) -and
            (Get-FileHash -LiteralPath $dest).Hash -eq (Get-FileHash -LiteralPath $newBinary).Hash
        if (-not $same) {
            try {
                Copy-Item -LiteralPath $newBinary -Destination $dest -Force
            } catch {
                throw "Could not replace $dest. Close any running loci and retry. $($_.Exception.Message)"
            }
            if (-not $onWindows) { & chmod +x $dest }
        }
        $installed = & $dest --version
        if ($same) {
            Write-Host "$installed is already up to date at $dest" -ForegroundColor Green
        } else {
            Write-Host "Installed $installed to $dest" -ForegroundColor Green
        }

        $comparison = if ($onWindows) { [StringComparison]::OrdinalIgnoreCase } else { [StringComparison]::Ordinal }
        $onPath = @($env:PATH -split [IO.Path]::PathSeparator | Where-Object { $_ } | Where-Object {
            [string]::Equals($_.TrimEnd('\', '/'), $binPath.TrimEnd('\', '/'), $comparison)
        }).Count -gt 0
        if (-not $onPath) {
            Write-Warning "$binPath is not on PATH. Add it to run loci by name."
        }

        if ($WithNvim) {
            $stamp = Get-Date -Format 'yyyyMMddHHmmss'
            $stage = "$nvimDir.loci-staging-$stamp"
            $parent = Split-Path -Parent $nvimDir
            New-Item -ItemType Directory -Path $parent -Force | Out-Null
            $previousPrompt = $env:GIT_TERMINAL_PROMPT
            $env:GIT_TERMINAL_PROMPT = '0'
            try {
                & git clone --quiet $nvimConfigRepo $stage
                if ($LASTEXITCODE -ne 0) { throw "Could not clone $nvimConfigRepo." }
            } finally {
                $env:GIT_TERMINAL_PROMPT = $previousPrompt
            }
            $backup = $null
            try {
                if (Test-Path -LiteralPath $nvimDir) {
                    if ($hasConfig) {
                        $backup = "$nvimDir.backup-$stamp"
                        Move-Item -LiteralPath $nvimDir -Destination $backup
                    } else {
                        Remove-Item -LiteralPath $nvimDir
                    }
                }
                Move-Item -LiteralPath $stage -Destination $nvimDir
            } catch {
                if ($backup -and -not (Test-Path -LiteralPath $nvimDir)) {
                    Move-Item -LiteralPath $backup -Destination $nvimDir
                }
                if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
                throw "Could not install the Neovim configuration to $nvimDir. $($_.Exception.Message)"
            }
            if ($backup) { Write-Host "Backed up the previous configuration to $backup" }
            Write-Host "Installed the Neovim configuration to $nvimDir. Plugins install on the first start of nvim." -ForegroundColor Green
        }
    } finally {
        Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue
    }
}
