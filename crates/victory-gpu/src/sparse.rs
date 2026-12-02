//! Windows of title memory in the card's memory, tile by tile
//! (`VICTORY_WINDOWS_SPARSE=1`; off by default), and sent from title memory
//! with no second copy in the PC's memory (`VICTORY_WINDOWS_DIRECT=1`; off by
//! default, only with the first).
//!
//! Ported from fxceless/blackbebecomp (a VIctory-NVIDIA fork), commit
//! 52c867c, `crates/victory-gpu/src/sparse.rs`, adapted to this tree.
//!
//! A window outside buffers (`shadow.rs` `made_window`) is some MiB of title
//! memory that draws take vertices, indices and constants from. In this tree
//! it is one buffer in the PC's memory shared with the card (5.25 GB of
//! windows in the scripted run, 8-10 GB in play: `C:\GTAVI\bench\ram-cut.md`),
//! which every draw reads over the bus. The title maps this memory one 64 KiB
//! page at a time, and most of a window's bytes are never asked for or not
//! mapped (5.25 GB of windows against 3.6 GB ever copied).
//!
//! With the switch a window has two sides, as a card copy has:
//! - the card's side is a reserved buffer of the window's size (the same
//!   address arithmetic, no memory). A 64 KiB tile of it is given a tile of a
//!   heap in the card's memory when a send first brings it bytes that are not
//!   zero, and gives it back when a send brings the whole tile as zeros. A
//!   tile without memory reads zeros (D3D12 tiled resources tier 2: "Reading
//!   from NULL-mapped tiles treat that sampled value as zero"), which is what
//!   the window held there;
//! - the CPU's side is process memory (`VirtualAlloc`), not memory the card
//!   can see: the sends go through the submission's own memory
//!   (`host::send`), so the card never reads it.
//!
//! Writes to tiles without memory are dropped, so what shaders may write has
//! memory before they run: the tiles of every range declared as written
//! (`Shadow::gpu_writes` / `Shadow::shader_writes`, also the ranges whose
//! writes stay on the card), and every tile of a window this submission
//! declares or looks at, and they keep it.
//!
//! The order on the queue: the tile plan is made when the submission's sends
//! are taken (`Host::card_take`), the mapping calls go to the queue when its
//! list of sends is recorded (`Host::card_record`, on the thread that sends,
//! in the order of the submissions), so every earlier submission's lists are
//! ahead of them and this one's behind. Heaps whose last tile goes back are
//! retired (`host::retire`), not dropped.
//!
//! `VICTORY_WINDOWS_DIRECT=1`: a refresh of such a window only notes the
//! range, and the step here reads title memory for the ranges of this
//! submission into memory used again by the next ([`Sources`]); the send
//! takes them from there, so the CPU's side is never written and its pages
//! never take RAM. A window whose shader writes are compared with its CPU's
//! side (declared, or looked at) gets title memory whole into the CPU's side
//! first and refreshes write it from then on (`Shadow::twin_kept_from_here`).
//!
//! `VICTORY_WINDOWS_SPARSE=verify`: as `1` with the CPU's side written always
//! (no direct), and at every step each tile the sends touch that has no
//! memory is checked to hold only zeros on the CPU's side, and each tile
//! shaders may write to have memory: "differ" must stay 0.

//!
//! The card's memory they take (`VICTORY_WINDOWS_SPARSE_BUDGET_MB`; unset or
//! `auto`: the line the texture queue and the windows' card sides keep,
//! `resource::room_line` of the system's budget less
//! `VICTORY_WINDOWS_SPARSE_MARGIN_MB` (0); `<n>`: n MB of tiles; `0`: no
//! budget, as before). Over it ([`over`]):
//! - a new window is not made tile by tile ([`refuse`]): it is made as
//!   before (`shadow::made_window`: the card's room rules, else the PC's
//!   memory shared with the card), so it holds its bytes all the same;
//! - tiles that hold only zeros (a send brought them whole as zeros) are
//!   given back, those zeroed longest ago first ([`make_room`]): a tile
//!   without memory reads zeros, which is what they held, so this is exact;
//! - a window that needs a tile for bytes that are not zero still gets it
//!   (counted as given over the budget): a tile it holds is never taken
//!   while it holds bytes that are not zero.
//! Under it, a tile sent whole as zeros keeps its memory and the zeros go up
//! (`VICTORY_WINDOWS_SPARSE_KEEP_ZERO`, on by default; `0`: given back at
//! once, as before): the title zeroes and refills the same tiles every few
//! frames, and each give-back and give again were two mapping calls and a
//! whole tile sent (some 40 tiles a frame in play-all, 2026-12-01).
//!
//! `VICTORY_WINDOWS_SPARSE_TITLE` (on by default with DIRECT; `0`: off):
//! ranges that lie wholly in tiles that have memory, cover no tile whole and
//! do not go as words are not read into memory of ours first: the send
//! copies them out of title memory (`host::copy_mapped`) straight into the
//! submission's memory, one copy of their bytes instead of two.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct3D12::*;

use crate::shadow::{DirtyRanges, Shadow};

/// The card's tile.
pub(crate) const TILE: usize = 64 << 10;

/// Tiles in one heap of the pool (64 MiB).
const HEAP_TILES: u32 = 1024;

/// Now, or since the start: 0 windows made this way that are alive; 1 the
/// bytes of the tiles they hold; 2 tiles given so far; 3 tiles taken back so
/// far; 4 mapping calls; 5 their microseconds; 6 the bytes of the pool's
/// heaps; 7 tiles that could not be had (their bytes wait for the next
/// submission); 8 the bytes of the windows alive; 9 the tiles of the windows
/// alive that shaders may write (they keep their memory); 10 verify: tiles
/// checked; 11 verify: tiles that differ.
pub(crate) static STATS: [AtomicU64; 12] = [const { AtomicU64::new(0) }; 12];

/// Since the last line: bytes of title memory read for the sends of windows
/// whose CPU's side is not written, their ranges, and the microseconds.
static READ: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Since the last line: 0 bytes of ranges the sends copy out of title memory
/// themselves (`VICTORY_WINDOWS_SPARSE_TITLE`); 1 microseconds of the steps'
/// plans after the reads (tiles, images, zero looks); 2 steps with windows.
static TITLE: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The switch: 0 off (unset or `0`), 1 on, 2 verify.
fn mode() -> u8 {
    static MODE: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("VICTORY_WINDOWS_SPARSE").ok().as_deref().map(str::trim) {
        Some("verify") => 2,
        Some("1") => 1,
        _ => 0,
    })
}

/// The budget of the tiles (`VICTORY_WINDOWS_SPARSE_BUDGET_MB`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Budget {
    /// `0`: none.
    Off,
    /// Unset or `auto`: the card's room line less the margin.
    Auto,
    /// `<n>`: this many bytes of tiles.
    Cap(u64),
}

fn budget_of(value: Option<&str>) -> Budget {
    match value.map(str::trim) {
        None | Some("" | "auto") => Budget::Auto,
        Some(v) => match v.parse::<u64>() {
            Ok(0) => Budget::Off,
            Ok(mb) => Budget::Cap(mb << 20),
            Err(_) => Budget::Auto,
        },
    }
}

fn budget() -> Budget {
    static B: std::sync::OnceLock<Budget> = std::sync::OnceLock::new();
    *B.get_or_init(|| {
        let b = budget_of(std::env::var("VICTORY_WINDOWS_SPARSE_BUDGET_MB").ok().as_deref());
        tracing::info!(budget = ?b, margin_mb = margin() >> 20, keep_zero = keep_zero(), title = title_sends(), "windows tile by tile: the budget of their tiles (VICTORY_WINDOWS_SPARSE_BUDGET_MB)");
        b
    })
}

/// `VICTORY_WINDOWS_SPARSE_MARGIN_MB` (0): kept free under the room line too.
fn margin() -> u64 {
    static M: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *M.get_or_init(|| std::env::var("VICTORY_WINDOWS_SPARSE_MARGIN_MB").ok().and_then(|v| v.trim().parse::<u64>().ok()).unwrap_or(0) << 20)
}

/// `VICTORY_WINDOWS_SPARSE_KEEP_ZERO` (on unless `0`).
fn keep_zero() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_WINDOWS_SPARSE_KEEP_ZERO").is_none_or(|v| v != "0"))
}

/// `VICTORY_WINDOWS_SPARSE_TITLE` (on unless `0`, with [`direct`]).
fn title_sends() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_WINDOWS_SPARSE_TITLE").is_none_or(|v| v != "0"))
}

/// The budget's counters: 0 the line in bytes at the last look (tiles' cap,
/// or the card's room line less the margin); 1 the card's memory in use then
/// (auto) or the tiles' bytes (cap); 2 windows not made tile by tile for
/// the budget; 3 their bytes; 4 tiles of zeros given back for room; 5 tiles
/// given while over; 6 tiles that hold zeros and keep memory now; 7 sends
/// that kept a tile of zeros; 8 whether over at the last look.
static BUDGET: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];

