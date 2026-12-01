# OP-lite

OP-lite runs the Xbox Series X build of the game natively on a Windows PC, from files you supply yourself.
It is a fork of [cool_fox](https://github.com/codec-d/cool_fox) (itself a fork of [VIctory](https://github.com/Marvisak/VIctory)),
tuned for **NVIDIA RTX cards** with the goal of a stable 30 fps at native 1440p without giving up any of the picture.
It is not there yet, but it is a lot closer than where it started.

**This repository contains no game files, code or assets.** You need your own copy of the game. OP-lite is not affiliated
with or endorsed by the game's developer or publisher.

## Run it (best settings)

Requirements: Windows 10/11 x64, an AVX2 CPU, a Direct3D 12 GPU with shader model 6.6 and mesh shaders (tested on an
RTX 4080 SUPER), 32 GB RAM, the pinned Rust toolchain and the MSVC build tools with a Windows SDK, and your own dump of the game.

```powershell
git clone https://github.com/Op-lite/OP-lite
cd OP-lite
git checkout scarlett-fox
cargo build --profile diagfast -p victory --features diagnostics,mimalloc
.\Play-OPlite.cmd "D:\Games\YourGameFolder"
```

That's it: `Play-OPlite.cmd` runs `scripts\play-best.ps1`, which sets every switch listed under
[Best settings](#best-settings) and starts the game. The game window is titled **Op-lite** and shows fps, ms, draws and
shader status in its caption.

- **First start:** expect a minute or two of stutter while pipelines are compiled (the caption says
  `COMPILING SHADERS (n left)`, then `WARMED UP`). Later starts are faster.
- **Pipelines kept across runs:** the launcher sets `VICTORY_SAMPLERS_KEEP=1` (VIctory-NVIDIA's static sampler order,
  `VICTORY_SAMPLER_ORDER`, with their `VICTORY_LIBRARY_STATIC_SAMPLERS=primed`): every static sampler is listed in
  `pipelines\static-samplers.txt` and made first, in that order, at every start, so the ~2,000 pipelines with static
  samplers keep their sampler places and are loaded from the library instead of being compiled again each run (they
  were kept out of it by `VICTORY_SAMPLERS_MADE=1` against banding). Deleting that list makes them compile once more.
  `VICTORY_SAMPLERS_CHECK=1` (diagnostics) makes every loaded pipeline again and compares the driver blobs
  (`GetCachedBlob`), pipelines without static samplers as the control; the counts are in the log.
- **Pipeline compiles while loading:** `VICTORY_PIPE_SLOW_IDLE=1` (here: `VICTORY_PIPELINE_SLOW_QUIET=all`) lets
  pipelines known to compile slowly use all workers when nothing else was queued for 2 s; `VICTORY_PIPE_BOOST=1` adds
  workers up to all logical processors that make only pipelines a draw asked for, and only while a draw waits;
  `VICTORY_PIPE_NO_WAIT_SLOW_MS=5000` lets a frame go on without a pipeline that took 5 s or more to compile before,
  instead of waiting its 500 ms budget in every frame for a compile of 20-40 s (its draws are skipped until it is
  made); `VICTORY_LIBRARY_SAVE_S=10` writes the library every 10 s when pipelines were added. All are set by the
  launcher.
- **DLSS (DLAA at native resolution):** needs NVIDIA Streamline 2.14 (`nvngx_dlss.dll`, `sl.interposer.dll`, `sl.common.dll`,
  `sl.dlss.dll`). Set `$env:VICTORY_STREAMLINE_DIR` to its `bin\x64` folder before starting, or remove `VICTORY_DLSS` from the
  script to use the game's own upscaler.
- **Keyboard and mouse:** on by default (`VICTORY_KEYBOARD_EVENTS=1`, `VICTORY_NATIVE_INPUT=1`). Point
  `$env:VICTORY_NATIVE_KEYS` at a key file (GTA V Enhanced-style layout). The mouse is only captured when **no controller
  is connected** — turn the controller off, then click into the window. Left Alt or the Windows key frees the cursor.
- **Ray tracing:** off. Add `$env:VICTORY_BVH_BUILDER = "1"` to turn the game's ray tracing on (correct indoor light, but
  roughly 95-150 ms a frame today and a long first warm-up).

## Performance (RTX 4080 SUPER, Ryzen 7 9800X3D, 32 GB, 2560x1440 native, DLSS DLAA, ray tracing off)

Frame times are medians of 5-second averages. Lower is better; 33.3 ms = 30 fps.

| When | Build | 6-minute route (new game) | Busiest open world (>8k draws) | Hand-played open world |
|---|---|---|---|---|
| 2026-11-27 morning | best of the day (run-353) | 39.4 ms (slowest 10 %: 52 ms) | ~56 ms | 53-58 ms |
| 2026-11-27 evening | + mimalloc, fat LTO, descriptor fills aside | 37.9 ms | 51.5 ms | 44 ms |
| 2026-11-28 | + stale-table fix, leak fix, open lists | 37.7 ms (slowest 10 %: 51 ms) | 51.1 ms | 47-48 ms |
| **2026-11-28** | **+ faster page guards (current)** | **35.6 ms (slowest 10 %: 49 ms)** | — | — |

By scene in hand-played sessions with the current settings: menus and loading 33 ms (30 fps); quiet areas 39-41 ms;
busy streets 45-47 ms; the busiest city scenes and police chases 55-65 ms. Memory: about 32-34 GB of process commit, now
flat over long sessions (it used to keep climbing). Ray tracing on: 95-150 ms.

## What was fixed

- **Speed**
  - mimalloc as the allocator and a fat-LTO build profile (`diagfast`): about −5 ms in busy scenes.
  - Descriptor slots are made on threads of ours instead of the game's recording threads (`VICTORY_FILL_ASIDE`).
  - Write faults and page protection changes no longer wait on the guards' lock (`VICTORY_GUARDS_FAST`, with a
    `=verify` mode that proves no write is missed).
  - New command lists are left open instead of closed and reset ~200 times a frame (`VICTORY_LISTS_OPEN`, `VICTORY_BATCH_KEEP`).
  - The GPU keep-awake loop is off (`VICTORY_CARD_AWAKE=0`); send buffers sized to stop RAM churn (`VICTORY_SEND_SPARE_MB=768`).
