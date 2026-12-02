param(
    [string]$Log = "",
    [int]$Jobs = 6,
    [string]$BuildProfile = "release",
    [string]$DataRoot = ""
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
$victory = Join-Path $RepoRoot "target\$BuildProfile\victory.exe"
if (-not (Test-Path $victory)) { throw "Missing $victory" }

$cfgPath = Join-Path $RepoRoot "victory.toml"
$gameDir = $env:VICTORY_GAME_DIR
$cfgDataDir = ""
if (Test-Path $cfgPath) {
    foreach ($line in Get-Content $cfgPath) {
        if ([string]::IsNullOrWhiteSpace($gameDir) -and $line -match '^\s*game_dir\s*=\s*[''"](.+?)[''"]') { $gameDir = $Matches[1] }
        if ([string]::IsNullOrWhiteSpace($cfgDataDir) -and $line -match '^\s*data_dir\s*=\s*[''"](.+?)[''"]') { $cfgDataDir = $Matches[1] }
    }
}
if ([string]::IsNullOrWhiteSpace($DataRoot)) {
    $DataRoot = if ($env:VICTORY_DATA_ROOT) { $env:VICTORY_DATA_ROOT } elseif ($cfgDataDir) { Split-Path -Parent $cfgDataDir } else { Join-Path $RepoRoot ".victory_data" }
}
if ([string]::IsNullOrWhiteSpace($gameDir) -or -not (Test-Path $gameDir)) { throw "Missing game_dir" }

if ([string]::IsNullOrWhiteSpace($Log)) {
    $logsDir = Join-Path $DataRoot "logs"
    if (Test-Path $logsDir) {
        $f = Get-ChildItem $logsDir -Filter "victory_*.log" | Sort-Object LastWriteTime -Descending | Select-Object -First 1
        if ($f) { $Log = $f.FullName }
    }
}

$tmpHashes = Join-Path $env:TEMP "nvictory_prewarm_hashes.txt"
$env:VICTORY_HOST_WAVE = "32"
$env:VICTORY_VIEW_LIMIT = "1000000"

if ($Log -and (Test-Path $Log)) {
    $hashes = [System.Collections.Generic.HashSet[string]]::new()
    Get-Content $Log | ForEach-Object {
        foreach ($m in [regex]::Matches($_, '\b([0-9a-f]{16})\b')) {
            [void]$hashes.Add($m.Groups[1].Value)
        }
    }
    if ($hashes.Count -gt 0) {
        $hashes | Set-Content $tmpHashes
        Write-Host "[prewarm] Warming $($hashes.Count) active shaders from $Log on $Jobs threads..."
        & $victory translate $gameDir --warm $tmpHashes --jobs $Jobs
        exit $LASTEXITCODE
    }
}

Write-Host "[prewarm] No active shader log found; warming all shaders in $gameDir on $Jobs threads..."
& $victory translate $gameDir --warm all --jobs $Jobs
exit $LASTEXITCODE
