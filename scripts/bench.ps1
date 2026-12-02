param(
    [ValidateSet("baseline0", "baseline1", "current", "custom")]
    [string]$Preset = "current",
    [ValidateSet("diag", "perf", "release")]
    [string]$BuildProfile = "diag",
    [ValidateSet("series-x", "series-s")]
    [string]$Console = "series-x",
    [switch]$Build,
    [double]$BenchSecs = 20,
    [double]$MaxSecs = 300,
    [int]$Warmup = 5,
    [double]$WaitWorldSecs = 0,
    [string]$Label = "",
    [string]$DataRoot = "",
    [string]$TitleExe = "",
    [switch]$NoAutoEnter,
    [switch]$NoShots,
    [hashtable]$ExtraEnv = @{}
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($Label)) { $Label = $Preset }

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

foreach ($sub in @("cache", "data", "tmp", "localappdata", "logs", "shots")) {
    New-Item -ItemType Directory -Force -Path (Join-Path $DataRoot $sub) | Out-Null
}

if ([string]::IsNullOrWhiteSpace($TitleExe)) {
    $TitleExe = $env:VICTORY_TITLE_EXE
}
if ([string]::IsNullOrWhiteSpace($TitleExe) -and -not [string]::IsNullOrWhiteSpace($gameDir) -and (Test-Path $gameDir)) {
    $foundExe = Get-ChildItem -Path $gameDir -Filter "*.exe" -File | Select-Object -First 1
    if ($null -ne $foundExe) { $TitleExe = $foundExe.FullName }
}
if ([string]::IsNullOrWhiteSpace($TitleExe) -or -not (Test-Path $TitleExe)) {
    throw "Could not resolve title executable; configure game_dir in victory.toml or pass -TitleExe"
}

if ($Build) {
    Write-Host "[bench] Building ($BuildProfile)..."
    $prevRustFlags = $env:RUSTFLAGS
    try {
        if ($BuildProfile -eq "diag") {
            cargo build --manifest-path "$RepoRoot\Cargo.toml" --profile diag -p victory --features diagnostics
        } elseif ($BuildProfile -eq "perf") {
            $env:RUSTFLAGS = "-C target-cpu=x86-64-v3"
            cargo build --manifest-path "$RepoRoot\Cargo.toml" --profile perf -p victory
        } else {
            cargo build --manifest-path "$RepoRoot\Cargo.toml" --release -p victory
        }
        if ($LASTEXITCODE -ne 0) { throw "Build failed with exit code $LASTEXITCODE" }
    } finally {
        $env:RUSTFLAGS = $prevRustFlags
    }
}

$exe = Join-Path $RepoRoot "target\$BuildProfile\victory.exe"
if (-not (Test-Path $exe)) {
    throw "Missing binary $exe (pass -Build first)"
}

$stamp = Get-Date -Format "yyyyMMdd_HHmmss"
$safeLabel = ($Label -replace '[^a-zA-Z0-9._-]', '_')
$jsonOut = Join-Path $DataRoot "logs\bench_${safeLabel}_${stamp}.json"
$logOut = Join-Path $DataRoot "logs\victory_${safeLabel}_${stamp}.log"
$shotDir = Join-Path $DataRoot "shots\${safeLabel}_${stamp}"

$envMap = @{
    "TEMP"                     = (Join-Path $DataRoot "tmp")
    "TMP"                      = (Join-Path $DataRoot "tmp")
    "LOCALAPPDATA"             = (Join-Path $DataRoot "localappdata")
    "VICTORY_CACHE_DIR"        = (Join-Path $DataRoot "cache")
    "VICTORY_DATA_DIR"         = (Join-Path $DataRoot "data")
    "VICTORY_LOG"              = "info"
    "VICTORY_FRAME_LOG"        = "1"
    "VICTORY_CARD_METER"       = "1"
    "VICTORY_FPS_COUNTER"      = "0"
    "VICTORY_BENCH_LABEL"      = $Label
    "VICTORY_BENCH_SECS"       = "$BenchSecs"
    "VICTORY_BENCH_MAX_SECS"   = "$MaxSecs"
    "VICTORY_BENCH_WARMUP"     = "$Warmup"
    "VICTORY_BENCH_WAIT_WORLD_SECS" = "$WaitWorldSecs"
    "VICTORY_BENCH_OUT"        = $jsonOut
    "VICTORY_BENCH_AUTO_ENTER" = $(if ($NoAutoEnter) { "0" } else { "1" })
}
if (-not $NoShots) {
    $envMap["VICTORY_BENCH_SHOT_DIR"] = $shotDir
}
if (-not [string]::IsNullOrWhiteSpace($gameDir)) {
    $envMap["VICTORY_GAME_DIR"] = $gameDir
}
if (Test-Path $configPath) {
    $envMap["VICTORY_CONFIG"] = $configPath
}