- **Stability and memory**
  - A leak of placed-texture view shapes that filled memory after ~40 minutes and halved the frame rate
    (`VICTORY_PLACED_PAD_IGNORE`, `VICTORY_OWNERLESS_VIEWS`).
  - Stale descriptor tables reused across lists cut at waits (`VICTORY_CUT_TABLES`).
  - Noisy/flickering faces (pool pages given back while textures still showed them).
  - Freezes from big batch page mappings (`VICTORY_SOFT_VIEWS=copies`), smaller page sections (`VICTORY_SECTION_PAGES`).
- **Picture**
  - Dark square tiles on water (`VICTORY_LOOPS_WAVE`, `VICTORY_LDS_FIRST_INIT`).
  - A band at the bottom of the screen from compute groups over the 65,535 limit (`VICTORY_GROUPS_SPLIT=2`).
  - Rooms too dark without ray tracing: the ambient light stand-in is on, with a fixed depth lookup
    (`VICTORY_AMBIENT=0.8`, `VICTORY_AMBIENT_AIR=1.5`, `VICTORY_AMBIENT_MOST=2`).
  - Streamed textures that changed without notice are re-checked while shown (`VICTORY_TEX_RECHECK`).
  - DLSS DLAA in place of the game's upscaler (`VICTORY_DLSS=dlaa`).
- **Sound and input**
  - TVs, radios and phone calls are heard (audio DSP mono convolution, `VICTORY_DSP_CONVOLVE`; `VICTORY_OPUS_RESULT`).
  - Native keyboard and mouse with live-editable keys.

## How it works (the hooks)

The console has one pool of memory shared by CPU and GPU; a PC has RAM and VRAM. OP-lite keeps the game's memory where the
game expects it and gives the GPU copies of what each submission reads:

- **Write tracking:** the game's memory is watched with page guards and Windows write-watch; only pages written since the
  last submission are copied (`refresh`), on several threads.
