param(
    [Parameter(Mandatory)][string]$Game,
    [ValidateSet('A', 'B', 'C', 'D')][string]$Profile = 'B',
    [ValidateSet('series-s', 'series-x')][string]$Console = 'series-s',
    [ValidateSet('off', 'dlaa', 'quality', 'balanced', 'performance')][string]$Dlss = 'performance',
    [ValidateRange(2, 6)][int]$FrameGenX = 2,
    [switch]$FrameGen,
    [switch]$Warm,
    [int]$AutoA = 0
)
# Low-spec profile launcher for the 6 GB laptop: A/B/C/D differ in one group of
# switches each, so a run of each says what that group is worth.
#
#   A  the settings this fork already ships (no new switches)
#   B  A + VICTORY_GPU_RO_SKIP, PASSES_HOT, BACK_LAZY, BACK_ON_TOUCH
#   C  B + VICTORY_LEVELS_ON_DEMAND, THIN
#   D  C + AMD FSR 3 frame generation at -FrameGenX (30-35 presented from 15-18)
#
# Every run writes runs/lowspec-<profile>-<stamp>.log and prints where the frame
# went (tools/measure.py). Same save, same place, three minutes each.
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
# Prefer the merged tree's own build (target\release-gnu, made here), then your
# MSVC release, then a binary beside the launchers. Which one ran is printed.
$exe = Join-Path $root 'target\release-gnu\victory.exe'
if (-not (Test-Path -LiteralPath $exe)) { $exe = Join-Path $root 'target\release\victory.exe' }
if (-not (Test-Path -LiteralPath $exe)) { $exe = Join-Path $root 'victory.exe' }
if (-not (Test-Path -LiteralPath $exe)) { throw "No victory.exe in target\release-gnu, target\release or beside the launchers" }
Write-Host "binary: $exe"
if (-not (Test-Path -LiteralPath $Game)) { throw "Game not found: $Game" }
if (Get-Process victory -ErrorAction SilentlyContinue) {
    Write-Host "victory.exe is already running." -ForegroundColor Yellow
    exit 1
}

$keep = 'VICTORY_CONFIG', 'VICTORY_GAME_DIR', 'VICTORY_CACHE_DIR', 'VICTORY_DATA_DIR', 'VICTORY_STREAMLINE_DIR', 'VICTORY_FIDELITYFX_DIR'
Get-ChildItem Env:VICTORY_* -ErrorAction SilentlyContinue | Where-Object { $_.Name -notin $keep } | ForEach-Object { Remove-Item "Env:$($_.Name)" }