$baseline0Env = @{
    "VICTORY_HEAP_WORKER"         = "1"
    "VICTORY_SETTLE_ROOM"         = "1"
    "VICTORY_LOOKUP_CACHE"        = "1"
    "VICTORY_LEVELS_ON_DEMAND"    = "1"
    "VICTORY_ASYNC_SUBMIT"        = "1"
    "VICTORY_QUEUE2"              = "1"
    "VICTORY_INDIRECT_WINDOW"     = "1"
    "VICTORY_TEXTURE_NO_WAIT"     = "1"
    "VICTORY_MERGE_GAP"           = "64"
    "VICTORY_MERGE_RUNS"          = "4096"
    "VICTORY_STAGING_POOL"        = "1"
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
}

$baseline1Env = $baseline0Env.Clone()
$baseline1Env["VICTORY_PARALLEL_REFRESH"] = "1"
$baseline1Env["VICTORY_HEAP_PASS_MARKED"] = "1"
$baseline1Env["VICTORY_LIST_REUSE"]       = "1"
$baseline1Env["VICTORY_REAPER"]           = "1"

$currentEnv = $baseline1Env.Clone()
$currentEnv["VICTORY_WINDOW_UPLOAD"]          = "1"
$currentEnv["VICTORY_QUEUE2"]                 = "3"
$currentEnv["VICTORY_TABLE_STAGES"]           = "1"
$currentEnv["VICTORY_NEAR_WRITES"]            = "1"
$currentEnv["VICTORY_HEAP_LOCKS"]             = "1"
$currentEnv["VICTORY_CARD_CHANGED_LIST"]      = "1"
$currentEnv["VICTORY_SYNC_BESIDE"]            = "1"
$currentEnv["VICTORY_LIGHT_REFRESH"]          = "1"
$currentEnv["VICTORY_PORT_CONSTANTS"]         = "0"
$currentEnv["VICTORY_PORT_DESCRIPTORS"]       = "1"
$currentEnv["VICTORY_PORT_DESCRIPTORS_CHECK"] = "8"
$currentEnv["VICTORY_PORT_DESCRIPTORS_EVERY"] = "16"

switch ($Preset) {
    "baseline0" { foreach ($k in $baseline0Env.Keys) { $envMap[$k] = $baseline0Env[$k] } }
    "baseline1" { foreach ($k in $baseline1Env.Keys) { $envMap[$k] = $baseline1Env[$k] } }
    "current"   { foreach ($k in $currentEnv.Keys) { $envMap[$k] = $currentEnv[$k] } }
    "custom"    { }
}

$doctorScript = Join-Path $PSScriptRoot "doctor.ps1"
if ((Test-Path $doctorScript) -and $Preset -ne "custom") {
    $autoTune = & $doctorScript -AsHashtable
    foreach ($k in @("VICTORY_CARD_WINDOWS_MB", "VICTORY_CARD_BUFFERS_MB")) {
        if ($autoTune.ContainsKey($k) -and $envMap.ContainsKey($k)) {
            if ([int]$autoTune[$k] -lt [int]$envMap[$k]) {
                $envMap[$k] = $autoTune[$k]
            }
        }
    }
}

foreach ($k in $ExtraEnv.Keys) {
    $envMap[$k] = [string]$ExtraEnv[$k]
}

$savedEnv = @{}
foreach ($k in $envMap.Keys) {
    $savedEnv[$k] = [Environment]::GetEnvironmentVariable($k, "Process")
    [Environment]::SetEnvironmentVariable($k, $envMap[$k], "Process")
}

Write-Host "[bench] Running $Label ($BuildProfile, $Console) -> $jsonOut (log: $logOut, shots: $shotDir)"
$sw = [System.Diagnostics.Stopwatch]::StartNew()
Push-Location $RepoRoot
$exitCode = 1
try {
    $ErrorActionPreference = "Continue"
    & $exe run $TitleExe --execute --console $Console 2>&1 |
        ForEach-Object { if ($_ -is [System.Management.Automation.ErrorRecord]) { $_.Exception.Message } else { $_ } } |
        Out-File -FilePath $logOut -Encoding utf8
    $exitCode = $LASTEXITCODE
} finally {
    $ErrorActionPreference = "Stop"
    Pop-Location
    foreach ($k in $envMap.Keys) {
        [Environment]::SetEnvironmentVariable($k, $savedEnv[$k], "Process")
    }
}
$sw.Stop()

Write-Host "[bench] Finished in $([math]::Round($sw.Elapsed.TotalSeconds, 1))s with exit code $exitCode"
if (Test-Path $jsonOut) {
    Get-Content $jsonOut -Raw
} else {
    Write-Warning "No benchmark JSON written at $jsonOut"
    exit 1
}