- **Card copies and copy-back:** buffers the GPU writes are compared on the card and only changed bytes come back into the
  game's memory, on a relay thread (`VICTORY_RELAY`, `VICTORY_WIDE_BACK`, `VICTORY_CARD_STEPS`).
- **Submissions:** the game's command lists are recorded into our own D3D12 lists, joined and sent by a thread of ours
  (`VICTORY_ASYNC_SUBMIT`, `VICTORY_JOIN_PARTS`, `VICTORY_QUEUE_MARKS`).
- **Descriptors:** the game's descriptor tables are memoized and filled off the recording threads
  (`VICTORY_TABLE_MEMO`, `VICTORY_FILL_ASIDE`).
- **Textures:** uploaded on a copy queue of their own, de-tiled and re-checked while shown; a slot shows a texture only
  after its upload ran.
- **Shaders:** the console's shaders are translated to DXIL; wave64 programs run on 32-wide NVIDIA waves
  (`VICTORY_WAVE_PAIRS_FIRST`, `VICTORY_LOOPS_WAVE`); pipelines are compiled on worker threads and kept in a library.
- **Memory mapping:** the game's batch page mappings are kept as copies mapped only when touched; pool pages are given
  back when nothing shows them.
- **Ray tracing:** the console's BVH node test is emulated in the shader; the game's own structure builder runs translated.

Every `VICTORY_...` switch is described in a comment where it is read. Upstream commands and debugging switches:
[docs/README-fxceless.md](docs/README-fxceless.md).

## Best settings

The full list is in [scripts/play-best.ps1](scripts/play-best.ps1). Everything new is off by default in the code and
turned on only by that script, so the plain build behaves like the base.

## Known issues

- Some close-up terrain renders black (the terrain virtual-texture cache stays empty); the far version is fine.
  `VICTORY_PRECOMPILED=1` (the game's own precompiled compute pipelines) is an untested option against it.
- Floors indoors look too shiny without ray tracing.
- The busiest scenes (city, chases) are still around 55-65 ms; the limit is CPU-side copying of the game's memory.
- Ray tracing works but is slow (software BVH walk).
- The first start of a new build stutters while pipelines compile.

## Credits

This is a tree of other people's work with more on top. Commits taken from elsewhere name their source.

- **[VIctory](https://github.com/Marvisak/VIctory)** by Marvisak and contributors: loader, runtime services, D3D12 back end, shader recompiler.
- **[cool_fox](https://github.com/codec-d/cool_fox)** by codec-d: the base this fork is built on.
- **fxceless/victory-fork**, **avatarmanz (VIctory-7900XTX)**, **DexNom**, **Belobug**, **myokex**, **Geckomacabre**,
  **cxy0072019-sketch**: earlier work this tree carries.
- **[VIctory-NVIDIA](https://github.com/trustno1-coder/VIctory-NVIDIA)** (trustno1-coder): audio DSP convolution (PR #77),
  placed-view leak fix, open host lists.
- **Dolores / Whiplash** (Trexies): the ambient stand-in depth lookup fixes.
- **[victory-memory-stack](https://github.com/skornuta/victory-memory-stack)** (skornuta), **VIctoryUnified**, **AnyXboxX**,
  **XCL**: read for ideas (texture re-check schedule, host-read wait, guard-free write tracking).
- The **K&M kit** (Vertex native keyboard & mouse) for the input code.
- This fork's changes were made with [Claude Code](https://claude.com/claude-code).

## Imported from VIctory-NVIDIA

This tree also carries VIctory-NVIDIA's later work (DLSS and FSR frame generation, the F1 settings
menu, its mouse and keyboard path, `victory play`, mods loading and more), each behind its own
switches with OP-lite's defaults kept. What came in, and the switches that turn each part on, are
listed in [docs/IMPORT-VICTORY-NVIDIA.md](docs/IMPORT-VICTORY-NVIDIA.md).

## License

GPL-3.0-or-later, as VIctory. See [LICENSE](LICENSE); the one file that is not covered is named in
[docs/asset-policy.md](docs/asset-policy.md).
