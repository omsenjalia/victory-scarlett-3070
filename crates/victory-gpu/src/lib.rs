//! D3D12.X on host D3D12.
//!
//! D3D12.X records commands from code inlined into the title, which writes
//! packets into the command list while its put pointer is below a limit and
//! calls the list's method otherwise. Our lists keep the limits at zero, so
//! every command arrives here as a call, to be run on host D3D12. The
//! title's GPU addresses are CPU addresses (console memory is unified).
//!
//! [`device`] is the device object titles create, [`dxgi`] its adapter side,
//! [`resource`] heaps and resources, [`fence`] fences, [`queue`] command
//! queues, [`list`] command allocators and lists, [`descriptor`]
//! descriptor heaps, [`root`] root signatures, [`query`] query heaps,
//! [`signature`] command signatures, [`pipeline`] pipeline states,
//! [`frame`] frame pacing, [`object`] what all console graphics objects
//! share, [`console`] which console model the title sees. Planned:
//! `present` (swap chain).

#[cfg(windows)]
mod ahead;
#[cfg(windows)]
mod alias_rt;
#[cfg(windows)]
mod barstat;
mod ambient;
#[cfg(windows)]
mod mirror;
#[cfg(all(windows, feature = "diagnostics"))]
mod capture;
#[cfg(windows)]
mod cardmeter;
#[cfg(windows)]
pub mod screenshot;
#[cfg(windows)]
mod compose;
pub mod console;
#[cfg(all(windows, feature = "diagnostics"))]
mod copystat;
/// mimalloc as the global allocator (`mimalloc` feature) where the counting allocator in
/// `copystat` (which forwards to it) is not built.
#[cfg(all(feature = "mimalloc", not(all(windows, feature = "diagnostics"))))]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// (Client profile item 7) `VICTORY_MI_PURGE=1`: mimalloc gives freed memory
/// back to Windows sooner. In play it held 6.1 GB committed and 2.7 GB in RAM
/// for 1.74 GB alive (v3 defaults: purge 1 s after a page empties). Set: purge
/// delay `VICTORY_MI_PURGE_MS` (default 50 ms; mimalloc's own is 1000),
/// arenas committed on demand only, no full small pages retained per size
/// class. Expected: commit about -4 GB, RAM about -1 GB; costs some CPU in
/// decommit calls and in page faults when freed memory is used again. Unset
/// (or without the `mimalloc` feature): nothing is changed. Call first in main.
pub fn allocator_options() {
    #[cfg(feature = "mimalloc")]
    {
        use std::sync::atomic::Ordering;
        if !std::env::var_os("VICTORY_MI_PURGE").is_some_and(|v| v == "1") {
            return;
        }
        // mimalloc v3's `mi_option_t` (libmimalloc-sys 0.1.49, c_src/mimalloc/v3/include/mimalloc.h).
        const ARENA_EAGER_COMMIT: i32 = 4;
        const PURGE_DECOMMITS: i32 = 5;
        const PURGE_DELAY: i32 = 15;
        const ARENA_PURGE_MULT: i32 = 24;
        const PAGE_FULL_RETAIN: i32 = 36;
        unsafe extern "C" {
            fn mi_option_set(option: i32, value: std::ffi::c_long);
            fn mi_option_get(option: i32) -> std::ffi::c_long;
            fn mi_version() -> std::ffi::c_int;
        }
        // SAFETY: plain option calls of the linked mimalloc; thread safe.
        unsafe {
            // Only the v3 numbering above (purge delay's default 1000 ms there).
            if mi_version() / 10000 != 3 || mi_option_get(PURGE_DELAY) != 1000 {
                MI_PURGE.store(u64::MAX, Ordering::Relaxed);
                return;
            }
            let ms = std::env::var("VICTORY_MI_PURGE_MS").ok().and_then(|v| v.trim().parse::<i64>().ok()).unwrap_or(50).max(0);
            mi_option_set(PURGE_DELAY, ms as std::ffi::c_long);
            mi_option_set(ARENA_PURGE_MULT, 1);
            mi_option_set(PURGE_DECOMMITS, 1);
            mi_option_set(ARENA_EAGER_COMMIT, 0);
            mi_option_set(PAGE_FULL_RETAIN, 0);
            MI_PURGE.store(ms as u64 + 1, Ordering::Relaxed);
        }
    }
}

