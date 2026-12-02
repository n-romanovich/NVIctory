param(
    [ValidateSet("diag", "release")]
    [string]$BuildProfile = "release",
    [ValidateSet("native", "highfps")]
    [string]$Mode = "native",
    [ValidateSet("series-x", "series-s")]
    [string]$Console = "series-x",
    [string]$DataRoot = "",
    [string]$TitleExe = "",
    [string]$ExeName = "nvictory.exe",
    [switch]$Preload,
    [switch]$DryRun
)

# PowerShell 5.1+ wrapper around `victory.exe play`.
# Automatically reads `victory.toml` (`game_dir`, `data_dir`), copies `nvictory.exe` to
# avoid NVIDIA's `victory.exe` driver profile stall, and discovers FidelityFX/Streamline folders.
$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
$baseExe = Join-Path $RepoRoot "target\$BuildProfile\victory.exe"
if (-not (Test-Path $baseExe)) {
    $buildHint = if ($BuildProfile -eq "diag") {
        "cargo build --profile diag --locked -p victory --features diagnostics"
    } else {
        ".\scripts\build.ps1"
    }
    throw "Missing binary $baseExe. Build with: $buildHint"
}

$cfgGameDir = ""
$cfgDataDir = ""
$configPath = if (-not [string]::IsNullOrWhiteSpace($env:VICTORY_CONFIG) -and (Test-Path $env:VICTORY_CONFIG)) {
    $env:VICTORY_CONFIG
} else {
    Join-Path $RepoRoot "victory.toml"
}
if (Test-Path $configPath) {
    foreach ($line in Get-Content $configPath) {
        if ([string]::IsNullOrWhiteSpace($cfgGameDir) -and $line -match '^\s*game_dir\s*=\s*([''"])(.+?)\1') {
            $cfgGameDir = if ($Matches[1] -eq '"') { $Matches[2] -replace '\\\\', '\' } else { $Matches[2] }
        }
        if ([string]::IsNullOrWhiteSpace($cfgDataDir) -and $line -match '^\s*data_dir\s*=\s*([''"])(.+?)\1') {
            $cfgDataDir = if ($Matches[1] -eq '"') { $Matches[2] -replace '\\\\', '\' } else { $Matches[2] }
        }
    }
}

if ([string]::IsNullOrWhiteSpace($DataRoot)) {
    if (-not [string]::IsNullOrWhiteSpace($env:VICTORY_DATA_ROOT)) {
        $DataRoot = $env:VICTORY_DATA_ROOT
    } elseif (-not [string]::IsNullOrWhiteSpace($cfgDataDir)) {
        $DataRoot = Split-Path -Parent $cfgDataDir
    }
}

if ([string]::IsNullOrWhiteSpace($TitleExe) -and -not [string]::IsNullOrWhiteSpace($cfgGameDir) -and (Test-Path $cfgGameDir)) {
    $cand = Join-Path $cfgGameDir "game_scarlett_master.exe"
    if (Test-Path $cand) {
        $TitleExe = $cand
    } else {
        $firstExe = Get-ChildItem -Path $cfgGameDir -Filter "*.exe" -File | Sort-Object Name | Select-Object -First 1
        if ($null -ne $firstExe) {
            $TitleExe = $firstExe.FullName
        }
    }
}

if ([string]::IsNullOrWhiteSpace($TitleExe) -and -not [string]::IsNullOrWhiteSpace($env:LOCALAPPDATA)) {
    $launcherIni = Join-Path $env:LOCALAPPDATA "victory\launcher.ini"
    if (Test-Path $launcherIni) {
        foreach ($line in Get-Content $launcherIni) {
            if ($line -match '^\s*exe\s*=\s*(.+?)\s*$') {
                $candExe = $Matches[1].Trim('"', "'")
                if (-not [string]::IsNullOrWhiteSpace($candExe) -and (Test-Path $candExe)) {
                    $TitleExe = $candExe
                    break
                }
            }
        }
    }
}

$exe = $baseExe
if (-not [string]::IsNullOrWhiteSpace($ExeName) -and $ExeName -ne "victory.exe") {
    $aliasExe = Join-Path $RepoRoot "target\$BuildProfile\$ExeName"
    if (-not $DryRun) {
        $srcItem = Get-Item $baseExe
        $dstItem = Get-Item $aliasExe -ErrorAction SilentlyContinue
        if ($null -eq $dstItem -or $dstItem.Length -ne $srcItem.Length -or $dstItem.LastWriteTimeUtc -lt $srcItem.LastWriteTimeUtc) {
            Copy-Item -Path $baseExe -Destination $aliasExe -Force
        }
    }
    $exe = $aliasExe
}

$argsList = @("play")
if (-not [string]::IsNullOrWhiteSpace($TitleExe)) {
    $argsList += $TitleExe
}
if ($Mode -eq "highfps") {
    $argsList += @("--series-s", "--dlss", "performance", "--framegen", "2", "--fg-type", "fsr", "--texture-max", "1024", "--set", "VICTORY_TEARING=0")
} else {
    if ($Console -eq "series-s") {
        $argsList += "--series-s"
    } else {
        $argsList += @("--res", "4k", "--dlss", "off")
    }
}
if ($Preload) {
    $argsList += "--preload"
}

$savedCache = [Environment]::GetEnvironmentVariable("VICTORY_CACHE_DIR", "Process")
$savedData = [Environment]::GetEnvironmentVariable("VICTORY_DATA_DIR", "Process")
$savedFsr = [Environment]::GetEnvironmentVariable("VICTORY_FIDELITYFX_DIR", "Process")
$savedSl = [Environment]::GetEnvironmentVariable("VICTORY_STREAMLINE_DIR", "Process")
$setFsr = $false
$setSl = $false
try {
    if (-not [string]::IsNullOrWhiteSpace($DataRoot)) {
        $cacheDir = Join-Path $DataRoot "cache"
        $dataDir = Join-Path $DataRoot "data"
        [Environment]::SetEnvironmentVariable("VICTORY_CACHE_DIR", $cacheDir, "Process")
        [Environment]::SetEnvironmentVariable("VICTORY_DATA_DIR", $dataDir, "Process")
        $fsrDir = Join-Path $DataRoot "fidelityfx"
        if ([string]::IsNullOrWhiteSpace($savedFsr) -and (Test-Path $fsrDir)) {
            [Environment]::SetEnvironmentVariable("VICTORY_FIDELITYFX_DIR", $fsrDir, "Process")
            $setFsr = $true
        }
        $slDir = Join-Path $DataRoot "streamline\bin\x64"
        if ([string]::IsNullOrWhiteSpace($savedSl) -and (Test-Path (Join-Path $slDir "sl.interposer.dll"))) {
            [Environment]::SetEnvironmentVariable("VICTORY_STREAMLINE_DIR", $slDir, "Process")
            $setSl = $true
        }
    }

    if ($DryRun) {
        Write-Host ("[run] exe     : {0}" -f $exe)
        Write-Host ("[run] args    : {0}" -f ($argsList -join " "))
        Write-Host ("[run] cache   : {0}" -f $env:VICTORY_CACHE_DIR)
        Write-Host ("[run] data    : {0}" -f $env:VICTORY_DATA_DIR)
        Write-Host ("[run] fsr_dir : {0}" -f $env:VICTORY_FIDELITYFX_DIR)
        Write-Host ("[run] sl_dir  : {0}" -f $env:VICTORY_STREAMLINE_DIR)
        return
    }

    & $exe @argsList
} finally {
    if (-not [string]::IsNullOrWhiteSpace($DataRoot)) {
        [Environment]::SetEnvironmentVariable("VICTORY_CACHE_DIR", $savedCache, "Process")
        [Environment]::SetEnvironmentVariable("VICTORY_DATA_DIR", $savedData, "Process")
    }
    if ($setFsr) {
        [Environment]::SetEnvironmentVariable("VICTORY_FIDELITYFX_DIR", $savedFsr, "Process")
    }
    if ($setSl) {
        [Environment]::SetEnvironmentVariable("VICTORY_STREAMLINE_DIR", $savedSl, "Process")
    }
}
