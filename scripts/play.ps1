# victory-scarlett-3070: the one launcher.

# -Console   series-s (default) or series-x.
# -Res       auto (default: the console's), 720, 1440, 1080to1440, 4k.
# -Dlss      off, dlaa, quality (fg default), balanced, performance.
# -FrameGen / -NoFrameGen
#            FSR 3 or DLSS frame generation; on by default in the fg preset.
# -FrameGenX 2 to 6 frames shown per one rendered (2 is right for 8 GB cards).
# -FgType    fsr (default), dlss, auto.
# -Hooks     the memory hooks (can show a few small textures with old contents).
# -RayTracing
#            the title's own ray tracing: better light, much slower on 8 GB.
# -ProbeRays the title's light probes run with every ray a miss (the default
#            picture with ray tracing off in the fg preset); otherwise the
#            ambient stand-in is used.
# -FacesFix  keep the face-mesh relocation pass (VICTORY_LEAVE_OUT without it).
# -Fps       a frame rate cap; 0 (default) is no cap.
# -AutoA     seconds of A pressed by itself through the start screens.
# -Prewarm   auto (default: when the build or a translation setting changed),
#            yes, or no. Runs `victory preload`: every shader, then the
#            pipelines, stored in the cache and resumable where stopped.
# -OnlyPrewarm  prepare and stop, without starting the game.
# -ClearShaders delete the shaders and pipelines made so far, then carry on.
# -Cache / -Data  the shader/pipeline caches and the saves.
# -More      other switches: a hashtable (-More @{VICTORY_X='1'}) or
#            NAME=VALUE pairs, comma-separated; NAME= unsets one.
# -Set       the same NAME=VALUE pairs, for start.cmd and Steam launch options.
# -NoBuild     skip automatic build of victory.exe (default: auto if binary missing)
# -ForceBuild  force rebuild of victory.exe even if it exists
# -NoSdks      skip automatic SDK downloads (default: download NVIDIA + AMD if missing)
# -ForceSdks   force SDK download even if files exist
# -NoD3d12     skip automatic D3D12 Agility SDK download (default: auto if missing)
# -ForceD3d12  force D3D12 download even if files exist
#
# Run it from a normal window, not as administrator: the graphics driver keeps
# its shader cache per user. Every run writes runs\play-<stamp>.log.
[CmdletBinding()]
param(
    [string]$Game = '',
    [string]$Exe = '',
    [ValidateSet('release', 'diag', 'diagfast', 'release-gnu')][string]$Build = 'release',
    [string]$Victory = '',
    [ValidateSet('series-s', 'series-x')][string]$Console = 'series-s',
    [ValidateSet('auto', 'native', '720', '1440', '1080to1440', '4k')][string]$Res = 'auto',
    [ValidateSet('fg', 'scarlett', 'plain', 'safe')][string]$Preset = 'fg',
    [ValidateSet('off', 'dlaa', 'quality', 'balanced', 'performance')][string]$Dlss = 'quality',
    [switch]$FrameGen,
    [switch]$NoFrameGen,
    [ValidateRange(2, 6)][int]$FrameGenX = 2,
    [ValidateSet('auto', 'dlss', 'fsr')][string]$FgType = 'fsr',
    [switch]$Hooks,
    [switch]$RayTracing,
    [switch]$ProbeRays,
    [switch]$FacesFix,
    [ValidateRange(0, 1000)][int]$Fps = 0,
    [int]$AutoA = 0,
    [ValidateSet('auto', 'yes', 'no')][string]$Prewarm = 'auto',
    [switch]$OnlyPrewarm,
    [switch]$ClearShaders,
    [switch]$Check,
    [ValidateRange(0, 3)][int]$MipDrop = 1,
    [int]$CardBuffersMB = 1024,
    [int]$CardWindowsMB = 512,
    [string]$Cache = '',
    [string]$Data = '',
    [object[]]$More = @(),
    [string[]]$Set = @(),
    [switch]$NoBuild,
    [switch]$ForceBuild,
    [switch]$NoSdks,
    [switch]$ForceSdks,
    [switch]$NoD3d12,
    [switch]$ForceD3d12
)



exit $code