/// Whether the tiles are over their budget, looked at most every 50 ms.
pub(crate) fn over() -> bool {
    static LOOKED: AtomicU64 = AtomicU64::new(u64::MAX);
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let now = START.get_or_init(std::time::Instant::now).elapsed().as_millis() as u64;
    let last = LOOKED.load(Ordering::Relaxed);
    if (last == u64::MAX || now.saturating_sub(last) >= 50) && LOOKED.compare_exchange(last, now, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
        let over = match budget() {
            Budget::Off => false,
            Budget::Cap(cap) => {
                let tiles = STATS[1].load(Ordering::Relaxed);
                BUDGET[0].store(cap, Ordering::Relaxed);
                BUDGET[1].store(tiles, Ordering::Relaxed);
                tiles >= cap
            }
            Budget::Auto => match crate::host::host().and_then(|h| h.video_memory()) {
                Some([budget, used, ..]) => {
                    let line = crate::resource::room_line(budget).saturating_sub(margin());
                    BUDGET[0].store(line, Ordering::Relaxed);
                    BUDGET[1].store(used, Ordering::Relaxed);
                    used >= line
                }
                None => false,
            },
        };
        BUDGET[8].store(u64::from(over), Ordering::Relaxed);
    }
    BUDGET[8].load(Ordering::Relaxed) != 0
}

/// Whether a new window of `bytes` is not to be made tile by tile: the
/// tiles are over their budget (counted). It is then made as before.
pub(crate) fn refuse(bytes: u64) -> bool {
    if !over() {
        return false;
    }
    BUDGET[2].fetch_add(1, Ordering::Relaxed);
    BUDGET[3].fetch_add(bytes, Ordering::Relaxed);
    true
}

/// Tiles that hold only zeros and keep memory, oldest first: (window, tile,
/// its stamp then). An entry whose stamp is not the tile's any more is old.
static ZEROED: Mutex<std::collections::VecDeque<(std::sync::Weak<Shadow>, u32, u32)>> = Mutex::new(std::collections::VecDeque::new());

/// The next stamp of a tile of zeros (never 0).
fn stamp() -> u32 {
    static NEXT: AtomicU32 = AtomicU32::new(1);
    loop {
        let s = NEXT.fetch_add(1, Ordering::Relaxed);
        if s != 0 {
            return s;
        }
    }
}

/// Over the budget: up to some tiles that hold zeros give their memory back,
/// those zeroed longest ago first; their mapping changes go with `maps`
/// (ahead of this submission's sends, behind every earlier one's, whose
/// sends wrote the zeros). Called before the windows' plans of a step.
fn make_room(maps: &mut Maps) {
    /// Tiles a step gives back at most (4 MiB; some steps a frame, and the
    /// look at the budget is 50 ms old at most).
    const AT_A_TIME: usize = 64;
    let mut victims: Vec<(Arc<Shadow>, Vec<(u32, u32)>)> = Vec::new();
    {
        let mut fifo = ZEROED.lock().unwrap_or_else(|e| e.into_inner());
        let mut n = 0;
        while n < AT_A_TIME {
            let Some((window, tile, stamp)) = fifo.pop_front() else {
                break;
            };
            let Some(shadow) = window.upgrade() else {
                continue;
            };
            match victims.iter_mut().find(|(v, _)| Arc::ptr_eq(v, &shadow)) {
                Some(v) => v.1.push((tile, stamp)),
                None => victims.push((shadow, vec![(tile, stamp)])),
            }
            n += 1;
        }
    }
    for (shadow, list) in victims {
        let Some(tiles) = shadow.sparse() else {
            continue;
        };
        let mut slots = tiles.slots.lock().unwrap_or_else(|e| e.into_inner());
        let mut zero = tiles.zero.lock().unwrap_or_else(|e| e.into_inner());
        let kept = tiles.kept.lock().unwrap_or_else(|e| e.into_inner());
        let mut back: Vec<u32> = Vec::new();
        let mut held: Vec<(u32, u32)> = Vec::new();
        for (tile, stamp) in list {
            let t = tile as usize;
            if zero.get(t) == Some(&stamp) && slots.get(t).is_some_and(|&s| s != 0) && !kept.get(t).copied().unwrap_or(false) {
                zero[t] = 0;
                BUDGET[6].fetch_sub(1, Ordering::Relaxed);
                let s = std::mem::take(&mut slots[t]) - 1;
                held.push((s / HEAP_TILES, s % HEAP_TILES));
                back.push(tile);
            }
        }
        if back.is_empty() {
            continue;
        }
        back.sort_unstable();
        maps.0.push(Map::Null { buffer: Held(shadow.buffer.clone()), tiles: back });
        give_back(&held);
        let bytes = held.len() as u64 * TILE as u64;
        tiles.given.fetch_sub(bytes, Ordering::Relaxed);
        STATS[1].fetch_sub(bytes, Ordering::Relaxed);
        STATS[3].fetch_add(held.len() as u64, Ordering::Relaxed);
        BUDGET[4].fetch_add(held.len() as u64, Ordering::Relaxed);
    }
}

/// Old entries of [`ZEROED`] go when it is much longer than the tiles of
/// zeros there are.
fn prune_zeroed() {
    // (Not under the queue's lock while a window's lock is asked: a step
    // holds a window's and then asks the queue's.)
    let mut old = {
        let mut fifo = ZEROED.lock().unwrap_or_else(|e| e.into_inner());
        if fifo.len() < 2 * BUDGET[6].load(Ordering::Relaxed) as usize + 4096 {
            return;
        }
        std::mem::take(&mut *fifo)
    };
    old.retain(|(window, tile, stamp)| {
        window.upgrade().is_some_and(|s| {
            s.sparse().is_some_and(|t| t.zero.lock().unwrap_or_else(|e| e.into_inner()).get(*tile as usize) == Some(stamp))
        })
    });
    let mut fifo = ZEROED.lock().unwrap_or_else(|e| e.into_inner());
    // (Those pushed meanwhile are newer: behind.)
    old.extend(fifo.drain(..));
    *fifo = old;
}

/// Runs of `(tile, heap tile)` pairs (tiles in order) where both go up by
/// one: (first tile, first heap tile, count).
fn runs_of(pairs: &[(u32, u32)]) -> Vec<(u32, u32, u32)> {
    let mut out: Vec<(u32, u32, u32)> = Vec::new();
    for &(tile, heap_tile) in pairs {
        match out.last_mut() {
            Some(last) if last.0 + last.2 == tile && last.1 + last.2 == heap_tile => last.2 += 1,
            _ => out.push((tile, heap_tile, 1)),
        }
    }
    out
}

/// `VICTORY_WINDOWS_SPARSE=verify`.
pub(crate) fn verify() -> bool {
    mode() == 2
}

/// Whether windows are made this way: the switch, copies in the card's
/// memory (`VICTORY_CARD_BUFFERS`), the submissions' own sends
/// (`VICTORY_SEND_OWN`: the card never reads the CPU's side), no upload
/// check, and a card that reads zeros from tiles without memory (tiled
/// resources tier 2 or more).
pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        if mode() == 0 {
            return false;
        }
        let Some(host) = crate::host::host() else {
            return false;
        };
        if !crate::shadow::cards() || !crate::host::own_sends() || crate::host::upcheck::on() {
            tracing::warn!(
                "VICTORY_WINDOWS_SPARSE is set but needs VICTORY_CARD_BUFFERS and VICTORY_SEND_OWN on and no upload check: windows as before"
            );
            return false;
        }
        let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
        // SAFETY: a plain query into a struct of its own size.
        let asked = unsafe { host.device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS, (&raw mut options).cast(), size_of_val(&options) as u32) };
        let tier = options.TiledResourcesTier.0;
        let on = asked.is_ok() && tier >= 2;
        tracing::info!(
            tier,
            on,
            verify = verify(),
            direct = std::env::var_os("VICTORY_WINDOWS_DIRECT").is_some_and(|v| v == "1"),
            "windows of title memory take the card's memory tile by tile (VICTORY_WINDOWS_SPARSE)"
        );
        on
    })
}

/// Whether a refresh of a window made tile by tile leaves its CPU's side
/// alone and the send reads title memory (`VICTORY_WINDOWS_DIRECT=1`; off by
/// default; never with `VICTORY_WINDOWS_SPARSE=verify`, which compares the
/// CPU's side).
pub(crate) fn direct() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_WINDOWS_DIRECT").is_some_and(|v| v == "1") && mode() == 1)
}

/// A heap or a buffer of the device, held by a plan until its mapping calls
/// are made.
struct Held<T>(T);
// SAFETY: D3D12 objects are free-threaded; only named in queue calls.
unsafe impl<T> Send for Held<T> {}
// SAFETY: as above.
unsafe impl<T> Sync for Held<T> {}

/// One mapping change of a plan, made on the queue by [`Maps::apply`].
enum Map {
    /// Tiles `tiles` of `buffer` are shown the heap tiles `from`.
    Give { buffer: Held<ID3D12Resource>, tiles: Vec<u32>, from: Vec<(Held<ID3D12Heap>, u32)> },
    /// Tiles `tiles` of `buffer` are left without memory.
    Null { buffer: Held<ID3D12Resource>, tiles: Vec<u32> },
}

/// The mapping changes of one submission's sends, in the order they were
/// planned ([`step`]): made on the queue right before the list of sends.
#[derive(Default)]
pub(crate) struct Maps(Vec<Map>);