/// [`allocator_options`]: 0 not asked, purge delay + 1 when set, `u64::MAX` when
/// asked but this mimalloc's numbering is not the one known (nothing set).
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) static MI_PURGE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
#[cfg(all(windows, feature = "diagnostics"))]
mod cover; // (fox draw-cost) work that covers less than its target (VICTORY_LIST_CALLS)
#[cfg(windows)]
mod drawmeter; // (fox draw-cost) per-draw meters (VICTORY_LIST_CALLS), barrier counts
mod copystep; // (coder W) VICTORY_REFRESH_ACCOUNT=1 (per-copy refresh account)
#[cfg(all(windows, feature = "diagnostics"))]
mod memprobe;
#[cfg(all(windows, feature = "diagnostics"))]
mod faultbook;
#[cfg(windows)]
mod cores;
pub mod descriptor;
pub mod device;
#[cfg(windows)]
mod draw;
#[cfg(windows)]
pub mod dxr;
pub mod dxgi;
#[cfg(windows)]
mod external;
pub mod fence;
pub mod frame;
pub mod chunks; // (fox port A) F21 arena chunk meter (VICTORY_CHUNK_METER)
#[cfg(windows)] pub mod framelog; // (fox port A) frame log, VICTORY_FRAME_LOG
pub mod hangwatch; // (fox port A) VICTORY_HANG_WATCH_S
pub mod lockmeter; // (coder H) F23 engine buffer lock meter (VICTORY_LOCK_METER)
pub mod knownwrites; // (coder J) own dirty ledger for buffer copies (VICTORY_KNOWN_WRITES=verify|1)
pub mod hlehooks; // (fox port A) runtime notes with no fox GPU function yet (title_memory_unmapped)
#[cfg(windows)] pub mod shell; // (fox port A) caption text and the game's logo icons
#[cfg(all(windows, feature = "diagnostics"))]
mod book;
#[cfg(all(windows, feature = "diagnostics"))]
mod vramcensus; // VICTORY_VRAM_CENSUS: what holds the card's memory, by holder, every 30 s
#[cfg(all(windows, feature = "diagnostics"))]
mod holders; // (fox F) VICTORY_HOLDERS: which buffer of ours lies where in the PC's memory
#[cfg(windows)]
mod gpudetile;
#[cfg(windows)]
mod heap_marks;
#[cfg(windows)]
pub mod heap_hooks;
#[cfg(windows)]
mod host;
#[cfg(windows)]
pub use host::{settings_pad_capture, settings_pad_key};
/// Controller access to the in-process settings menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsPadMode {
    Off,
    MenuOnly,
    StickShortcut,
}