$gameDir = Split-Path -Parent (Resolve-Path -LiteralPath $Game)
$set = [ordered]@{
    VICTORY_GAME_DIR             = $gameDir
    VICTORY_LOG                  = 'info'      # the frame line tools/measure.py reads
    VICTORY_PIPELINE_BOOK        = '1'
    VICTORY_FRAME_INTERVAL_MS    = '16.667'

    # 6 GB of video memory
    VICTORY_DYNAMIC_SLOTS        = '524288'
    VICTORY_MAX_PRELUDES         = '32'
    VICTORY_CARD_BUFFERS_MB      = '1024'
    VICTORY_CARD_WINDOWS_MB      = '512'
    VICTORY_TEXTURE_ROOM_PERCENT = '94'
    VICTORY_PAGE_POOL            = '1'
    VICTORY_STAGING_PACK         = '1'

    # the submitting thread
    VICTORY_WAIT_RESIDENT        = '0'
    VICTORY_JOIN_COPIES          = '0'
    VICTORY_REFRESH_ONCE         = '0'
    VICTORY_CARD_REHASH_RUNS     = '1'
    VICTORY_BACK_OWN_VIEW        = '1'
    VICTORY_WIDE_MERGE           = '1'
    VICTORY_MIRROR_FAST          = '1'
    VICTORY_PIPELINE_WAIT_MS     = '20'
    VICTORY_NO_WATCHDOG          = '1'
    VICTORY_ASYNC_SUBMIT         = '1'
    VICTORY_QUEUE2               = '1'
    VICTORY_INDIRECT_WINDOW      = '1'
    VICTORY_TEXTURE_NO_WAIT      = '1'
    VICTORY_COPY_PLAIN           = '1'
    VICTORY_WIDE_TEXTURES        = '1'
    VICTORY_INDIRECT_GATHER      = '1'
    VICTORY_LATE_WAIT_LISTS      = '1024'
    VICTORY_CARD_FILLS_BATCH     = '0'
    VICTORY_GATHER_DISPATCH      = '0'
    VICTORY_RELAY                = '2'
    VICTORY_WIDE_BACK            = '1'
    VICTORY_RELAY_COPY           = '1'
    VICTORY_CARD_STEPS           = '2'
    VICTORY_INDIRECT_BATCH       = '2'
    VICTORY_MAP_THREADS          = '1'
    VICTORY_CARD_AWAKE           = '0'
    VICTORY_SHOW_AFTER           = '1'
    VICTORY_JOIN_PARTS           = '8'
    VICTORY_UPLOAD_AHEAD         = '1'
    VICTORY_CARD_BUFFERS_MIN_KB  = '64'
    VICTORY_POOL_DISCARD         = '1'
    VICTORY_FILL_TITLE           = '1'
    VICTORY_PARTIAL_DELTA        = '1'
    VICTORY_BAKE_DELTA           = '1'
    VICTORY_MAP_LOCK_FINE        = '1'
    VICTORY_POOL_CAP             = '1'
    VICTORY_TABLE_MEMO           = '1'
    VICTORY_LIST_ALIAS_EXACT     = '1'
    VICTORY_LIST_HOLD            = '1'
    VICTORY_EARLY_TEXTURES_MS    = '40'
    VICTORY_BAKE_TEXTURES_MS     = '10000'
    VICTORY_HEAP_PASS_MAX        = '0'
    VICTORY_HEAP_CHANGED_MAX     = '0'
    VICTORY_LEAVE_OUT            = '02384a60fda6f2d0,5dc3b25986622949,6f225b641c5b0708'
    VICTORY_WC_NO_BACK           = '1'
    VICTORY_WC_NO_BACK_MIN_KB    = '1024'
    VICTORY_SYNC_IN_PLACE        = '1'
    VICTORY_SPANS_QUICK          = '1'
    VICTORY_SYNC_FINE            = '1'
    VICTORY_HEAP_SYNC_FIRST      = '1'
    VICTORY_HEAP_SYNC_AT_SUBMIT  = '1'
    VICTORY_SOFT_VIEWS           = 'copies'
    VICTORY_SAMPLERS_MADE        = '1'
    VICTORY_TABLE_NAMED_ONLY     = '1'
    VICTORY_QUEUE_MARKS          = '1'
    VICTORY_PORT_CONSTANTS       = '1'
    VICTORY_EARLY_DEPTH          = '1'

    # the merged copy path (scarlett 80 ms changes on this fork)
    VICTORY_COPY_BESIDE          = '1'
    VICTORY_STORE_BESIDE         = '1'
}

# B: the four switches the audit measures, each aimed at the submitting thread
# or the copy-back. GPU_RO_SKIP clips GPU-read-only sub-ranges out of shader
# write declarations (RTX 3080: -74% card-step fills, preparing -10.6 ms).
if ($Profile -in 'B', 'C', 'D') {
    $set.VICTORY_GPU_RO_SKIP    = '1'
    $set.VICTORY_PASSES_HOT     = '1'
    $set.VICTORY_BACK_LAZY      = '1'
    $set.VICTORY_BACK_ON_TOUCH  = '1'
}

# C: video memory. Levels on demand takes tiles only for the levels the title
# holds (2.2-3.0 GB by its own account); THIN records and translates lists on
# worker threads instead of the submitting one.
if ($Profile -in 'C', 'D') {
    $set.VICTORY_LEVELS_ON_DEMAND = '1'
    $set.VICTORY_THIN             = '1'
}