impl Maps {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Makes the changes on `queue`, in order: every earlier submission's
    /// lists are on it already, this one's come after.
    pub(crate) fn apply(self, queue: &ID3D12CommandQueue) {
        if self.0.is_empty() {
            return;
        }
        let began = std::time::Instant::now();
        let size = |n: u32| D3D12_TILE_REGION_SIZE { NumTiles: n, UseBox: false.into(), Width: 0, Height: 0, Depth: 0 };
        let at = |tile: u32| D3D12_TILED_RESOURCE_COORDINATE { X: tile, Y: 0, Z: 0, Subresource: 0 };
        let mut calls = 0u64;
        for map in self.0 {
            match map {
                Map::Null { buffer, tiles } => {
                    // (Tiles next to each other as one region.)
                    let pairs: Vec<(u32, u32)> = tiles.iter().map(|&t| (t, t)).collect();
                    let runs = runs_of(&pairs);
                    let coordinates: Vec<D3D12_TILED_RESOURCE_COORDINATE> = runs.iter().map(|r| at(r.0)).collect();
                    let sizes: Vec<D3D12_TILE_REGION_SIZE> = runs.iter().map(|r| size(r.2)).collect();
                    let (flags, count) = (D3D12_TILE_RANGE_FLAG_NULL, tiles.len() as u32);
                    // SAFETY: a reserved buffer of the queue's device; as many
                    // regions as the two arrays hold, one range for all their
                    // tiles, in values that live through the call.
                    unsafe {
                        queue.UpdateTileMappings(
                            &buffer.0,
                            runs.len() as u32,
                            Some(coordinates.as_ptr()),
                            Some(sizes.as_ptr()),
                            None,
                            1,
                            Some(&raw const flags),
                            None,
                            Some(&raw const count),
                            D3D12_TILE_MAPPING_FLAG_NONE,
                        );
                    }
                    calls += 1;
                }
                Map::Give { buffer, tiles, from } => {
                    // One call for each heap.
                    let mut heaps: Vec<&ID3D12Heap> = Vec::new();
                    for (heap, _) in &from {
                        if !heaps.iter().any(|h| h.as_raw() == heap.0.as_raw()) {
                            heaps.push(&heap.0);
                        }
                    }
                    for heap in heaps {
                        let mut pairs = Vec::new();
                        for (&tile, (h, heap_tile)) in tiles.iter().zip(&from) {
                            if h.0.as_raw() == heap.as_raw() {
                                pairs.push((tile, *heap_tile));
                            }
                        }
                        // (Tiles next to each other in both as one region and
                        // one range.)
                        let runs = runs_of(&pairs);
                        let n = runs.len();
                        let coordinates: Vec<D3D12_TILED_RESOURCE_COORDINATE> = runs.iter().map(|r| at(r.0)).collect();
                        let sizes: Vec<D3D12_TILE_REGION_SIZE> = runs.iter().map(|r| size(r.2)).collect();
                        let starts: Vec<u32> = runs.iter().map(|r| r.1).collect();
                        let flags = vec![D3D12_TILE_RANGE_FLAG_NONE; n];
                        let counts: Vec<u32> = runs.iter().map(|r| r.2).collect();
                        // SAFETY: a reserved buffer and a heap of the queue's
                        // device; `n` regions and `n` ranges of the same tile
                        // counts, in arrays of that length that live through
                        // the call.
                        unsafe {
                            queue.UpdateTileMappings(
                                &buffer.0,
                                n as u32,
                                Some(coordinates.as_ptr()),
                                Some(sizes.as_ptr()),
                                heap,
                                n as u32,
                                Some(flags.as_ptr()),
                                Some(starts.as_ptr()),
                                Some(counts.as_ptr()),
                                D3D12_TILE_MAPPING_FLAG_NONE,
                            );
                        }
                        calls += 1;
                    }
                }
            }
        }
        STATS[4].fetch_add(calls, Ordering::Relaxed);
        STATS[5].fetch_add(began.elapsed().as_micros() as u64, Ordering::Relaxed);
        crate::host::tiles_mapped_on(queue);
    }
}

use windows::core::Interface as _;

/// What [`step`] read of title memory for a submission's sends, until the
/// sends are taken (`host::send::take`), and the mapping changes for the
/// list of sends.
pub(crate) struct Sources {
    /// Per entry of the dirty list as [`step`] left it: `None`, the bytes
    /// are the copy's CPU side's; or per range the address they are at.
    of: Vec<Option<Vec<usize>>>,
    /// Per entry as `of`: per range, whether its address is title memory
    /// (`VICTORY_WINDOWS_SPARSE_TITLE`: copied with `host::copy_mapped`, pages
    /// that are not there read as zeros), not memory of ours.
    title: Vec<Option<Vec<bool>>>,
    /// The ranges as read, one after the other; and the tiles made up of
    /// zeros and pieces of them. (Kept so that the addresses stay good.)
    read: Vec<u8>,
    images: Vec<u8>,
    maps: Maps,
}

/// The memory of [`Sources`] that have been taken, for the next.
static SPARE: Mutex<Vec<Vec<u8>>> = Mutex::new(Vec::new());

impl Sources {
    pub(crate) fn none() -> Sources {
        Sources { of: Vec::new(), title: Vec::new(), read: Vec::new(), images: Vec::new(), maps: Maps::default() }
    }

    fn new() -> Sources {
        let mut spare = SPARE.lock().unwrap_or_else(|e| e.into_inner());
        let mut take = || {
            let mut bytes = spare.pop().unwrap_or_default();
            bytes.clear();
            bytes
        };
        Sources { of: Vec::new(), title: Vec::new(), read: take(), images: take(), maps: Maps::default() }
    }

    /// The addresses of the bytes of entry `entry`'s ranges, if they are
    /// not its copy's CPU side's.
    pub(crate) fn of(&self, entry: usize) -> Option<&[usize]> {
        self.of.get(entry)?.as_deref()
    }

    /// Whether range `range` of entry `entry` ([`Sources::of`]) is to be
    /// copied out of title memory (with `host::copy_mapped`).
    pub(crate) fn from_title(&self, entry: usize, range: usize) -> bool {
        self.title.get(entry).and_then(Option::as_ref).and_then(|t| t.get(range)).copied().unwrap_or(false)
    }

    /// Whether any entry's bytes are not its CPU side's.
    pub(crate) fn any(&self) -> bool {
        self.of.iter().any(Option::is_some)
    }

    /// The mapping changes, for the list of sends.
    pub(crate) fn take_maps(&mut self) -> Maps {
        std::mem::take(&mut self.maps)
    }

    /// The sends are not taken into memory of the submission's own after
    /// all (none could be had): the card will copy out of the CPU's sides,
    /// which get the bytes now.
    pub(crate) fn into_cpu_sides(&self, dirty: &[(Arc<Shadow>, DirtyRanges)]) {
        for (entry, (shadow, ranges)) in dirty.iter().enumerate() {
            let Some(from) = self.of(entry) else {
                continue;
            };
            let data = shadow.card_data().cast_mut();
            for (j, (&(a, b), &at)) in ranges.iter().zip(from).enumerate() {
                if self.from_title(entry, j) {
                    // SAFETY: inside the CPU side's mapping, as below.
                    crate::host::copy_mapped(unsafe { data.add(a) }, at as *const u8, b - a, false);
                    continue;
                }
                // SAFETY: `at` holds the range's bytes ([`step`]); the CPU's
                // side holds the buffer's, and nothing else writes it now.
                unsafe { std::ptr::copy_nonoverlapping(at as *const u8, data.add(a), b - a) };
            }
        }
    }
}

impl Drop for Sources {
    fn drop(&mut self) {
        /// Kept for the next submission at most (a world frame's sends of
        /// windows are some tens of MB).
        const MOST: usize = 256 << 20;
        let mut spare = SPARE.lock().unwrap_or_else(|e| e.into_inner());
        for bytes in [std::mem::take(&mut self.read), std::mem::take(&mut self.images)] {
            if bytes.capacity() > 0 && bytes.capacity() <= MOST && spare.len() < 8 {
                spare.push(bytes);
            }
        }
    }
}

/// One heap of the pool: which of its tiles are taken.
struct Heap {
    heap: ID3D12Heap,
    taken: [u64; (HEAP_TILES / 64) as usize],
    count: u32,
}

// SAFETY: a heap of the device, named only in queue and device calls, which
// any thread may make; the rest is plain numbers behind `POOL`'s lock.
unsafe impl Send for Heap {}

/// The pool's heaps by place; a place is empty after its heap went back to
/// the card.
static POOL: Mutex<Vec<Option<Heap>>> = Mutex::new(Vec::new());

