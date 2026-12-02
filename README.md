# victory-scarlett-3070

Runs an Xbox Series title's own x86-64 executable natively on Windows: no CPU emulation. The title image is
mapped into our process, its console imports are bound to implementations in `victory-hle`, its D3D12.X calls
become host D3D12, and its RDNA2 shaders are translated to PC DXIL. Built for 8 GB NVIDIA cards (RTX 3070, and
the 6 GB RTX 3050 laptop), with DLSS Super Resolution and AMD FSR 3 frame generation.

**This repository contains no game files, code or assets.** You need your own dump of the title. It is not
affiliated with or endorsed by the title's developer or publisher. Licensed GPL-3.0-or-later.

## Requirements

- Windows 10/11 x64, a CPU with AVX2, a Direct3D 12 GPU with shader model 6.6 and mesh shaders.
- 16 GB of RAM or more; the title and the layer together commit a lot of it.
- [Rust](https://rustup.rs) (the toolchain is pinned in `rust-toolchain.toml`) and Visual Studio 2022 Build
  Tools with "Desktop development with C++" and a Windows SDK.
- A dump folder that has `game_scarlett_master.exe` in it.

## Build

Run this from a **x64 Native Tools Command Prompt for VS 2022**, or from any shell that has called
`vcvars64.bat` — `link.exe` is not on a normal `PATH`:

```bat
cargo build --release --locked -p victory
```

That writes `target\release\victory.exe`. Do not redirect `vcvars64.bat`'s output (`>nul`, `>log`): it then sets
no `PATH`/`LIB` at all and the build fails with a missing `link.exe` or `LNK1181: cannot open input file
'kernel32.lib'`.

Diagnostics build, for logs and meters (INFO-level logging is capped without it):

```bat
cargo build --locked --profile diag -p victory --features diagnostics
```

## Run

1. Vendor SDKs, once (they are never committed): `Get-NVIDIA-DLSS.cmd` and `Get-AMD-FSR.cmd`.
2. Put your game folder's path on the first line of `game_dir.txt` (or set `VICTORY_GAME_DIR`).
3. Double-click **`start.cmd`** and pick a mode, or pass one: `start.cmd 1`.
   `start.cmd check` prints the paths, the settings and what would run, without starting anything.

The modes are Series S plus DLSS Quality / Performance / Balanced, with or without FSR 3 frame generation at 2x,
and a plain one with neither. `scripts\play.ps1` is the only launcher (the nine earlier ones and their `.cmd`
wrappers are merged into it). It takes `-Preset fg|plain|scarlett|safe`, `-Console series-x`, `-Dlss off|dlaa|
quality|balanced|performance`, `-FrameGen`/`-NoFrameGen`, `-FrameGenX 2..6`, `-FgType fsr|dlss`, `-Hooks`,
`-RayTracing`, `-ProbeRays`, `-FacesFix`, `-Fps`, `-AutoA <seconds>`, `-Prewarm auto|yes|no`, `-OnlyPrewarm`,
`-ClearShaders`, `-Check` and `-Set NAME=VALUE` (also reachable from `start.cmd`, after the mode). Preparing the
shaders and pipelines ahead is one resumable step (`victory preload`), remembered in the cache so it only runs
again after a new `victory.exe` or a setting that changes the translation.

The first start translates every shader before the game appears (`COMPILING SHADERS (n left)` in the window
title, `WARMED UP` when done) and caches it in `%LOCALAPPDATA%\victory-scarlett\cache` (or `VICTORY_CACHE_DIR`).
Later starts skip that. The graphics driver builds its own pipelines on the first session, so it stutters a
little; later ones are smoother.

## Controls

A gamepad works. On the keyboard, while the window has focus:

| Key | Pad | Key | Pad |
|---|---|---|---|
| `W A S D` | left stick (move / steer) | `I J K L` | right stick (camera) |
| `Z` | `LT` (brake) | `C` | `RT` (accelerate) |
| `Space`, `Enter` | `A` | `R`, `Backspace` | `B` |
| `X` | `X` | `F` | `Y` (enter/exit vehicle) |
| `Tab` | `LB` | `Q` | `RB` |
| `Left Shift` | `L3` (sprint) | `Left Ctrl` | `R3` (crouch) |
| `V`, `M` | `View` | `Esc` | `Menu` |
| `Up` | D-pad Up | `Down` | D-pad Down (`Left Alt`: switch wheel) |
| `Left` | D-pad Left | `E`, `Right` | D-pad Right |

When you are in the driver's seat, `W` and `S` become `RT` and `LT` and `Left Shift`/`Left Ctrl` become the
left stick, so the car drives and the throttle does not fire a weapon. There is no mouse look: upstream's mouse
stick stays behind `VICTORY_MOUSE_CAPTURE=1`.

## What this build adds

- **8 GB tuning:** texture mip drop (`-MipDrop`, `VICTORY_TEXTURE_MIP_DROP`), a descriptor-heap cap for the
  NVIDIA driver, prelude reuse, render-target VRAM reserve, texture-room limit, page pool.
- **Frame generation:** DLSS Super Resolution and AMD FSR 3 frame generation (2x) through Streamline and
  FidelityFX, both from `start.cmd`.
- **Scarlett copy- and submit-path work** on top of Op-lite's engine: levels on demand off, refresh-once off,
  async submit, second queue, pipeline book.
- `VICTORY_NO_WATCHDOG=1` in this fork's launcher: the title's own 30 s watchdog does not end a long frame.
- Text-only repository, checked by `cargo xtask policy` and enforced at run time by `victory_core::ensure_outside_repo`.

Every setting is an environment variable read at start (482 `VICTORY_*` names exist). The ones the launcher sets
are listed at the top of `scripts\play.ps1`; `VICTORY_LOG=debug` (diagnostics build) and the in-game F1
menu cover the rest. `VICTORY_LOG`, `VICTORY_CONFIG`, `VICTORY_CACHE_DIR` and the SDK paths are the ones worth
setting by hand.

## Known problems

- Freezes and long frames at scene loads; worse when free RAM drops below about 3 GB. Close other programs.
- Heavy scenes (driving in the open world, dense crowds) are well below 30 fps; frame generation doubles what is
  rendered, it does not make the frame cheaper.
- Texture pop-in and occasional stretched meshes for a second or two.
- Purple patches can linger in some scenes, and characters occasionally show shiny skin or a dark band across
  the eyes.
- Ray tracing works (`-RayTracing`) but costs too much to play with on 8 GB.
- Without the launcher's shader preparation on an empty cache, a first run can show missing or black faces.

## Layout

| Path | What |
|---|---|
| `apps/victory` | the CLI: `run`, `play`, `shaders`, `warm`, `census`, `inspect`, `translate` |
| `crates/victory-loader` | map the title, bind its imports, start it, crash reporter |
| `crates/victory-hle` | the console API surface (one module per DLL) and the input devices |
| `crates/victory-gpu` | host D3D12, the present path, Streamline/DLSS and FSR 3 |
| `crates/victory-shader` | GFX10 to PC DXIL translator |
| `crates/victory-game` | title-specific bits: build identities, on-screen key prompts |
| `docs/architecture.md` | how the pieces fit, in 99 lines |
| `AGENTS.md` | conventions and the full set of development commands |

Checks: `cargo check --workspace --locked`, `cargo test --workspace --locked`, `cargo xtask policy --staged`.
There is no `cargo fmt` gate, and the tree is not rustfmt-clean: do not run it.

## Credits

A tree of other people's work with more on top; the history is kept and commits taken from elsewhere name their
commit and author.

- **[VIctory](https://github.com/Marvisak/VIctory)** by Marvisak and contributors: loader, runtime services, the
  Direct3D 12 back end and the shader recompiler.
- **[fxceless/victory-fork](https://github.com/fxceless/victory-fork)** and
  **[Op-lite/victory-scarlett](https://github.com/Op-lite/victory-scarlett)**: the engine this build is merged to,
  and the people whose pull requests they carry.
- **[Yaekai/victory-scarlett-3070](https://github.com/Yaekai/victory-scarlett-3070)** and
  **[trustno1-coder/VIctory-NVIDIA](https://github.com/trustno1-coder/VIctory-NVIDIA)**: the 8 GB fork this one
  started from, and its lighting/reflection stand-ins.
- **[DexNom/VIctory](https://github.com/DexNom/VIctory)**, **[Belobug/VIctory-Belobug-AMD](https://github.com/Belobug/VIctory-Belobug-AMD)**,
  **[FQY55kai/ZJOU-VICTORY](https://github.com/FQY55kai/ZJOU-VICTORY)**,
  **[myokex/victory-amd](https://github.com/myokex/victory-amd)**: ray tracing, ambient light, pipeline workers,
  guard views.
- **[codec-d/cool_fox](https://github.com/codec-d/cool_fox)** and **avatarmanz/VIctory-7900XTX**: the Scarlett
  branch's base and the copy-path work ported from it.

## License

GPL-3.0-or-later, as VIctory. See [LICENSE](LICENSE).
