param(
    [ValidateSet("diag", "perf", "release")]
    [string]$BuildProfile = "perf",
    [ValidateSet("series-x", "series-s")]
    [string]$Console = "series-x",
    [string]$DataRoot = "",
    [string]$TitleExe = "",
    [string]$Output = "",
    [switch]$AutoTune
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
$exe = Join-Path $RepoRoot "target\$BuildProfile\victory.exe"
if (-not (Test-Path $exe)) {
    throw "Missing binary $exe"
}

$configPath = Join-Path $RepoRoot "victory.toml"
$gameDir = $env:VICTORY_GAME_DIR
$cfgDataDir = ""
if (Test-Path $configPath) {
    foreach ($line in Get-Content $configPath) {
        if ([string]::IsNullOrWhiteSpace($gameDir) -and $line -match '^\s*game_dir\s*=\s*[''"](.+?)[''"]') {
            $gameDir = $Matches[1]
        }
        if ([string]::IsNullOrWhiteSpace($cfgDataDir) -and $line -match '^\s*data_dir\s*=\s*[''"](.+?)[''"]') {
            $cfgDataDir = $Matches[1]
        }
    }
}

if ([string]::IsNullOrWhiteSpace($DataRoot)) {
    if (-not [string]::IsNullOrWhiteSpace($env:VICTORY_DATA_ROOT)) {
        $DataRoot = $env:VICTORY_DATA_ROOT
    } elseif (-not [string]::IsNullOrWhiteSpace($cfgDataDir)) {
        $DataRoot = Split-Path -Parent $cfgDataDir
    } else {
        $DataRoot = Join-Path $RepoRoot ".victory_data"
    }
}

if ([string]::IsNullOrWhiteSpace($TitleExe)) {
    $TitleExe = $env:VICTORY_TITLE_EXE
}
if ([string]::IsNullOrWhiteSpace($TitleExe) -and -not [string]::IsNullOrWhiteSpace($gameDir) -and (Test-Path $gameDir)) {
    $foundExe = Get-ChildItem -Path $gameDir -Filter "*.exe" -File | Select-Object -First 1
    if ($null -ne $foundExe) { $TitleExe = $foundExe.FullName }
}
if ([string]::IsNullOrWhiteSpace($TitleExe) -or -not (Test-Path $TitleExe)) {
    throw "Missing title executable. Configure game_dir in victory.toml or pass -TitleExe."
}

foreach ($sub in @("cache", "data", "tmp", "localappdata", "logs")) {
    New-Item -ItemType Directory -Force -Path (Join-Path $DataRoot $sub) | Out-Null
}

$envMap = @{
    "TEMP"                        = (Join-Path $DataRoot "tmp")
    "TMP"                         = (Join-Path $DataRoot "tmp")
    "LOCALAPPDATA"                = (Join-Path $DataRoot "localappdata")
    "VICTORY_CACHE_DIR"           = (Join-Path $DataRoot "cache")
    "VICTORY_DATA_DIR"            = (Join-Path $DataRoot "data")
    "VICTORY_CONFIG"              = (Join-Path $RepoRoot "victory.toml")
    "VICTORY_GAME_DIR"            = (Split-Path -Parent $TitleExe)
    "VICTORY_LOG"                 = "info"
    "VICTORY_FPS_COUNTER"         = "1"
    "VICTORY_PORT_CONSTANTS"      = "0"
    "VICTORY_PORT_DESCRIPTORS"    = "1"
    "VICTORY_PORT_DESCRIPTORS_CHECK" = "8"
    "VICTORY_PORT_DESCRIPTORS_EVERY" = "16"
    "VICTORY_HEAP_WORKER"         = "1"
    "VICTORY_SETTLE_ROOM"         = "1"
    "VICTORY_LOOKUP_CACHE"        = "1"
    "VICTORY_LEVELS_ON_DEMAND"    = "1"
    "VICTORY_ASYNC_SUBMIT"        = "1"
    "VICTORY_QUEUE2"              = "3"
    "VICTORY_WINDOW_UPLOAD"       = "1"
    "VICTORY_TABLE_STAGES"        = "1"
    "VICTORY_NEAR_WRITES"         = "1"
    "VICTORY_HEAP_LOCKS"          = "1"
    "VICTORY_CARD_CHANGED_LIST"   = "1"
    "VICTORY_SYNC_BESIDE"         = "1"
    "VICTORY_LIGHT_REFRESH"       = "1"
    "VICTORY_INDIRECT_WINDOW"     = "1"
    "VICTORY_TEXTURE_NO_WAIT"     = "1"
    "VICTORY_MERGE_GAP"           = "64"
    "VICTORY_MERGE_RUNS"          = "4096"
    "VICTORY_STAGING_POOL"        = "0"
    "VICTORY_COPY_PLAIN"          = "1"
    "VICTORY_JOIN_PARTS"          = "1"
    "VICTORY_BACK_OWN_VIEW"       = "1"
    "VICTORY_INDIRECT_GATHER"     = "1"
    "VICTORY_CARD_REHASH_RUNS"    = "1"
    "VICTORY_CARD_WINDOWS_MB"     = "2048"
    "VICTORY_CARD_BUFFERS_MIN_KB" = "64"
    "VICTORY_CARD_BUFFERS_MB"     = "1280"
    "VICTORY_TEXTURE_BACK"        = "1"
    "VICTORY_CARD_HASH_LEN"       = "1"
    "VICTORY_FILLS_PLAIN"         = "1"
    "VICTORY_STEP_INDEX"          = "1"
    "VICTORY_JOIN_COPIES"         = "1"
    "VICTORY_CARD_SYNC_BATCH"     = "1"
    "VICTORY_PARALLEL_REFRESH"    = "1"
    "VICTORY_HEAP_PASS_MARKED"    = "1"
    "VICTORY_LIST_REUSE"          = "1"
    "VICTORY_REAPER"              = "1"
}
if (-not [string]::IsNullOrWhiteSpace($Output)) {
    $envMap["VICTORY_OUTPUT"] = $Output
}
if ($AutoTune) {
    $tuned = & (Join-Path $PSScriptRoot "doctor.ps1") -AsHashtable
    foreach ($k in $tuned.Keys) {
        $envMap[$k] = $tuned[$k]
    }
}

$savedEnv = @{}
foreach ($k in $envMap.Keys) {
    $savedEnv[$k] = [Environment]::GetEnvironmentVariable($k, "Process")
    [Environment]::SetEnvironmentVariable($k, $envMap[$k], "Process")
}

try {
    & $exe run $TitleExe --execute --console $Console
} finally {
    foreach ($k in $envMap.Keys) {
        [Environment]::SetEnvironmentVariable($k, $savedEnv[$k], "Process")
    }
}