/// Up to `count` tiles, each (place of its heap, tile in it, the heap), from
/// the lowest places first so that the highest heaps empty; fewer if the
/// card gives no more heaps.
fn take(device: &ID3D12Device, count: usize) -> Vec<(u32, u32, ID3D12Heap)> {
    let mut out = Vec::with_capacity(count);
    let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    while out.len() < count {
        let place = match pool.iter().position(|h| h.as_ref().is_some_and(|h| h.count < HEAP_TILES)) {
            Some(place) => place,
            None => {
                let desc = D3D12_HEAP_DESC {
                    SizeInBytes: u64::from(HEAP_TILES) * TILE as u64,
                    Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                    Alignment: 0,
                    Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
                };
                let mut made: Option<ID3D12Heap> = None;
                // SAFETY: plain creation; the out pointer is ours.
                if let Err(e) = unsafe { device.CreateHeap::<ID3D12Heap>(&raw const desc, &raw mut made) } {
                    static SAID: AtomicU64 = AtomicU64::new(0);
                    if SAID.fetch_add(1, Ordering::Relaxed) < 8 {
                        tracing::warn!(error = %e, "no heap for the tiles of windows of title memory: their bytes wait for the next submission");
                    }
                    break;
                }
                let Some(heap) = made else {
                    break;
                };
                crate::host::name(&heap, || "tiles of windows of title memory (VICTORY_WINDOWS_SPARSE)".into());
                STATS[6].fetch_add(u64::from(HEAP_TILES) * TILE as u64, Ordering::Relaxed);
                let fresh = Heap { heap, taken: [0; (HEAP_TILES / 64) as usize], count: 0 };
                match pool.iter().position(Option::is_none) {
                    Some(place) => {
                        pool[place] = Some(fresh);
                        place
                    }
                    None => {
                        pool.push(Some(fresh));
                        pool.len() - 1
                    }
                }
            }
        };
        let Some(h) = pool[place].as_mut() else {
            break;
        };
        while out.len() < count && h.count < HEAP_TILES {
            let Some(word) = h.taken.iter().position(|&w| w != u64::MAX) else {
                break;
            };
            let bit = h.taken[word].trailing_ones();
            h.taken[word] |= 1 << bit;
            h.count += 1;
            out.push((place as u32, word as u32 * 64 + bit, h.heap.clone()));
        }
    }
    out
}

/// Gives `tiles` (place, tile) back; a heap with no tile taken goes back to
/// the card (retired: submissions still running may read through it) unless
/// it is the pool's only one. Called once the mapping change that took them
/// from their window is planned (it goes to the queue ahead of any that
/// gives them again), or when the window's copy is dropped (it is retired
/// itself, so nothing on the card reads through it any more).
fn give_back(tiles: &[(u32, u32)]) {
    let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    for &(place, tile) in tiles {
        let Some(Some(h)) = pool.get_mut(place as usize) else {
            continue;
        };
        let (word, bit) = ((tile / 64) as usize, tile % 64);
        if h.taken[word] >> bit & 1 != 0 {
            h.taken[word] &= !(1 << bit);
            h.count -= 1;
        }
        // (Up to two empty heaps stay for the next tiles: the title zeroes and
        // fills tiles every few frames, and a heap made and retired each time
        // is churn of the kernel's.)
        if h.count == 0 && pool.iter().flatten().filter(|h| h.count == 0).count() > 2 {
            if let Some(gone) = pool[place as usize].take() {
                crate::host::retire(Held(gone.heap));
            }
            STATS[6].fetch_sub(u64::from(HEAP_TILES) * TILE as u64, Ordering::Relaxed);
        }
    }
}

/// The tiles of one window.
pub(crate) struct Tiles {
    /// Per tile of the buffer: 0 without memory, else 1 + place *
    /// `HEAP_TILES` + tile.
    slots: Mutex<Vec<u32>>,
    /// The bytes of the tiles it holds.
    given: AtomicU64,
    /// Per tile: shaders may write it, so it has memory from the next
    /// submission on and keeps it.
    kept: Mutex<Vec<bool>>,
    /// Whether a tile of `kept` has no memory yet.
    wanting: AtomicBool,
    /// Per tile: 0, or the stamp it was given when a send brought it whole
    /// as zeros and it kept its memory ([`ZEROED`]). Locked after `slots`.
    zero: Mutex<Vec<u32>>,
    /// The buffer's bytes.
    bytes: usize,
}

/// The windows with a tile shaders may write that has no memory yet
/// ([`Tiles::want`]), for the next [`step`].
static WANTING: Mutex<Vec<std::sync::Weak<Shadow>>> = Mutex::new(Vec::new());

impl Tiles {
    pub(crate) fn new(bytes: u64) -> Tiles {
        STATS[0].fetch_add(1, Ordering::Relaxed);
        STATS[8].fetch_add(bytes, Ordering::Relaxed);
        Tiles {
            slots: Mutex::new(vec![0; (bytes as usize).div_ceil(TILE)]),
            given: AtomicU64::new(0),
            kept: Mutex::new(vec![false; (bytes as usize).div_ceil(TILE)]),
            wanting: AtomicBool::new(false),
            zero: Mutex::new(vec![0; (bytes as usize).div_ceil(TILE)]),
            bytes: bytes as usize,
        }
    }

    /// Shaders may write offsets `[from, to)` of the window `shadow` (whose
    /// tiles these are): those tiles get memory before the next submission
    /// runs, and keep it. Called when the range is declared, by the thread
    /// that records.
    pub(crate) fn want(&self, shadow: &Arc<Shadow>, from: usize, to: usize) {
        let to = to.min(self.bytes);
        if from >= to {
            return;
        }
        let mut kept = self.kept.lock().unwrap_or_else(|e| e.into_inner());
        let mut new = 0u64;
        for tile in from / TILE..to.div_ceil(TILE) {
            if !std::mem::replace(&mut kept[tile], true) {
                new += 1;
            }
        }
        if new > 0 {
            STATS[9].fetch_add(new, Ordering::Relaxed);
            if !self.wanting.swap(true, Ordering::AcqRel) {
                WANTING.lock().unwrap_or_else(|e| e.into_inner()).push(Arc::downgrade(shadow));
            }
        }
    }
}

impl Drop for Tiles {
    fn drop(&mut self) {
        let slots = self.slots.get_mut().unwrap_or_else(|e| e.into_inner());
        let held: Vec<(u32, u32)> = slots.iter().filter(|&&s| s != 0).map(|&s| ((s - 1) / HEAP_TILES, (s - 1) % HEAP_TILES)).collect();
        give_back(&held);
        STATS[0].fetch_sub(1, Ordering::Relaxed);
        STATS[1].fetch_sub(*self.given.get_mut(), Ordering::Relaxed);
        STATS[8].fetch_sub(self.bytes as u64, Ordering::Relaxed);
        let kept = self.kept.get_mut().unwrap_or_else(|e| e.into_inner());
        STATS[9].fetch_sub(kept.iter().filter(|&&k| k).count() as u64, Ordering::Relaxed);
        let zero = self.zero.get_mut().unwrap_or_else(|e| e.into_inner());
        BUDGET[6].fetch_sub(zero.iter().filter(|&&z| z != 0).count() as u64, Ordering::Relaxed);
    }
}

/// What a send does to a window's tiles.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Plan {
    /// Tiles that get memory, in order.
    pub(crate) give: Vec<u32>,
    /// Tiles whose memory goes back, in order.
    pub(crate) back: Vec<u32>,
    /// Offsets beside the noted bytes in a tile that gets memory: they go up
    /// too, as zeros (the card read zeros there until now, and the tile's new
    /// memory holds what its last owner left). `=verify` checks the CPU's
    /// side holds zeros there.
    pub(crate) zero: Vec<(usize, usize)>,
    /// The offsets that go up, in order and joined.
    pub(crate) send: Vec<(usize, usize)>,
    /// The same before joining: each a piece of one range, or the whole of
    /// a tile that gets memory.
    pub(crate) parts: Vec<(usize, usize)>,
    /// Tiles with memory sent whole as zeros that keep it (`keep_zero`):
    /// they hold only zeros after this send.
    pub(crate) zeroed: Vec<u32>,
}

/// The plan for a send of `ranges` (offsets, in order, joined) to a window
/// of `bytes` bytes. `has(tile)`: the tile has memory. `zeros(from, to)`:
/// the bytes going up there are all zeros. `keep(tile)`: shaders may write
/// the tile, which must have memory and keep it. `whole`: a tile to keep
/// may have none yet, so every tile is looked at, not only those of the
/// ranges. `keep_zero`: a tile with memory sent whole as zeros keeps it, and
/// the zeros go up (else it gives it back).
pub(crate) fn plan(
    ranges: &[(usize, usize)],
    bytes: usize,
    whole: bool,
    keep_zero: bool,
    has: &dyn Fn(u32) -> bool,
    zeros: &dyn Fn(usize, usize) -> bool,
    keep: &dyn Fn(u32) -> bool,
) -> Plan {
    let mut plan = Plan::default();
    let tiles = bytes.div_ceil(TILE) as u32;
    let span = |tile: u32| (tile as usize * TILE, ((tile as usize + 1) * TILE).min(bytes));
    let mut send: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    let mut next = 0usize;
    // (Tiles no range touches matter only when every tile is to have memory.)
    let mut tile = if whole { 0 } else { ranges.first().map_or(tiles, |r| (r.0 / TILE) as u32) };
    while tile < tiles {
        let (from, to) = span(tile);
        while next < ranges.len() && ranges[next].1 <= from {
            next += 1;
        }
        // The pieces of the ranges in this tile.
        let pieces: Vec<(usize, usize)> =
            ranges[next..].iter().take_while(|r| r.0 < to).map(|r| (r.0.max(from), r.1.min(to))).filter(|p| p.0 < p.1).collect();
        if pieces.is_empty() && !whole {
            // On to the tile of the next range.
            match ranges.get(next) {
                Some(r) => tile = ((r.0 / TILE) as u32).max(tile + 1),
                None => break,
            }
            continue;
        }
        let all = pieces.len() == 1 && pieces[0] == (from, to);
        if has(tile) {
            if all && !keep(tile) && zeros(from, to) {
                if keep_zero {
                    plan.zeroed.push(tile);
                    send.push((from, to));
                } else {
                    plan.back.push(tile);
                }
            } else {
                send.extend(&pieces);
            }
        } else if keep(tile) || !pieces.iter().all(|p| zeros(p.0, p.1)) {
            plan.give.push(tile);
            // Beside the pieces the tile holds zeros.
            let mut at = from;
            for p in &pieces {
                if p.0 > at {
                    plan.zero.push((at, p.0));
                }
                at = p.1;
            }
            if at < to {
                plan.zero.push((at, to));
            }
            send.push((from, to));
        }
        tile += 1;
    }
    plan.parts = send.clone();
    for r in send {
        match plan.send.last_mut() {
            Some(last) if r.0 <= last.1 => last.1 = last.1.max(r.1),
            _ => plan.send.push(r),
        }
    }
    plan
}