#[cfg(windows)]
pub fn settings_pad_mode() -> SettingsPadMode {
    static MODE: std::sync::OnceLock<SettingsPadMode> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("VICTORY_MENU_PAD").as_deref() {
        Ok("menu") => SettingsPadMode::MenuOnly,
        Ok("1") => SettingsPadMode::StickShortcut,
        _ => SettingsPadMode::Off,
    })
}
/// The F1 settings menu is shown (`host/menu.rs`): the title gets no keyboard meanwhile
/// (read by the input module).
pub static SETTINGS_MENU_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Counts the times F1's KEY BINDINGS wrote the mouse and keyboard bindings file: the input
/// module reads the file again when it changes.
pub static MNK_BINDINGS_CHANGED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
#[cfg(windows)]
mod indirect;
#[cfg(windows)]
mod hlsl;
mod mesh_rest;
#[cfg(windows)]
mod inplace;
#[cfg(windows)]
mod inbuf; // VICTORY_INPLACE_BUFFERS: CPU-written title buffers read by the card in place
#[cfg(windows)]
mod port;
#[cfg(windows)]
mod port_cbv;
#[cfg(windows)]
mod land;
#[cfg(windows)]
mod wcverify;
pub mod list;
pub mod object;
pub mod pipeline;
pub mod precompiled; // (CGBJ main) device method 0x218 from the title's containers (VICTORY_PRECOMPILED)
#[cfg(windows)]
mod picked;
#[cfg(windows)]
mod pool;
#[cfg(all(windows, feature = "diagnostics"))]
mod popwatch;
#[cfg(windows)]
pub mod procmem;
#[cfg(windows)]
mod primitive;
pub mod query;
pub mod queue;
#[cfg(all(windows, feature = "diagnostics"))]
pub mod replay;
#[cfg(windows)]
mod residency;
mod fetchmem;
mod memguard;
mod compilemem;
pub mod resource;
pub mod save_share;
pub mod root;
#[cfg(windows)]
mod safecopy;
#[cfg(windows)]
mod sampler;
#[cfg(windows)]
mod sampled;
#[cfg(windows)]
pub mod shader_cache;
#[cfg(windows)]
mod memory;
/// (fxceless/blackbebecomp, `VICTORY_RT_NATIVE=1`, default off) The PC's
/// ray-tracing structures for the title's, made on the card.
#[cfg(windows)]
pub mod rt;
/// The title's ray-tracing structures read as geometry for PC structures
/// (CPU reference of `rt`'s passes; blackbebecomp).
pub mod rtnative;
#[cfg(windows)]
mod pairmiss;
#[cfg(windows)]
mod shadow;
// VICTORY_WINDOWS_SPARSE / VICTORY_WINDOWS_DIRECT (fxceless/blackbebecomp 52c867c): windows on the card tile by tile
#[cfg(windows)]
mod sparse;
// (Fox T) VICTORY_REFRESH_STALE=verify: the stale-page refresh's verify harness (W's hook calls it)
mod stalecheck;
// (Fox T) VICTORY_NAN_METER=1: NaNs and infinities counted per program where they are stored
#[cfg(feature = "diagnostics")]
mod nanmeter;
#[cfg(windows)]
mod tiles;
pub mod signature;
#[cfg(windows)]
pub mod start_notice;
#[cfg(windows)]
pub mod streamline;
#[cfg(windows)]
pub mod upscale_fallback;
mod switch;
mod hot;
// Also in builds with the `ab` feature alone (A/B in a release build).
#[cfg(all(windows, any(feature = "diagnostics", feature = "ab")))]
mod ab;
#[cfg(windows)]
mod tdr;
#[cfg(windows)]
mod texrecheck;
#[cfg(windows)]
mod texture;
pub mod timeline;
#[cfg(windows)]
pub mod titlewrite;
#[cfg(windows)]
mod upload;
#[cfg(all(windows, feature = "diagnostics"))]
mod facewatch;
#[cfg(windows)]
mod watch;
#[cfg(windows)]
pub mod loadmeter; // (coder G) VICTORY_LOAD_READ_METER
#[cfg(windows)]
pub mod pagekinds; // (coder G) VICTORY_PAGE_KINDS (F24/F25)
#[cfg(windows)]
mod texback;
// (Fox port C2) F11 texture detail meter (VICTORY_TEXTURE_DETAIL, off by default).
#[cfg(all(windows, feature = "diagnostics"))]
mod texdetail;

#[cfg(windows)]
pub use host::on_failure;
pub use host::log_defrag_counters;

/// Drops spare D3D12 upload scratch buffers to reclaim Windows committed memory.
/// Returns the bytes freed; call before retrying a failed [`VirtualAlloc(MEM_COMMIT)`].
#[cfg(windows)]
pub use host::trim_spare_chunks;
/// Reserves the address space for memory shaders read by address; call it
/// first thing, before the process's other allocations can fill [4 GiB, 2^37).
#[cfg(windows)]
pub use upload::reserve_space as reserve_upload_space;

/// Whether `switch` is on now, if it is one of those `VICTORY_AB` turns on and
/// off while the title runs (`ab`).
#[cfg(all(windows, any(feature = "diagnostics", feature = "ab")))]
pub fn switched(switch: &str) -> Option<bool> {
    ab::pick(switch)
}

/// What the frame is at (`copystat::phase`), for the sampling profiler.
#[cfg(all(windows, feature = "diagnostics"))]
pub fn frame_phase() -> u32 {
    copystat::phase()
}

/// For a run of the title, not for the tools: the process on the cores with the larger
/// last-level cache, where a processor has them on one half (`VICTORY_CACHE_CORES`).
#[cfg(windows)]
pub fn place_process() {
    cores::place_process();
}

