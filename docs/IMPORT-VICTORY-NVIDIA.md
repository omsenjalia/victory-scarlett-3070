# Import of VIctory-NVIDIA (trustno1-coder) into OP-lite

OP-lite stays the base. Everything in VIctory-NVIDIA's `main` (829188e9) up to 2026-11-29 was
merged in with a real three-way merge (`git merge main`, merge base 22035389, the foxhound
commit closest to OP-lite's tree). Where their code changes what happens with no switch set,
OP-lite's behaviour is the default and theirs sits behind a switch, so OP-lite started with
`scripts\play-best.ps1` behaves as before.

## What came in

- **DLSS / Streamline** (`crates/victory-gpu/src/streamline*`): DLSS Super Resolution in every mode
  (`VICTORY_DLSS=1` + `VICTORY_DLSS_MODE=quality|balanced|performance|ultraperformance|dlaa`,
  `VICTORY_DLSS_PRESET`), DLSS frame generation 2x-6x (`VICTORY_FRAMEGEN=1`, `VICTORY_FRAMEGEN_X`),
  FSR 3 / FSR 4 frame generation (`VICTORY_FSR_FRAMEGEN`, `VICTORY_PC_FSR`), the movie gate, probes.
  OP-lite's `VICTORY_DLSS=dlaa` (and `_JITTER`, `_MV`, `_REACTIVE`, `VICTORY_STREAMLINE_LOG`) work
  as before; `VICTORY_DLSS` also accepts a mode name. OP-lite's stricter check stays: the DLSS DLLs
  must be signed by NVIDIA Corporation (checked offline before loading).
- **Output size / UI scale**: their display path (`apps/victory/src/native_1440p_t1.rs`) keeps the
  console's 3840x2160 output, which the title lays its UI out for, and renders the scene smaller
  through DLSS. **`VICTORY_DLSS_MODE=quality`** (with `VICTORY_DLSS=dlaa` or `=1`) gives a
  2560x1440 scene upscaled to the 3840x2160 output: the UI scales as on the console. Without
  `VICTORY_DLSS_MODE`, OP-lite's 1440p output with DLAA is kept. Their other display switches
  (`VICTORY_NATIVE_1440P`, `VICTORY_RENDER_1080P`, `VICTORY_NATIVE_4K`, `VICTORY_RENDERER_TEMPORAL`,
  `VICTORY_FSR_PATH`, `VICTORY_T1_DISPLAY=1`) also pick their path.
- **Mouse and keyboard** (`crates/victory-hle/src/modules/mnk.rs`, `mousehook.rs`, gameinput,
  lifecycle): `VICTORY_MNK=1` with `VICTORY_MNK_BINDINGS=<bindings.ini>`, `VICTORY_MOUSE_CAPTURE=1`,
  `VICTORY_MOUSE_STICK`, `_SENS`, `_FLOOR`, `_INVERT_Y`, `_WARP`, `VICTORY_NATIVE_MOUSE`, wheel
  bindings, `VICTORY_KEYS_FILE` (scripted keys). OP-lite's own native input
  (`VICTORY_KEYBOARD_EVENTS=1`, `VICTORY_NATIVE_INPUT=1`, `VICTORY_NATIVE_KEYS`) is unchanged and
  is the alternative; their native mouse only runs with `VICTORY_MNK=1`. OP-lite's
  `Source::mouse` became `native_mouse` (name clash).
- **F1 settings menu** (`crates/victory-gpu/src/host/menu.rs`): **off by default**; see below.
- Their many performance PRs (host lists, card copies, shadow windows, descriptor heaps, shader
  emission, pipelines library, ambient light `Miss` role, dstorage scheduler, audio ramps, ...), each
  with its switch.
- The `victory play` command and its helpers (`get-dlss`, `get-fsr`, `get-mfg`), as code only.

## How to turn the F1 menu on

Set `VICTORY_F1_MENU=1` (in `C:\GTAVI\Play-OPlite.cmd`: `set F1MENU=1`). F1 then opens their menu,
and their frame-rate line at the top is drawn. Without it the menu's key thread does not start, F1
does nothing and nothing is drawn. Settings it saves go to the file `VICTORY_MENU_FILE` names and
apply at the next start through `victory play`; with `victory run` (our launcher) only the switches
the menu sets directly (the `VICTORY_*` ones, not `VICTORY_MENU_*`) take effect, from that file
applied by hand.

## Defaults kept as OP-lite's (their behaviour behind a switch)

Input and launcher (apps/victory, victory-hle):
- `VICTORY_T1_PADS_ONLY=1`: their CONTROLS AUTO "pads only" (no keyboard device for the title).
- `VICTORY_T1_HID_PADS=1` (or `VICTORY_DUALSENSE=1`): HID pads; by default XInput only.
- `VICTORY_MODS=1`: load every DLL in `%LOCALAPPDATA%\victory\mods` (default: never).
- `VICTORY_T1_BARE_PLAY=1`: victory.exe with no arguments runs `play` (default: usage text).
- `VICTORY_PROMPTS=keys`: keyboard button prompts patch (theirs: on unless set).
- `VICTORY_KEEP_AWAKE`: keep-awake only when set (theirs: on).
- `VICTORY_T1_DISPLAY=1` or any of their display switches: their display path; default OP-lite's
  `patch_1440p`.
- dstorage: OP-lite's worker count and priority 0.
- `VICTORY_DSP_CONVOLVE`: stays off unless `=1` (theirs: on).
- `VICTORY_F1_MENU=1`: the F1 menu and its FPS line (theirs: always).

victory-gpu:
- host.rs: `VICTORY_RETIRED_PARTS=1` (retired sharding), `VICTORY_FRESH_OPEN=1`,
  `VICTORY_T1_DEFERRED_CLEAR=1`, batch reuse only with `VICTORY_BATCH_KEEP=1`,
  `VICTORY_ASK_KEPT_EARLY=1`, `VICTORY_TEARING=1` (theirs: on unless 0); OP-lite's window caption.
- draw.rs: `VICTORY_T1_RAYMISS_LEAVE_OUT=1`, `VICTORY_T1_SCISSOR_CLAMP=1`, `VICTORY_T1_REPLAY_RESTORE=1`,
  `VICTORY_T1_FIRST_UPLOAD=1`, `VICTORY_T1_CATCHUP_ROOM=1`, `VICTORY_SAMPLE_MASK=1`,
  `VICTORY_QUEUE_BATCH=1`, per-thread signature cache only with `VICTORY_SIGNATURE_LOCAL=1`.
- descriptor: `VICTORY_OWNERLESS_VIEWS` unset = 0 (theirs 1<<20), `VICTORY_PLACED_NORMAL=1`,
  `VICTORY_T1_CBV_NULL=1`, `VICTORY_QUEUE_MARKS=1`, `VICTORY_RAW_VIEW_CLAMP=1`, `VICTORY_GONE_NEUTRAL=1`,
  `VICTORY_T1_NEUTRAL_STANDIN=1`, `VICTORY_T1_RETIRE_DYNAMIC=1`, `VICTORY_T1_DYNAMIC_SPARE=1`
  (these are on in their unit tests).
- shadow.rs: `VICTORY_T1_CARD_LIMITS=1`, `VICTORY_T1_WINDOW_CARD_DEFAULT=1`, `VICTORY_CARD_LISTS=1`,
  OP-lite's `VICTORY_WIDE_THREADS` default.
- watch.rs: `hold_pages` only with `VICTORY_ASK_HOLD_ALL=0`, owned memory with `VICTORY_MEMORY_OWNED=1`,
  `VICTORY_FAULT_UNLOCKED=1` (never with `VICTORY_GUARDS_FAST`); their soft views are
  `LazySoftViews`/`use_lazy_soft_views` beside OP-lite's `SoftViews`.
- ambient.rs: violet probe drop behind `VICTORY_AMBIENT_VIOLET=1`.
- cores.rs `VICTORY_HELPER_PRIORITY=1`; upload.rs `VICTORY_UPLOAD_SPACE=1`; memory.rs
  `VICTORY_RT_FAULT_KEEP=1`; send.rs `VICTORY_T1_SMALL_HOST_SPARE=1`; pipeline library
  `VICTORY_LIBRARY_STATIC_SAMPLERS=primed`, `VICTORY_LIBRARY_STORE_LATER=1`,
  `VICTORY_T1_LIBRARY_SAVE_SCALED=1`; make.rs `VICTORY_PIPELINE_BOOST=1`; resource.rs
  `VICTORY_T1_TARGETS_ROOM=1`, `VICTORY_PLACED_COPIED=1`.

Their switches that were on unless `=0` and are now on only with `=1` (second pass over the
merged tree): `VICTORY_COMPILE_MEMORY`, `VICTORY_LIBRARY_KEEP_MB` (unset = 0, no compaction),
`VICTORY_ALIAS_TARGETS`, `VICTORY_BAKE_SOURCES`, `VICTORY_CARD_BATCH`, `VICTORY_DSTORAGE_BUFFERS`,
`VICTORY_EXACT_NO_WAIT`, `VICTORY_FILE_BUFFERED`, `VICTORY_GENERIC_PADS`, `VICTORY_GPU_RO_SKIP`,
`VICTORY_HID_PADS`, `VICTORY_HOST_TEXTURE_SWEEP`, `VICTORY_LAND_BEFORE_REMAP`, `VICTORY_LDS_INIT_HOIST`,
`VICTORY_PATCH_SSE4A`, `VICTORY_PIPELINE_COMPUTE_WAIT`, `VICTORY_PIPELINE_PREFETCH`,
`VICTORY_PLACED_CONSTANTS`, `VICTORY_PLACED_ORDER`, `VICTORY_PRELUDE_POOL`, `VICTORY_READBACK_POOL`,
`VICTORY_SAMPLER_ORDER`, `VICTORY_SCRATCH_ANY_SIZE`, `VICTORY_SHARED_ZEROS`, `VICTORY_SWEEP_PRESS_BY_ROOM`,
`VICTORY_SWEEP_UNMAPPED`, `VICTORY_UAV_POOL`, `VICTORY_UPLOAD_GUARD`, `VICTORY_WAVE_PAIR`,
`VICTORY_WAVE_WIDE_FALLBACK`, `VICTORY_PLANE_SAME`, `VICTORY_ROOM_REAL`, `VICTORY_ROOT_CACHE`,
`VICTORY_SCRATCH_SHARED`, `VICTORY_TITLE_PATCHES` (OP-lite never patched the title's upscaler choice).
Left on: bug fixes for their own code (`VICTORY_COMPOSE_NAN`, `VICTORY_FETCH_STEPDOWN`,
`VICTORY_PRELUDE_RECHECK`, `VICTORY_DLSS_RANGE`), logging, and switches only reachable behind
their default-off features (frame generation, `VICTORY_MNK`, the F1 menu, `VICTORY_FULLSCREEN`).

victory-shader:
- lower.rs: `VICTORY_HDR_CLAMP=1`, `VICTORY_LDS_LOOP_ATOMICS=1`, `VICTORY_QUAD_DIVERGENT=1`,
  `VICTORY_THREAD_TICKET=1`, `VICTORY_T1_SECTION_EFFECT_REFUSE=1`.
- emit/mod.rs: `VICTORY_MEMORY_NEAR=1`, `VICTORY_SAFE_SINGLE_WAVE=1`, `VICTORY_DEFRAG=1`,
  `VICTORY_WAVE_FOLDED=1`, `VICTORY_T1_WIDE_KERNELS=1`, `VICTORY_T1_UPSTREAM_RETRIES=1`;
  `VICTORY_LDS_FIRST_INIT` and `VICTORY_EARLY_DEPTH` keep OP-lite's defaults.
- ir.rs `VICTORY_T1_SKIP_STALLS_UPSTREAM=1`; intersect.rs `VICTORY_T1_BVH_OTHER_ONES=1`;
  bitcode opt: their LICM and BARRIERS passes not in the default set.

## Left out, and why

- **Mods folder**: `play::load_mods` (every DLL from `%LOCALAPPDATA%\victory\mods`) only runs with
  `VICTORY_MODS=1`. Loading unknown DLLs into the process by default is a security risk.
- **MFG Unlocker**: never fetched or loaded unless asked (`VICTORY_MFG_UNLOCKER_DLL`, or
  `VICTORY_MFG_UNLOCKER=1` with `VICTORY_FRAMEGEN=1`; `get-mfg` is an explicit command). It is a
  third-party DLL that patches NVIDIA's driver path.
- **Downloaders** (`Get-NVIDIA-DLSS.cmd`, `scripts/get-nvidia-dlss.sh`, `victory get-dlss/get-fsr/get-mfg`):
  kept as files/commands, never run by `victory run` or by `Play-OPlite.cmd`.
- **xmem.rs**: OP-lite's whole file. Their page-mapping rewrite takes the locks in the other order
  (deadlock risk when mixed) and reuses `VICTORY_SOFT_VIEWS` for another feature. Not ported:
  lazy views, their soft views, `VICTORY_RANGE_LOCK`, Wine file-backed pages, the
  `VICTORY_PORT_CONSTANTS` arrangement, GPU read-only checks, working-set and memory-status fixes.
  `use_page_files()` and `report_allocator_refusal()` exist as small shims.
- **pool.rs**: OP-lite's file plus a shim for their API; their small-texture pool, fullest-first
  placement and `VICTORY_BUFFER_POOL` are not ported.
- **resource.rs `let_go_idle`**: OP-lite's sweep; their idle-sweep policy, soft budget, slot evict and
  dead-render-target sweep are in the file but not wired in.
- OP-lite's per-second DLSS evaluation log line (their `streamline::line` is about movies).

## Tests (2026-11-29)

- `cargo test -p victory-gpu`: 948 passed, 10 failed. The failures are their tests of
  behaviour that is now behind a switch (scissor clamp, chroma scrub, F1 menu off, `place_constant`,
  lazy soft views, pipeline made ready), and two shader-cache tests that check a fixed list of
  switch names (OP-lite keys the cache on every translator switch through `switch_fingerprint`).
- `cargo test -p victory-hle`: 435 passed, 2 failed (`dstorage` spare buffers, now behind
  `VICTORY_DSTORAGE_BUFFERS=1`). One crash (`xmem` remap test) was fixed: OP-lite's
  `title_memory_remapping_in` now installs the fault handler itself.

## Build

```
cargo build --profile diagfast -p victory --features diagnostics,mimalloc
cargo build --release --locked -p victory
```