/// A range of a direct window not read into memory of ours
/// (`VICTORY_WINDOWS_SPARSE_TITLE`): its place in [`sources_of`]'s `places`.
pub(crate) const UNREAD: usize = usize::MAX;

/// Where a part's bytes are ([`sources_of`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// In `read`, at the place given.
    Read,
    /// In `images`, at the place given.
    Image,
    /// In title memory, at the window's offset given.
    Title,
}

/// Where the bytes of each part of a plan are, with the window's CPU's side
/// not written: `ranges` the ranges as noted (in order), `places[j]` where
/// range `j`'s bytes begin in `read`, or [`UNREAD`]: in title memory. A part
/// is a piece of one range (its bytes are in `read`, or title memory's), or a
/// whole tile that gets memory: an image of it is made in `images`, zeros
/// with the pieces of it (`fetch(offset, into)` reads a piece of a range
/// not read out of title memory). Parts that touch in the window and in
/// where their bytes are go up as one. Returns the offsets that go up and,
/// for each, where its bytes begin and in which.
pub(crate) fn sources_of(
    parts: &[(usize, usize)],
    give: &[u32],
    ranges: &[(usize, usize)],
    places: &[usize],
    read: &[u8],
    images: &mut Vec<u8>,
    fetch: &dyn Fn(usize, &mut [u8]),
) -> (Vec<(usize, usize)>, Vec<(usize, Kind)>) {
    let mut out: Vec<(usize, usize)> = Vec::with_capacity(parts.len());
    let mut from: Vec<(usize, Kind)> = Vec::with_capacity(parts.len());
    for &(a, b) in parts {
        let j = ranges.partition_point(|r| r.1 <= a);
        let given = a % TILE == 0 && give.contains(&((a / TILE) as u32));
        let source = if given {
            let image = images.len();
            images.resize(image + (b - a), 0);
            for (k, &(ra, rb)) in ranges.iter().enumerate().skip(j).take_while(|(_, r)| r.0 < b) {
                let (pa, pb) = (ra.max(a), rb.min(b));
                if pa < pb {
                    let into = &mut images[image + pa - a..image + pb - a];
                    if places[k] == UNREAD {
                        fetch(pa, into);
                    } else {
                        let piece = places[k] + pa - ra;
                        into.copy_from_slice(&read[piece..piece + pb - pa]);
                    }
                }
            }
            (image, Kind::Image)
        } else if places[j] == UNREAD {
            (a, Kind::Title)
        } else {
            (places[j] + a - ranges[j].0, Kind::Read)
        };
        match (out.last_mut(), from.last()) {
            (Some(last), Some(&(at, kind))) if last.1 == a && kind == source.1 && at + (last.1 - last.0) == source.0 => last.1 = b,
            _ => {
                out.push((a, b));
                from.push(source);
            }
        }
    }
    (out, from)
}

/// Whether `len` bytes at `at` are all zero.
///
/// # Safety
/// `len` readable bytes at `at`.
unsafe fn all_zero(at: *const u8, len: usize) -> bool {
    // SAFETY: the caller's.
    let bytes = unsafe { std::slice::from_raw_parts(at, len) };
    // SAFETY: any bytes are valid words; the ends are looked at as bytes.
    let (head, words, tail) = unsafe { bytes.align_to::<u64>() };
    head.iter().all(|&b| b == 0) && words.iter().all(|&w| w == 0) && tail.iter().all(|&b| b == 0)
}