/// For a thread of another crate below the frame's in priority (DirectStorage's): on the
/// half the process was not placed on ([`place_process`]); nothing where it was not.
#[cfg(windows)]
pub fn keep_off_the_frames_cores(what: &str) {
    cores::keep_off_the_frames_cores(what);
}

/// The logical processors [`keep_off_the_frames_cores`] leaves a thread on.
pub fn off_the_frames_cores() -> usize {
    #[cfg(windows)]
    {
        cores::off_the_frames_cores()
    }
    #[cfg(not(windows))]
    {
        std::thread::available_parallelism().map_or(4, |n| n.get())
    }
}

/// Frames the title has begun (its frame waits that ended), for logs.
pub fn frames_begun() -> u64 {
    frame::current()
}

/// When the first frame of 500 draws or more was presented: the world, past
/// the menus and loading screens (the same test as `VICTORY_CAPTURE_WORLD`).
/// Scripted keys count from it with `VICTORY_KEYS_FROM=world`.
pub fn world_since() -> Option<std::time::Instant> {
    WORLD_SINCE.get().copied()
}

static WORLD_SINCE: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// At a present: the draws run on the host so far.
#[cfg(windows)]
pub(crate) fn world_frame(drawn: u64) {
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
    static LAST: AtomicU64 = AtomicU64::new(0);
    let before = LAST.swap(drawn, Relaxed);
    if WORLD_SINCE.get().is_none() && world_reached(before, drawn) && WORLD_SINCE.set(std::time::Instant::now()).is_ok() {
        tracing::info!(frames = frames_begun(), "the world: the first frame of 500 draws or more");
    }
}

/// Whether a frame that ran the draws from `before` to `drawn` is one of the world's.
fn world_reached(before: u64, drawn: u64) -> bool {
    drawn.saturating_sub(before) >= 500
}

// (`VICTORY_BACK_ON_TOUCH`) The kernel is about to read title memory for the title.
#[cfg(windows)]
pub use land::touch::kernel_reading;
#[cfg(windows)]
pub use inplace::{title_memory_freeing, title_memory_section, title_memory_section_committed, title_memory_section_gone, title_memory_view};
#[cfg(windows)]
pub use watch::{
    kernel_writing, title_memory_allocated, title_memory_freed, title_memory_reading, title_memory_remapped,
    Remapping, title_memory_remapping, title_memory_remapping_in, remap_notes_take, title_memory_splitting, title_memory_unmapping, title_memory_written,
};
// (V2, `VICTORY_SOFT_VIEWS`) Views of the page-mapping copies kept in the runtime's books alone.
#[cfg(windows)]
pub use watch::{
    SOFT_BY_OUR_FAULT, SOFT_BY_OUR_WRITE, SOFT_BY_TITLE_CALL, SOFT_BY_TITLE_FAULT, SoftViews, soft_make_real, soft_view_counts,
    soft_view_gone, soft_view_noted, soft_view_real, soft_view_would, use_soft_views,
};
#[cfg(windows)]
pub use lockmeter::kernel_will_write; // (coder H) watch::writing, noted for the F23 meter first
// (main) The rest of main's exports beside OP-lite's (`writing as kernel_will_write` is OP-lite's
// `lockmeter::kernel_will_write` above).
#[cfg(windows)]
pub use shadow::{
    title_memory_gpu_readonly, title_memory_gpu_writable, title_memory_write_combined, title_memory_write_combined_wanted,
};
#[cfg(windows)]
pub use watch::{
    soft_view_guards, title_memory_made_real, title_memory_by_range, title_memory_reading_of, title_memory_reading_of_now,
    title_memory_remapping_of, title_placeholder_reserved, use_lazy_views,
};

#[cfg(test)]
mod world_tests {
    #[test]
    fn a_frame_of_500_draws_is_the_world() {
        assert!(!super::world_reached(0, 499));
        assert!(super::world_reached(0, 500));
        assert!(super::world_reached(10_000, 10_600));
        // A counter that went back (never expected) is not a world frame.
        assert!(!super::world_reached(10_000, 20));
    }
}
#[cfg(windows)]
#[doc(hidden)]
pub use watch::set_range_lock;