# DLSS Super Resolution: keeps the GPU cost down, which matters here (the card
# was 84-92% busy). Same mode in every profile, so A/B/C/D stay comparable.
if ($Dlss -ne 'off') {
    $sl = if ($env:VICTORY_STREAMLINE_DIR) { $env:VICTORY_STREAMLINE_DIR } else { Join-Path (Split-Path -Parent $root) 'VIctory-NVIDIA\nvidia-sdk\Streamline\bin\x64' }
    if (Test-Path (Join-Path $sl 'sl.interposer.dll')) {
        $set.VICTORY_DLSS = '1'
        $set.VICTORY_DLSS_MODE = $Dlss
        $set.VICTORY_STREAMLINE_DIR = (Resolve-Path -LiteralPath $sl).ProviderPath
    } else {
        Write-Host "No NVIDIA Streamline files in ${sl}: running without DLSS." -ForegroundColor Yellow
    }
}

# D: AMD FSR 3 frame generation. This is what turns 15-18 fps into 30-35
# presented; it needs the FidelityFX DLLs and a little video memory left over.
if ($Profile -eq 'D' -or $FrameGen) {
    $fx = if ($env:VICTORY_FIDELITYFX_DIR) { $env:VICTORY_FIDELITYFX_DIR } else { Join-Path (Split-Path -Parent $root) 'VIctory-NVIDIA\amd-sdk\FidelityFX\bin' }
    if (-not (Test-Path (Join-Path $fx 'amd_fidelityfx_framegeneration_dx12.dll'))) {
        Write-Host "No AMD FSR 3 files in ${fx}: frame generation will not start." -ForegroundColor Yellow
    } else {
        $fx = (Resolve-Path -LiteralPath $fx).ProviderPath
        $set.VICTORY_FSR_FRAMEGEN = '1'
        $set.VICTORY_FIDELITYFX_DIR = $fx
        $set.VICTORY_FRAMEGEN_X = [string]$FrameGenX
        $set.VICTORY_TEXTURE_ROOM_PERCENT = if ($FrameGenX -gt 2) { '74' } else { '80' }
    }
}

if ($AutoA -gt 0) { $set.VICTORY_AUTO_A = "$AutoA" }

foreach ($k in $set.Keys) { Set-Item -Path "Env:$k" -Value $set[$k] }

if ($Warm) {
    Write-Host "Translating shaders and making used pipelines once (this is the 500-700 ms hitch you see in play)..." -ForegroundColor Cyan
    & $exe shaders $gameDir
    & $exe warm --used
}

$runsDir = Join-Path $root 'runs'
New-Item -ItemType Directory -Force -Path $runsDir | Out-Null
$stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
$logPath = Join-Path $runsDir "lowspec-$Profile-$stamp.log"

Write-Host "=== profile $Profile (release, $Console, Dlss=$Dlss, frame gen $(if ($set.Contains('VICTORY_FSR_FRAMEGEN')) { "FSR ${FrameGenX}x" } else { 'off' })) ===" -ForegroundColor Green
Write-Host "Log: $logPath"
$ErrorActionPreference = 'Continue'
if ($Profile -eq 'D') {
    # The goal configuration: the Series S scene the card can push, DLSS upscaling
    # (FSR 3 frame generation never runs without it: `play.rs`, `settings`), then
    # FSR 3 doubling the presented rate. 15-18 rendered frames become 30-35 shown.
    # In this profile -Dlss picks the scene size: performance 960x540, balanced
    # 1114x626, quality 1280x720, all presented at 720p.
    # `play`'s own settings list would put levels back to 0, so C's video-memory
    # change is repeated here; the B switches are not in that list and stand.
    & $exe play $Game --series-s --dlss $Dlss --fg-type fsr --framegen $FrameGenX --fps 1000 --set VICTORY_LEVELS_ON_DEMAND=1 2>&1 | Tee-Object -FilePath $logPath
} else {
    & $exe run $Game --execute --console $Console 2>&1 | Tee-Object -FilePath $logPath
}

Write-Host ""
python (Join-Path $root 'tools\measure.py') $logPath
exit $LASTEXITCODE