/// Before the sends `dirty` are taken (`Host::card_take`, by the thread
/// that prepares the submission): of each window made tile by tile, the
/// tiles its send needs are given memory, the tiles sent whole as zeros give
/// theirs back, and its ranges become what goes up after that. The tiles
/// shaders may write ([`Tiles::want`]; and all those of a window among
/// `written`, which this submission declares or looks at) get memory
/// whatever they hold. Copies whose ranges come out empty are dropped from
/// `dirty`. Returns where the bytes of the ranges are, for the windows whose
/// CPU's side does not hold them, and the mapping changes for the list of
/// sends ([`Sources::take_maps`]).
pub(crate) fn step<'a>(
    device: &ID3D12Device,
    dirty: &mut Vec<(Arc<Shadow>, DirtyRanges)>,
    written: impl Iterator<Item = &'a Arc<Shadow>>,
) -> Sources {
    if STATS[0].load(Ordering::Relaxed) == 0 && !on() {
        return Sources::none();
    }
    let mut sources = Sources::new();
    for shadow in written {
        if let Some(tiles) = shadow.sparse() {
            tiles.want(shadow, 0, tiles.bytes);
        }
    }
    let wanting = std::mem::take(&mut *WANTING.lock().unwrap_or_else(|e| e.into_inner()));
    for shadow in wanting.iter().filter_map(std::sync::Weak::upgrade) {
        if !dirty.iter().any(|(s, _)| Arc::ptr_eq(s, &shadow)) {
            dirty.push((shadow, Arc::new(Vec::new())));
        }
    }
    // (The budget) Over it: tiles of zeros give their memory back.
    let over = over();
    if over {
        make_room(&mut sources.maps);
    }
    prune_zeroed();
    if !dirty.iter().any(|(s, _)| s.sparse().is_some()) {
        return sources;
    }
    let planning = std::time::Instant::now();
    // The windows whose CPU's side does not hold what a refresh noted
    // (`Shadow::copy` with [`direct`]): title memory is read for their
    // ranges now, all of them one after the other into `sources.read`, on
    // several threads.
    let mut at: Vec<Option<Vec<usize>>> = Vec::with_capacity(dirty.len());
    let mut reads: Vec<(usize, usize, usize)> = Vec::new();
    let mut total = 0usize;
    for (shadow, ranges) in dirty.iter() {
        if shadow.sparse().is_none() || !shadow.twin_gone() {
            at.push(None);
            continue;
        }
        let start = shadow.span().0 as usize;
        let mut places = Vec::with_capacity(ranges.len());
        // (`VICTORY_WINDOWS_SPARSE_TITLE`) A range the plan needs no look at
        // (all its tiles have memory, it covers none of them whole, the
        // window's tiles are not all looked at) and that goes up as a copy
        // is copied out of title memory by the send itself.
        let bytes = shadow.sparse().map_or(0, |t| t.bytes);
        let unread = |a: usize, b: usize, slots: &[u32]| {
            (a / TILE..b.div_ceil(TILE)).all(|t| {
                let (from, to) = (t * TILE, ((t + 1) * TILE).min(bytes));
                slots.get(t).is_some_and(|&s| s != 0) && !(a <= from && b >= to)
            }) && !crate::host::goes_as_words(a, b - a)
        };
        let tiles = shadow.sparse().filter(|t| title_sends() && !t.wanting.load(Ordering::Acquire));
        let slots = tiles.map(|t| t.slots.lock().unwrap_or_else(|e| e.into_inner()));
        for &(a, b) in ranges.iter() {
            if let Some(slots) = &slots
                && unread(a, b, slots)
            {
                places.push(UNREAD);
                TITLE[0].fetch_add((b - a) as u64, Ordering::Relaxed);
                continue;
            }
            places.push(total);
            reads.push((start + a, total, b - a));
            total += b - a;
        }
        drop(slots);
        at.push(Some(places));
    }
    if total > 0 {
        let began = std::time::Instant::now();
        sources.read.reserve(total);
        let to = sources.read.as_mut_ptr() as usize;
        // Some megabytes to a piece of work.
        const AT_A_TIME: usize = 2 << 20;
        let mut work: Vec<(usize, usize)> = Vec::new();
        let (mut first, mut bytes) = (0, 0);
        for (i, r) in reads.iter().enumerate() {
            bytes += r.2;
            if bytes >= AT_A_TIME {
                work.push((first, i + 1));
                (first, bytes) = (i + 1, 0);
            }
        }
        if first < reads.len() {
            work.push((first, reads.len()));
        }
        let reads = &reads;
        let work = &work;
        let one = |n: usize| {
            for &(from, place, len) in &reads[work[n].0..work[n].1] {
                // (Pages that are not there read as zeros.)
                crate::host::copy_mapped((to + place) as *mut u8, from as *const u8, len, false);
            }
        };
        if work.len() > 1 {
            crate::land::each_under(work.len(), &one);
        } else if work.len() == 1 {
            one(0);
        }
        // SAFETY: `total` bytes were reserved and every one of them is in a
        // range that was just written (`copy_mapped` writes all it is asked).
        unsafe { sources.read.set_len(total) };
        READ[0].fetch_add(total as u64, Ordering::Relaxed);
        READ[1].fetch_add(reads.len() as u64, Ordering::Relaxed);
        READ[2].fetch_add(began.elapsed().as_micros() as u64, Ordering::Relaxed);
    }
    // Where each range's bytes are, as offsets until every image is made:
    // in `read`, in `images`, or title memory's (the window's offset).
    let mut of: Vec<Option<Vec<(usize, Kind)>>> = Vec::with_capacity(dirty.len());
    // Tiles of zeros that keep memory, for [`ZEROED`] once no window's lock is held.
    let mut zeroed: Vec<(std::sync::Weak<Shadow>, u32, u32)> = Vec::new();
    // (Over the budget, tiles of zeros go back at once, as before.)
    let keep_zeros = keep_zero() && !over;
    for ((shadow, ranges), at) in dirty.iter_mut().zip(at) {
        let Some(tiles) = shadow.sparse() else {
            of.push(None);
            continue;
        };
        let data = shadow.card_data().cast_mut();
        let mut slots = tiles.slots.lock().unwrap_or_else(|e| e.into_inner());
        // (Before the look at `kept`: a range declared from here on asks again.)
        let whole = tiles.wanting.swap(false, Ordering::AcqRel);
        let kept = tiles.kept.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let mut plan = {
            let has = |tile: u32| slots.get(tile as usize).is_some_and(|&s| s != 0);
            // SAFETY: offsets inside the copy's CPU side, which holds the
            // buffer's bytes; nothing writes it now (refreshes of a
            // submission are done when its sends are taken). Or, read from
            // title memory: a piece of one range, inside what was read for it.
            let zeros = |from: usize, to: usize| unsafe {
                match &at {
                    Some(places) => {
                        let j = ranges.partition_point(|r| r.1 <= from);
                        if places[j] == UNREAD {
                            // (Not read: a tile of it went meanwhile. Read now.)
                            let mut piece = vec![0u8; to - from];
                            crate::host::copy_mapped(piece.as_mut_ptr(), (shadow.span().0 as usize + from) as *const u8, to - from, false);
                            all_zero(piece.as_ptr(), to - from)
                        } else {
                            all_zero(sources.read.as_ptr().add(places[j] + from - ranges[j].0), to - from)
                        }
                    }
                    None => all_zero(data.add(from), to - from),
                }
            };
            let keep = |tile: u32| kept.get(tile as usize).copied().unwrap_or(false);
            plan(ranges, tiles.bytes, whole, keep_zeros, &has, &zeros, &keep)
        };
        let span = |tile: u32| (tile as usize * TILE, ((tile as usize + 1) * TILE).min(tiles.bytes));
        let mut refused: Vec<u32> = Vec::new();
        // Tiles back first: a tile one window gives back may be given to the
        // next, and its mapping change comes after this one.
        if !plan.back.is_empty() {
            let held: Vec<(u32, u32)> = plan
                .back
                .iter()
                .map(|&tile| {
                    let s = std::mem::take(&mut slots[tile as usize]) - 1;
                    (s / HEAP_TILES, s % HEAP_TILES)
                })
                .collect();
            sources.maps.0.push(Map::Null { buffer: Held(shadow.buffer.clone()), tiles: plan.back.clone() });
            give_back(&held);
            let bytes = held.len() as u64 * TILE as u64;
            tiles.given.fetch_sub(bytes, Ordering::Relaxed);
            STATS[1].fetch_sub(bytes, Ordering::Relaxed);
            STATS[3].fetch_add(held.len() as u64, Ordering::Relaxed);
        }
        if !plan.give.is_empty() {
            let got = take(device, plan.give.len());
            if got.len() < plan.give.len() {
                // No memory for the rest: their bytes are asked for again by
                // the next submission.
                refused = plan.give.split_off(got.len());
                STATS[7].fetch_add(refused.len() as u64, Ordering::Relaxed);
                // (And a tile to keep that got none is looked for again.)
                if !tiles.wanting.swap(true, Ordering::AcqRel) {
                    WANTING.lock().unwrap_or_else(|e| e.into_inner()).push(Arc::downgrade(shadow));
                }
                for &tile in &refused {
                    let (from, to) = span(tile);
                    plan.zero.retain(|z| z.1 <= from || z.0 >= to);
                    plan.parts.retain(|p| p.1 <= from || p.0 >= to);
                    let mut left = Vec::with_capacity(plan.send.len() + 1);
                    for &(a, b) in &plan.send {
                        if a < from.min(b) {
                            left.push((a, from.min(b)));
                        }
                        if b > to.max(a) {
                            left.push((to.max(a), b));
                        }
                    }
                    plan.send = left;
                    // What the ranges held of it, at least: all the tile's
                    // pieces lie in it.
                    for &(a, b) in ranges.iter() {
                        if a < to && b > from {
                            shadow.resend(a.max(from), b.min(to));
                        }
                    }
                }
            }
            // (The CPU's side holds zeros beside the pieces already: what is
            // not noted there is what the card read, zeros. It is not written
            // here: a refresh for the next submission may be writing it, and its
            // range is noted for that one. `=verify` checks it.)
            if !got.is_empty() {
                let mut from = Vec::with_capacity(got.len());
                for (&tile, (place, heap_tile, heap)) in plan.give.iter().zip(got) {
                    slots[tile as usize] = 1 + place * HEAP_TILES + heap_tile;
                    from.push((Held(heap), heap_tile));
                }
                sources.maps.0.push(Map::Give { buffer: Held(shadow.buffer.clone()), tiles: plan.give.clone(), from });
                let bytes = plan.give.len() as u64 * TILE as u64;
                tiles.given.fetch_add(bytes, Ordering::Relaxed);
                STATS[1].fetch_add(bytes, Ordering::Relaxed);
                STATS[2].fetch_add(plan.give.len() as u64, Ordering::Relaxed);
                if over {
                    BUDGET[5].fetch_add(plan.give.len() as u64, Ordering::Relaxed);
                }
            }
        }
        // Tiles of zeros: those this send zeroes are stamped; those it brings
        // other bytes to, or that went back, are not tiles of zeros any more.
        {
            let mut zero = tiles.zero.lock().unwrap_or_else(|e| e.into_inner());
            let mut clear = |t: usize| {
                if zero.get(t).is_some_and(|&z| z != 0) {
                    zero[t] = 0;
                    BUDGET[6].fetch_sub(1, Ordering::Relaxed);
                }
            };
            for &(a, b) in &plan.parts {
                for t in a / TILE..b.div_ceil(TILE) {
                    if !plan.zeroed.contains(&(t as u32)) {
                        clear(t);
                    }
                }
            }
            for &t in &plan.back {
                clear(t as usize);
            }
            for &t in &plan.zeroed {
                let t = t as usize;
                if zero[t] == 0 {
                    BUDGET[6].fetch_add(1, Ordering::Relaxed);
                }
                let stamp = stamp();
                zero[t] = stamp;
                zeroed.push((Arc::downgrade(shadow), t as u32, stamp));
            }
            BUDGET[7].fetch_add(plan.zeroed.len() as u64, Ordering::Relaxed);
        }
        if verify() && at.is_none() {
            // Every tile the ranges touch: one without memory holds only
            // zeros (that is what the card reads there); one shaders may
            // write has memory.
            let mut checked = 0u64;
            let mut differ = 0u64;
            // Beside the pieces of a tile that gets memory: zeros.
            for &(from, to) in &plan.zero {
                checked += 1;
                // SAFETY: inside the CPU side's mapping, as above.
                if !unsafe { all_zero(data.add(from), to - from) } {
                    differ += 1;
                }
            }
            let mut seen = u32::MAX;
            for &(a, b) in ranges.iter() {
                for tile in (a / TILE) as u32..b.div_ceil(TILE) as u32 {
                    if tile == seen || refused.contains(&tile) {
                        continue;
                    }
                    seen = tile;
                    checked += 1;
                    let (from, to) = span(tile);
                    let has = slots.get(tile as usize).is_some_and(|&s| s != 0);
                    // SAFETY: inside the CPU side's mapping, as above.
                    let bad = !has && (!unsafe { all_zero(data.add(from), to - from) } || whole && kept.get(tile as usize).copied().unwrap_or(false));
                    if bad {
                        differ += 1;
                        static SAID: AtomicU64 = AtomicU64::new(0);
                        if SAID.fetch_add(1, Ordering::Relaxed) < 16 {
                            tracing::warn!(
                                window = format_args!("{:#x}", shadow.span().0),
                                tile,
                                "VICTORY_WINDOWS_SPARSE=verify: a tile without memory would read zeros where the window holds bytes"
                            );
                        }
                    }
                }
            }
            STATS[10].fetch_add(checked, Ordering::Relaxed);
            STATS[11].fetch_add(differ, Ordering::Relaxed);
        }
        let Some(places) = at else {
            *ranges = Arc::new(plan.send);
            of.push(None);
            continue;
        };
        let title = shadow.span().0 as usize;
        let fetch = |offset: usize, into: &mut [u8]| {
            // (Pages that are not there read as zeros.)
            crate::host::copy_mapped(into.as_mut_ptr(), (title + offset) as *const u8, into.len(), false);
        };
        let (out, from) = sources_of(&plan.parts, &plan.give, ranges, &places, &sources.read, &mut sources.images, &fetch);
        // A window whose CPU's side is compared with what shaders write
        // (`Shadow::twin_kept_from_here` raced a refresh that left it
        // alone): it takes what goes up too.
        if shadow.twin_compared() {
            for (&(a, b), &(place, kind)) in out.iter().zip(&from) {
                let bytes = match kind {
                    Kind::Image => &sources.images[place..place + b - a],
                    Kind::Read => &sources.read[place..place + b - a],
                    Kind::Title => {
                        // SAFETY: inside the CPU side's mapping, as above.
                        fetch(a, unsafe { std::slice::from_raw_parts_mut(data.add(a), b - a) });
                        continue;
                    }
                };
                // SAFETY: inside the CPU side's mapping, as above.
                unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), data.add(a), b - a) };
            }
        }
        *ranges = Arc::new(out);
        of.push(Some(from));
    }
    if !zeroed.is_empty() {
        ZEROED.lock().unwrap_or_else(|e| e.into_inner()).extend(zeroed);
    }
    // (Every image is made: the addresses hold from here on.)
    let (read, images) = (sources.read.as_ptr() as usize, sources.images.as_ptr() as usize);
    let keep: Vec<bool> = dirty.iter().map(|(shadow, ranges)| shadow.sparse().is_none() || !ranges.is_empty()).collect();
    let (mut a, mut b) = (keep.iter(), keep.iter());
    of.retain(|_| a.next().copied().unwrap_or(true));
    dirty.retain(|_| b.next().copied().unwrap_or(true));
    sources.title = of.iter().map(|entry| entry.as_ref().map(|from| from.iter().map(|&(_, kind)| kind == Kind::Title).collect())).collect();
    sources.of = of
        .into_iter()
        .zip(dirty.iter())
        .map(|(entry, (shadow, _))| {
            let title = shadow.span().0 as usize;
            entry.map(|from| {
                from.into_iter()
                    .map(|(at, kind)| match kind {
                        Kind::Image => images + at,
                        Kind::Read => read + at,
                        Kind::Title => title + at,
                    })
                    .collect()
            })
        })
        .collect();
    TITLE[1].fetch_add(planning.elapsed().as_micros() as u64, Ordering::Relaxed);
    TITLE[2].fetch_add(1, Ordering::Relaxed);
    sources
}

