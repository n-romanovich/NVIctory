param(
    [switch]$AsHashtable
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot

$cpu = Get-CimInstance Win32_Processor | Select-Object -First 1
$physicalCores = [int]$cpu.NumberOfCores
$logicalThreads = [int]$cpu.NumberOfLogicalProcessors

$gpus = @(Get-CimInstance Win32_VideoController | Where-Object { $_.Name -notmatch 'Virtual|Basic Display|Microsoft' })
$gpu = $gpus | Where-Object { $_.Name -match 'NVIDIA' } | Select-Object -First 1
if (-not $gpu) { $gpu = $gpus | Select-Object -First 1 }
$gpuName = if ($gpu) { $gpu.Name } else { "Unknown GPU" }
$vramBytes = if ($gpu -and $gpu.AdapterRAM) { [uint64]$gpu.AdapterRAM } else { 0 }
# AdapterRAM caps at 4 GiB in WMI 32-bit field; refine via registry qwMemorySize when available.
$qwMax = 0
Get-ChildItem "HKLM:\SYSTEM\ControlSet001\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}" -ErrorAction SilentlyContinue |
    Where-Object { $_.PSChildName -match '^\d+$' } | ForEach-Object {
        $p = Get-ItemProperty $_.PSPath -ErrorAction SilentlyContinue
        if ($p.'HardwareInformation.qwMemorySize' -and [uint64]$p.'HardwareInformation.qwMemorySize' -gt $qwMax) {
            $qwMax = [uint64]$p.'HardwareInformation.qwMemorySize'
        }
    }
if ($qwMax -gt $vramBytes) { $vramBytes = $qwMax }
$vramGb = [math]::Round($vramBytes / 1GB, 1)

$os = Get-CimInstance Win32_OperatingSystem
$totalRamGb = [math]::Round(($os.TotalVisibleMemorySize * 1KB) / 1GB, 1)
$freeRamGb = [math]::Round(($os.FreePhysicalMemory * 1KB) / 1GB, 1)
$pagefile = Get-CimInstance Win32_PageFileUsage -ErrorAction SilentlyContinue | Select-Object -First 1
$pageGb = if ($pagefile) { [math]::Round($pagefile.AllocatedBaseSize / 1024.0, 1) } else { 0 }

$recommendedWideCores = if ($logicalThreads -le 8) { "2" } elseif ($logicalThreads -le 12) { "4" } else { "6" }
$recommendedCardWinMb = if ($vramGb -ge 15) { "2048" } elseif ($vramGb -ge 11) { "1536" } else { "1024" }
$recommendedCardBufMb = if ($vramGb -ge 15) { "1280" } elseif ($vramGb -ge 11) { "1024" } else { "768" }

$tuneMap = @{
    "VICTORY_WIDE_CORES"      = $recommendedWideCores
    "VICTORY_CARD_WINDOWS_MB" = $recommendedCardWinMb
    "VICTORY_CARD_BUFFERS_MB" = $recommendedCardBufMb
    "VICTORY_THREAD_TICKET"   = "1"
}

if ($AsHashtable) {
    return $tuneMap
}

Write-Host "NVIctory Hardware Doctor"
Write-Host "========================"
Write-Host "[INFO] CPU      : $($cpu.Name.Trim()) ($physicalCores cores / $logicalThreads threads)"
Write-Host "[INFO] GPU      : $gpuName (~$vramGb GB VRAM)"
Write-Host "[INFO] RAM      : $totalRamGb GB total, $freeRamGb GB free (pagefile ~$pageGb GB)"

if ($gpuName -match 'NVIDIA') {
    Write-Host "[OK]   GPU      : NVIDIA GPU detected (Wave32 + VICTORY_THREAD_TICKET=1 recommended)"
} else {
    Write-Host "[WARN] GPU      : Non-NVIDIA GPU ($gpuName); ensure host SM 6.6 support"
}

if ($totalRamGb -lt 30 -and $pageGb -lt 16) {
    Write-Host "[WARN] Memory   : <30 GB physical RAM with <16 GB pagefile; recommend increasing pagefile to 24+ GB"
} else {
    Write-Host "[OK]   Memory   : Sufficient RAM + pagefile headroom"
}

$cfgPath = Join-Path $RepoRoot "victory.toml"
if (Test-Path $cfgPath) {
    Write-Host "[OK]   Config   : victory.toml found"
} else {
    Write-Host "[WARN] Config   : victory.toml missing (copy victory.example.toml to victory.toml)"
}

$releaseExe = Join-Path $RepoRoot "target\release\victory.exe"
if (Test-Path $releaseExe) {
    Write-Host "[OK]   Binary   : target\release\victory.exe present"
} else {
    Write-Host "[WARN] Binary   : target\release\victory.exe not built yet (run .\scripts\build.ps1)"
}

Write-Host ""
Write-Host "Recommended launch commands:"
Write-Host "  GUI Launcher       : .\target\release\victory.exe launcher (or double-click victory.exe)"
Write-Host "  Native 4K (no FG)  : .\scripts\run.ps1"
Write-Host "  High-FPS (FSR3 FG) : .\scripts\run.ps1 -Mode highfps"
Write-Host "  Green HUD counter  : VICTORY_FPS_COUNTER=1 (all, default) | fps (FPS only) | 0 (off)"
Write-Host "  In-game menus      : F1 = Settings, F3 = Live Stats"