/// With the memory census: what the windows made tile by tile hold.
/// Nothing while there are none.
pub(crate) fn line() {
    let s: Vec<u64> = STATS.iter().map(|s| s.load(Ordering::Relaxed)).collect();
    if s[0] == 0 && s[2] == 0 {
        return;
    }
    let [read, ranges, us] = [0, 1, 2].map(|i| READ[i].swap(0, Ordering::Relaxed));
    if read > 0 {
        tracing::info!(
            "windows on the card tile by tile, since the last line: {:.1} MB of title memory read for their sends in {} ranges, {:.1} ms \
             (VICTORY_WINDOWS_DIRECT=1: refreshes do not write a CPU's side)",
            read as f64 / 1e6,
            ranges,
            us as f64 / 1e3
        );
    }
    tracing::info!(
        "windows of title memory on the card tile by tile (VICTORY_WINDOWS_SPARSE): {} alive, {} MB of windows, {} MB of tiles given to them now, \
         {} MB saved (not in the PC's memory shared with the card, nor on the card); since the start {} tiles given, {} taken back, {} mapping calls \
         in {} ms; the pool's heaps {} MB; {} tiles had to wait for memory; {} MB of tiles shaders may write (they keep their memory); verify: {} tiles \
         checked, {} differ",
        s[0],
        s[8] >> 20,
        s[1] >> 20,
        s[8].saturating_sub(s[1]) >> 20,
        s[2],
        s[3],
        s[4],
        s[5] / 1000,
        s[6] >> 20,
        s[7],
        s[9] * TILE as u64 >> 20,
        s[10],
        s[11],
    );
    let [title, step_us, steps] = [0, 1, 2].map(|i| TITLE[i].swap(0, Ordering::Relaxed));
    let b: Vec<u64> = BUDGET.iter().map(|b| b.load(Ordering::Relaxed)).collect();
    tracing::info!(
        "windows tile by tile, the budget (VICTORY_WINDOWS_SPARSE_BUDGET_MB={:?}): line {} MB, {} {} MB at the last look, over: {}; {} MB of tiles;          since the start {} windows ({} MB) made as before for the budget, {} tiles of zeros given back for room, {} tiles given while over;          {} tiles of zeros keep memory now ({} MB), {} sends kept one (VICTORY_WINDOWS_SPARSE_KEEP_ZERO); since the last line {} steps took {:.1} ms          with the reads, {:.1} MB copied by the sends out of title memory straight (VICTORY_WINDOWS_SPARSE_TITLE)",
        budget(),
        b[0] >> 20,
        if budget() == Budget::Auto { "the card's memory in use" } else { "tiles" },
        b[1] >> 20,
        b[8] != 0,
        s[1] >> 20,
        b[2],
        b[3] >> 20,
        b[4],
        b[5],
        b[6],
        b[6] * TILE as u64 >> 20,
        b[7],
        steps,
        step_us as f64 / 1e3,
        title as f64 / 1e6,
    );
}

#[cfg(test)]
mod tests {
    use super::{Budget, Kind, Plan, TILE, UNREAD, budget_of, plan, runs_of, sources_of};

    const T: usize = TILE;

    fn run(ranges: &[(usize, usize)], bytes: usize, whole: bool, has: &[u32], zero: &[(usize, usize)]) -> Plan {
        let has = |tile: u32| has.contains(&tile);
        // Zero where a listed range holds all of it.
        let zeros = |from: usize, to: usize| zero.iter().any(|z| z.0 <= from && to <= z.1);
        // (With `whole`, every tile is one shaders may write.)
        plan(ranges, bytes, whole, false, &has, &zeros, &|_| whole)
    }

    #[test]
    fn the_tiles_shaders_may_write_get_memory_and_keep_it_the_others_do_not() {
        let keep = |tile: u32| tile == 2;
        let has = |tile: u32| tile == 1;
        let p = plan(&[(T, 2 * T), (3 * T + 8, 3 * T + 16)], 4 * T, true, false, &has, &|_, _| true, &keep);
        assert_eq!(p.give, [2]);
        assert_eq!(p.back, [1]);
        assert_eq!(p.zero, [(2 * T, 3 * T)]);
        assert_eq!(p.send, [(2 * T, 3 * T)]);
        let has = |tile: u32| tile == 2;
        let p = plan(&[(2 * T, 3 * T)], 4 * T, false, false, &has, &|_, _| true, &keep);
        assert!(p.back.is_empty() && p.give.is_empty());
        assert_eq!(p.send, [(2 * T, 3 * T)]);
    }

    #[test]
    fn a_tile_gets_memory_with_its_first_bytes_that_are_not_zero_and_goes_up_whole() {
        let p = run(&[(2 * T + 100, 2 * T + 200)], 4 * T, false, &[], &[]);
        assert_eq!(p.give, [2]);
        assert!(p.back.is_empty());
        assert_eq!(p.zero, [(2 * T, 2 * T + 100), (2 * T + 200, 3 * T)]);
        assert_eq!(p.send, [(2 * T, 3 * T)]);
    }

    #[test]
    fn zeros_for_a_tile_without_memory_are_not_sent() {
        let p = run(&[(T, 3 * T)], 4 * T, false, &[], &[(0, 4 * T)]);
        assert_eq!(p, Plan::default());
        let p = run(&[(T, 3 * T)], 4 * T, false, &[], &[(2 * T, 3 * T)]);
        assert_eq!(p.give, [1]);
        assert_eq!(p.send, [(T, 2 * T)]);
        assert!(p.zero.is_empty());
    }

    #[test]
    fn a_tile_with_memory_takes_what_comes_and_goes_back_when_all_of_it_is_zeros() {
        let p = run(&[(T + 8, T + 16)], 4 * T, false, &[1], &[(0, 4 * T)]);
        assert_eq!((p.give.len(), p.back.len()), (0, 0));
        assert_eq!(p.send, [(T + 8, T + 16)]);
        let p = run(&[(T, 2 * T)], 4 * T, false, &[1], &[(T, 2 * T)]);
        assert_eq!(p.back, [1]);
        assert!(p.send.is_empty() && p.give.is_empty());
        let p = run(&[(T, 2 * T)], 4 * T, false, &[1], &[]);
        assert_eq!(p.send, [(T, 2 * T)]);
        assert!(p.back.is_empty());
    }

    #[test]
    fn ranges_over_several_tiles_are_cut_by_tile_and_joined_again() {
        let ranges = [(T / 2, 3 * T + T / 2), (3 * T + T / 2 + 64, 3 * T + T / 2 + 128)];
        let p = run(&ranges, 4 * T, false, &[1], &[(2 * T, 3 * T)]);
        assert_eq!(p.give, [0, 3]);
        assert_eq!(p.zero, [(0, T / 2), (3 * T + T / 2, 3 * T + T / 2 + 64), (3 * T + T / 2 + 128, 4 * T)]);
        assert_eq!(p.send, [(0, 2 * T), (3 * T, 4 * T)]);
    }

    #[test]
    fn a_window_shaders_write_gets_every_tile_and_gives_none_back() {
        let p = run(&[(T, 2 * T)], 3 * T + 4096, true, &[1], &[(0, 4 * T)]);
        assert_eq!(p.give, [0, 2, 3]);
        assert!(p.back.is_empty());
        assert_eq!(p.zero, [(0, T), (2 * T, 3 * T), (3 * T, 3 * T + 4096)]);
        assert_eq!(p.send, [(0, 3 * T + 4096)]);
        let p = run(&[], 2 * T, true, &[0], &[]);
        assert_eq!(p.give, [1]);
        assert_eq!(p.send, [(T, 2 * T)]);
    }

    #[test]
    fn far_ranges_do_not_walk_the_tiles_between() {
        let p = run(&[(8, 16), (60 * T + 8, 60 * T + 16)], 64 * T, false, &[], &[]);
        assert_eq!(p.give, [0, 60]);
        assert_eq!(p.send, [(0, T), (60 * T, 61 * T)]);
    }

    #[test]
    fn two_ranges_in_one_tile_with_memory_go_up_as_they_are() {
        // (Ported plan: a range ending inside a tile and the next starting in
        // the same tile must not skip back to an earlier tile.)
        let p = run(&[(T + 8, T + 16), (T + 64, T + 72), (2 * T + 8, 2 * T + 16)], 4 * T, false, &[1, 2], &[]);
        assert!(p.give.is_empty() && p.back.is_empty());
        assert_eq!(p.send, [(T + 8, T + 16), (T + 64, T + 72), (2 * T + 8, 2 * T + 16)]);
    }

    /// The card's view of a window after a plan is applied: for every byte,
    /// what the window holds is what the card reads (exactness), with the
    /// window's bytes before and after a refresh simulated on a CPU model.
    #[test]
    fn the_card_reads_what_the_window_holds_after_every_send() {
        let bytes = 8 * T + 4096;
        let tiles = bytes.div_ceil(T);
        // The window (what a refresh put in the CPU's side) and the card:
        // per tile, memory or not, and the bytes of the memory.
        let mut window = vec![0u8; bytes];
        let mut card: Vec<Option<Vec<u8>>> = vec![None; tiles];
        let mut seed = 0x1234_5678u32;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for round in 0..800 {
            // Tiles of zeros keep memory in half the rounds
            // (`VICTORY_WINDOWS_SPARSE_KEEP_ZERO`), and some go back for room
            // as [`super::make_room`] does: only tiles the card holds zeros in.
            let keep_zero = round % 2 == 1;
            if round % 7 == 3 {
                for tile in card.iter_mut() {
                    if tile.as_ref().is_some_and(|t| t.iter().all(|&x| x == 0)) {
                        *tile = None;
                    }
                }
            }
            // A refresh: some ranges change, to bytes or to zeros.
            let mut ranges: Vec<(usize, usize)> = Vec::new();
            for _ in 0..(next() % 4 + 1) {
                let a = next() as usize % bytes;
                let len = match next() % 3 {
                    0 => T,
                    1 => next() as usize % 256 + 1,
                    _ => next() as usize % (3 * T) + 1,
                };
                let a = if next() % 4 == 0 { a / T * T } else { a };
                let b = (a + len).min(bytes);
                let zero = next() % 2 == 0;
                for x in &mut window[a..b] {
                    *x = if zero { 0 } else { (next() % 255 + 1) as u8 };
                }
                ranges.push((a, b));
            }
            ranges.sort_unstable();
            let mut joined: Vec<(usize, usize)> = Vec::new();
            for r in ranges {
                match joined.last_mut() {
                    Some(last) if r.0 <= last.1 => last.1 = last.1.max(r.1),
                    _ => joined.push(r),
                }
            }
            let keep_tile = if round % 50 == 49 { Some(next() as usize % tiles) } else { None };
            let has = |t: u32| card[t as usize].is_some();
            let zeros = |a: usize, b: usize| window[a..b].iter().all(|&x| x == 0);
            let keep = |t: u32| keep_tile == Some(t as usize);
            let p = plan(&joined, bytes, keep_tile.is_some(), keep_zero, &has, &zeros, &keep);
            for &t in &p.back {
                card[t as usize] = None;
            }
            for &t in &p.give {
                // New memory holds what its last owner left.
                card[t as usize] = Some(vec![0xAB; T]);
            }
            for &(a, b) in &p.zero {
                assert!(window[a..b].iter().all(|&x| x == 0), "beside the pieces the window held zeros");
            }
            for &(a, b) in &p.send {
                for x in a..b {
                    let tile = card[x / T].as_mut().expect("what goes up goes to a tile with memory");
                    tile[x % T] = window[x];
                }
            }
            for x in 0..bytes {
                let seen = card[x / T].as_ref().map_or(0, |t| t[x % T]);
                assert_eq!(seen, window[x], "round {round}, byte {x}");
            }
        }
    }

    #[test]
    fn sources_read_from_title_memory_make_whole_tiles_of_zeros_and_pieces() {
        // Two ranges noted: one in tile 0 (which gets memory), one in tile 1
        // (which has it). Read one after the other.
        let ranges = [(100, 200), (T + 10, T + 20)];
        let places = [0usize, 100];
        let read: Vec<u8> = (0..110).map(|i| i as u8 + 1).collect();
        let p = run(&ranges, 2 * T, false, &[1], &[]);
        assert_eq!(p.give, [0]);
        assert_eq!(p.parts, [(0, T), (T + 10, T + 20)]);
        let mut images = Vec::new();
        let none = |_: usize, _: &mut [u8]| panic!("every range was read");
        let (out, from) = sources_of(&p.parts, &p.give, &ranges, &places, &read, &mut images, &none);
        assert_eq!(out, [(0, T), (T + 10, T + 20)]);
        assert_eq!(from, [(0, Kind::Image), (100, Kind::Read)]);
        assert_eq!(images.len(), T);
        assert!(images[..100].iter().all(|&b| b == 0));
        assert_eq!(&images[100..200], &read[..100]);
        assert!(images[200..].iter().all(|&b| b == 0));
        // Parts that touch, read one after the other, go up as one.
        let ranges = [(T + 10, T + 20), (T + 20, T + 30)];
        let places = [0usize, 10];
        let (out, from) = sources_of(&ranges, &[], &ranges, &places, &read, &mut images, &none);
        assert_eq!(out, [(T + 10, T + 30)]);
        assert_eq!(from, [(0, Kind::Read)]);
    }

    #[test]
    fn a_tile_of_zeros_keeps_its_memory_when_asked_and_the_zeros_go_up() {
        let has = |tile: u32| tile == 1;
        let p = plan(&[(T, 2 * T)], 4 * T, false, true, &has, &|_, _| true, &|_| false);
        assert!(p.back.is_empty() && p.give.is_empty());
        assert_eq!(p.zeroed, [1]);
        assert_eq!(p.send, [(T, 2 * T)]);
        // A tile shaders may write is never one of zeros.
        let p = plan(&[(T, 2 * T)], 4 * T, false, true, &has, &|_, _| true, &|t| t == 1);
        assert!(p.zeroed.is_empty() && p.back.is_empty());
        assert_eq!(p.send, [(T, 2 * T)]);
        // Without it, back as before.
        let p = plan(&[(T, 2 * T)], 4 * T, false, false, &has, &|_, _| true, &|_| false);
        assert_eq!(p.back, [1]);
        assert!(p.send.is_empty() && p.zeroed.is_empty());
    }

    #[test]
    fn mapping_runs_join_tiles_next_to_each_other_in_both() {
        assert_eq!(runs_of(&[]), []);
        assert_eq!(runs_of(&[(3, 10), (4, 11), (5, 12), (7, 13), (8, 14), (9, 20)]), [(3, 10, 3), (7, 13, 2), (9, 20, 1)]);
        assert_eq!(runs_of(&[(1, 1), (2, 2), (4, 4)]), [(1, 1, 2), (4, 4, 1)]);
    }

    #[test]
    fn the_budget_switch_reads_auto_off_and_megabytes() {
        assert_eq!(budget_of(None), Budget::Auto);
        assert_eq!(budget_of(Some("auto")), Budget::Auto);
        assert_eq!(budget_of(Some("0")), Budget::Off);
        assert_eq!(budget_of(Some(" 2048 ")), Budget::Cap(2048 << 20));
        assert_eq!(budget_of(Some("x")), Budget::Auto);
    }

    #[test]
    fn ranges_not_read_go_up_out_of_title_memory_and_images_fetch_them() {
        // Range 0 read, range 1 not (title memory), range 2 not, in a tile
        // that gets memory: its image fetches it.
        let ranges = [(100, 200), (T + 10, T + 20), (2 * T + 8, 2 * T + 16)];
        let places = [0usize, UNREAD, UNREAD];
        let read: Vec<u8> = (0..100).map(|i| i as u8 + 1).collect();
        let parts = [(100, 200), (T + 10, T + 20), (2 * T, 3 * T)];
        let mut images = Vec::new();
        let fetch = |offset: usize, into: &mut [u8]| {
            assert_eq!((offset, into.len()), (2 * T + 8, 8));
            into.fill(7);
        };
        let (out, from) = sources_of(&parts, &[2], &ranges, &places, &read, &mut images, &fetch);
        assert_eq!(out, [(100, 200), (T + 10, T + 20), (2 * T, 3 * T)]);
        assert_eq!(from, [(0, Kind::Read), (T + 10, Kind::Title), (0, Kind::Image)]);
        assert!(images[..8].iter().all(|&b| b == 0) && images[8..16].iter().all(|&b| b == 7) && images[16..].iter().all(|&b| b == 0));
        // Pieces of one range not read, cut at a tile, go up as one again.
        let ranges = [(T - 8, T + 8)];
        let (out, from) = sources_of(&[(T - 8, T), (T, T + 8)], &[], &ranges, &[UNREAD], &read, &mut images, &fetch);
        assert_eq!(out, [(T - 8, T + 8)]);
        assert_eq!(from, [(T - 8, Kind::Title)]);
    }
}
