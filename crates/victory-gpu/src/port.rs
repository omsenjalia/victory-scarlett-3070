//! Renderer port #1: the title's 32-bit graphics heap as the card's own
//! memory (`VICTORY_PORT_CONSTANTS`, off by default).
//!
//! What the title does (game_scarlett_master.exe, the routine at image
//! +0x1e86440, reached at its start): one `XMemVirtualAlloc` of the five
//! sizes it is given together (kind 0x42000: a reservation of 64 KiB
//! pages, flags 7: graphics memory below 4 GiB, 185 MB at 0x34310000 in
//! every run so far), split into five placeholders (`VirtualFree` with
//! `MEM_PRESERVE_PLACEHOLDER`), each turned into graphics memory of its own
//! protection (`XMemVirtualAlloc`, kind 0x20406000, flags 0x27); then ONE
//! `XMemAllocatePhysicalPages` for all their pages and five
//! `XMemMapPhysicalPages`, in order, each from the next page of that one
//! array. `xmem` makes one section of all the pages, so the whole
//! reservation is one stretch of one section: views that follow one
//! another in memory and in the section alike. With `VICTORY_SECTION_PAGES`
//! (256 in every bench: 16 MiB sections) it makes a dozen sections of them
//! instead, and the reservation is a dozen views of a dozen sections that
//! follow one another in memory only: one view of ours per section's piece,
//! side by side, and one heap over all of them ([`open_views`]). (Until
//! 2026-11-29 nothing was ever opened: that was refused as "not one
//! stretch", and `xmem` also said every section was not eligible, its flag
//! the wrong way round.) The title's 174 MB buffer at
//! 0x34e10000 (where its ring of constants lies, and what the skinning
//! passes write through one view of all of it) is in it; it is never
//! tile-mapped (`CopyPageMappings` maps the GPU heap's pages, not these).
//!
//! What the layer did with it: a host copy in the card's memory, the title's
//! writes found and sent up (17 MB a frame in ~600 pieces), what shaders
//! wrote fetched back and merged, and every constant buffer read out of it
//! (~6,000 fills a frame) either waited for flights or done on the card
//! from the copy.
//!
//! What is done here instead: the stretch is mapped once more, at an
//! address of ours (a view of the same section: the same physical pages),
//! and opened as a host heap there (`OpenExistingHeapFromAddress1`); title
//! buffers and windows of title memory in it are buffers placed in that
//! heap ([`crate::shadow::Shadow`]'s in-place form): the card reads and
//! writes the title's bytes where the title wrote them. Nothing is tracked,
//! sent up, fetched back or compared for it, and no compare or hash pass
//! of ours ever runs over it (they are for copies in the card's memory:
//! one such pass over memory shared with the PC removed the device on
//! another tree). No tile mapping is ever made into this heap (that removes
//! the device).
//!
//! Why our own view: a heap opened from an address holds the pages it was
//! opened on: the title could not unmap, decommit or protect them while it
//! stands. Opened on our view, the title's own views stay free to change.
//! When the title maps other pages at such an address, what is in place
//! there is let go (`crate::inplace::title_memory_freeing`) and the region
//! forgotten; the view of ours stays (shortcut: it is never unmapped, a
//! few hundred MB of address space at most).
//!
//! What it assumes: the CPU steps of ours that read this memory at
//! submission (fills of constant buffers, the title's buffer copies done on
//! the CPU) read what the title's CPU wrote, not what a submission still in
//! the air writes there: in place nothing tells the flights' writes, so
//! nothing waits for them. The title's constants are its CPU's; how many
//! such steps there are is on the frame-rate line ([`log`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Graphics::Direct3D12::*;
use windows_sys::Win32::System::Memory as mem;

use crate::inplace::{NativePiece, PiecesRefused, Placed, cover, native_pieces};

const K64: u64 = 64 << 10;

/// The ported memory lies below this: the title's graphics memory for
/// 32-bit addresses, which only that heap is.
const LOW: u64 = 1 << 32;

/// The most bytes of one region: its pages are locked into the PC's memory
/// while the heap stands.
const MOST: u64 = 512 << 20;

/// `VICTORY_PORT_CONSTANTS`: `1` turns renderer port #1 on (title buffers
/// and windows of title memory in the title's 32-bit graphics memory, view
/// memory that is one stretch of a section, used in place); unset or
/// anything else: off, everything as before.
fn parse_mode(raw: Option<&str>) -> Option<bool> {
    match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
        Some("1" | "true" | "on") => Some(true),
        Some("0" | "false" | "off") => Some(false),
        _ => None,
    }
}

fn is_ampere_adapter_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.contains("rtx 30") || lower.contains("cmp ") || lower.contains("a100") || lower.contains("a40") || lower.contains("a6000") || lower.contains("a10") {
        return true;
    }
    if lower.contains("nvidia") {
        for token in ["ga102", "ga103", "ga104", "ga106", "ga107"] {
            if lower.contains(token) {
                return true;
            }
        }
    }
    false
}

/// Unset: off. (It was on for every card but Ampere when unset; it never
/// opened anything then, every stretch refused, so off keeps runs as they
/// were now that it does.) Ampere stays off unless asked for.
fn resolve_port_mode(raw: Option<&str>, adapter_name: Option<&str>) -> bool {
    match parse_mode(raw) {
        Some(explicit) => explicit,
        None => {
            let _ = adapter_name.is_some_and(is_ampere_adapter_name);
            false
        }
    }
}

pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // Read once, here: the switch of renderer port #1.
    *ON.get_or_init(|| {
        let raw = std::env::var("VICTORY_PORT_CONSTANTS").ok();
        let adapter_name = victory_shader::emit::host::hardware_adapter().map(|(_, name, _)| name);
        resolve_port_mode(raw.as_deref(), adapter_name.as_deref())
    })
}

/// A stretch of title memory opened as a heap through a view of ours.
struct Region {
    start: u64,
    end: u64,
    heap: ID3D12Heap,
    /// The heap's offset of `start`: 0 for a heap over views of ours, the
    /// section's offset for a heap that is a whole section.
    at_heap: u64,
}

// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for Region {}

static REGIONS: Mutex<Vec<Region>> = Mutex::new(Vec::new());

/// The lowest start and highest end of every region (both 0: none), for a
/// quick look on the paths that run thousands of times a frame.
static BOUNDS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Since the start: regions opened, their bytes; title buffers and windows
/// placed; refused because the memory is not one stretch of a section,
/// not committed, refused by the host; regions forgotten because the title
/// mapped other pages there. Then, since the last line: fills read out of
/// ported memory on the CPU, their bytes, buffer copies on the CPU that
/// touch it, their bytes.
static STATS: [AtomicU64; 13] = [const { AtomicU64::new(0) }; 13];

/// Since the start: regions opened over views of several sections (one view
/// of ours per section, side by side), their pieces; refused because a byte
/// is in no view of physical pages, because a section is not eligible (its
/// backing); the host refusing one heap over views of several sections, a
/// region of one section's piece opened instead after that; over [`MOST`].
/// Then (`VICTORY_PORT_SECTION`): committed sections opened as heaps, refused
/// as heaps, asks that spanned pieces no one heap holds.
static STATS2: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];

/// The host refused a heap over views of several sections once: not asked
/// again (each ask maps the views first).
static MULTI_REFUSED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether `[at, at + len)` may be ported: in the title's 32-bit graphics
/// memory.
pub(crate) fn wanted(at: u64, len: u64) -> bool {
    on() && at.checked_add(len).is_some_and(|end| end <= LOW && len > 0)
}

/// Title memory `[start, start + len)` in place, if [`wanted`] and the
/// memory is one stretch of a section: a buffer placed in the region's
/// heap. `None` leaves the caller to do what it did before.
pub(crate) fn place_for(start: u64, len: u64, window: bool) -> Option<Placed> {
    if !wanted(start, len) {
        return None;
    }
    let host = crate::host::host()?;
    match place_in(&host.device, start, len) {
        Ok(placed) => {
            crate::inplace::counted(window, len);
            let n = STATS[2].fetch_add(1, Ordering::Relaxed) + 1;
            if n <= 32 || n.is_power_of_two() {
                tracing::info!(
                    start = format_args!("{start:#x}"),
                    len,
                    window,
                    "renderer port 1: title memory in place, read and written by the card where the title has it"
                );
            }
            Some(placed)
        }
        Err((at, why)) => {
            let n = STATS[at].fetch_add(1, Ordering::Relaxed) + 1;
            if n <= 8 || n.is_power_of_two() {
                tracing::warn!(start = format_args!("{start:#x}"), len, window, why, "renderer port 1: title memory not in place, a copy as before");
            }
            None
        }
    }
}

/// [`place_for`]'s work: the region holding the pages of `[start, start +
/// len)`, opened if none does, and a buffer placed in it. `Err` with the
/// statistic to count and why.
pub(crate) fn place_in(device: &ID3D12Device, start: u64, len: u64) -> Result<Placed, (usize, String)> {
    let at = start & !(K64 - 1);
    let end = (start + len.max(1)).next_multiple_of(K64);
    let mut regions = REGIONS.lock().unwrap_or_else(|e| e.into_inner());
    let i = match regions.iter().position(|r| r.start <= at && end <= r.end) {
        Some(i) => i,
        None => {
            let made = open_region(device, at, end)?;
            for r in &made {
                STATS[0].fetch_add(1, Ordering::Relaxed);
                STATS[1].fetch_add(r.end - r.start, Ordering::Relaxed);
            }
            regions.extend(made);
            bounds(&regions);
            regions.iter().position(|r| r.start <= at && end <= r.end).ok_or_else(|| {
                (3, "spans pieces of the title's memory that no one heap holds".to_owned())
            })?
        }
    };
    let region = &regions[i];
    let buffer = crate::inplace::place(device, &region.heap, region.at_heap + (at - region.start), end - at).map_err(|e| (6, format!("no buffer placed in the region: {e}")))?;
    // SAFETY: a live buffer.
    let gpu = unsafe { buffer.GetGPUVirtualAddress() } + (start - at);
    Ok(Placed { buffer, heap: region.heap.clone(), gpu, bias: start - at })
}

/// Opens the views around `[at, end)` (64 KiB aligned) below 4 GiB as a
/// heap through views of ours of the same pages: one view if they are one
/// run of one section, else one view per section's piece, side by side in a
/// reservation of ours, and one heap over all of them
/// (`OpenExistingHeapFromAddress1` of the whole). If the host refuses that,
/// the piece of one section that holds `[at, end)` alone.
fn open_region(device: &ID3D12Device, at: u64, end: u64) -> Result<Vec<Region>, (usize, String)> {
    let pieces = match native_pieces(at as usize, (end - at) as usize, Some((0, LOW as usize))) {
        Ok(pieces) => pieces,
        Err(why) => {
            STATS2[if why == PiecesRefused::NotViews { 2 } else { 3 }].fetch_add(1, Ordering::Relaxed);
            return Err((3, format!("not views of eligible sections: {why:?} ({:?})", cover(at as usize, (end - at) as usize))));
        }
    };
    say_pieces(at, end, &pieces);
    // (`VICTORY_PORT_SECTION=1`) Committed sections: the heap is the section
    // itself (`OpenExistingHeapFromFileMapping`), no view of ours. One heap
    // per section, a region per piece of it, each at its offset in the heap.
    if pieces.iter().any(|p| p.committed) {
        return section_regions(device, &pieces, at, end);
    }
    let pieces = fit(pieces, at, end).inspect_err(|_| {
        STATS2[6].fetch_add(1, Ordering::Relaxed);
    })?;
    let several = pieces.len() > 1;
    if several && !MULTI_REFUSED.load(Ordering::Relaxed) {
        match open_views(device, &pieces) {
            Ok((heap, views)) => {
                STATS2[0].fetch_add(1, Ordering::Relaxed);
                STATS2[1].fetch_add(pieces.len() as u64, Ordering::Relaxed);
                let (first, bytes) = (pieces[0].first as u64, views.bytes() as u64);
                said_opened(first, bytes, pieces.len(), &views);
                // shortcut: the views stay mapped for good (the heap holds
                // their pages while anything names it).
                std::mem::forget(views);
                return Ok(vec![Region { start: first, end: first + bytes, heap, at_heap: 0 }]);
            }
            Err((5, why)) => {
                MULTI_REFUSED.store(true, Ordering::Relaxed);
                STATS2[4].fetch_add(1, Ordering::Relaxed);
                tracing::warn!(pieces = pieces.len(), why, "renderer port 1: the host refused one heap over views of several sections; one section's piece at a time from now on");
            }
            Err(other) => return Err(other),
        }
    }
    // The piece that holds `[at, end)`, alone.
    let Some(one) = pieces.into_iter().find(|p| p.first as u64 <= at && end <= (p.first + p.bytes) as u64) else {
        return Err((3, "spans several sections, and the host refuses one heap over views of several".to_owned()));
    };
    if several {
        STATS2[5].fetch_add(1, Ordering::Relaxed);
    }
    let (heap, views) = open_views(device, std::slice::from_ref(&one))?;
    said_opened(one.first as u64, one.bytes as u64, 1, &views);
    // shortcut: as above.
    std::mem::forget(views);
    Ok(vec![Region { start: one.first as u64, end: (one.first + one.bytes) as u64, heap, at_heap: 0 }])
}

/// The pieces around a refused or first ask, once each for the first few:
/// which sections and offsets the title's views of its graphics heap show
/// (bench port1: 13 pieces with 16 MiB sections, port1-whole: 2 with whole
/// sections, and why one piece held no ask was not known).
fn say_pieces(at: u64, end: u64, pieces: &[NativePiece]) {
    static SAID: AtomicU64 = AtomicU64::new(0);
    if SAID.fetch_add(1, Ordering::Relaxed) >= 4 {
        return;
    }
    let list: Vec<String> = pieces
        .iter()
        .map(|p| format!("{:#x}+{:#x} section {:#x} at {:#x}{}", p.first, p.bytes, p.id, p.offset, if p.committed { " committed" } else { "" }))
        .collect();
    tracing::info!(ask = format_args!("{at:#x}..{end:#x}"), pieces = pieces.len(), "renderer port 1: the views around an ask: {}", list.join(", "));
}

/// (`VICTORY_PORT_SECTION=1`) A heap that is each committed section of
/// `pieces` (opened once per section), and a region per piece of those, at
/// its offset in its section's heap. Pieces of reserved sections are left
/// out. `Err` if none was opened.
///
/// The heap holds the section, not any view: the title may unmap, protect
/// or remap its views while it stands (`inplace.rs`, measured), and nothing
/// of its pages is locked.
fn section_regions(device: &ID3D12Device, pieces: &[NativePiece], at: u64, end: u64) -> Result<Vec<Region>, (usize, String)> {
    let mut heaps: Vec<(usize, ID3D12Heap)> = Vec::new();
    let mut regions = Vec::new();
    for p in pieces.iter().filter(|p| p.committed) {
        let heap = match heaps.iter().find(|h| h.0 == p.id) {
            Some(h) => h.1.clone(),
            None => match crate::inplace::open(device, crate::inplace::From::Section(p.section as usize)) {
                Ok(heap) => {
                    STATS2[7].fetch_add(1, Ordering::Relaxed);
                    say_heap(&heap, p.id);
                    heaps.push((p.id, heap.clone()));
                    heap
                }
                Err(e) => {
                    STATS2[8].fetch_add(1, Ordering::Relaxed);
                    tracing::warn!(section = format_args!("{:#x}", p.id), error = %e, "renderer port 1: the host refused a committed section as a heap");
                    continue;
                }
            },
        };
        regions.push(Region { start: p.first as u64, end: (p.first + p.bytes) as u64, heap, at_heap: p.offset });
    }
    if regions.is_empty() {
        return Err((5, "refused by the host: no committed section opened".to_owned()));
    }
    if !regions.iter().any(|r| r.start <= at && end <= r.end) {
        STATS2[9].fetch_add(1, Ordering::Relaxed);
    }
    tracing::info!(
        ask = format_args!("{at:#x}..{end:#x}"),
        sections = heaps.len(),
        regions = regions.len(),
        "renderer port 1: committed sections of the title's graphics memory opened as host heaps (the section itself, no view)"
    );
    Ok(regions)
}

fn said_opened(first: u64, bytes: u64, pieces: usize, views: &OurViews) {
    tracing::info!(
        start = format_args!("{first:#x}"),
        bytes,
        pieces,
        view = format_args!("{:#x}", views.base()),
        "renderer port 1: title graphics memory opened as a host heap through views of ours"
    );
}

/// What the host made of a heap opened on title memory: its kind, pages,
/// pool and flags. Shader atomics on a buffer in it are only defined with
/// `D3D12_HEAP_FLAG_ALLOW_SHADER_ATOMICS` (0x400) on a shared heap; the
/// title's passes over its 32-bit heap may use them (bench port1d: the card
/// hung once the 174 MB buffer was in place).
fn say_heap(heap: &ID3D12Heap, section: usize) {
    // SAFETY: a plain query of a live heap.
    let desc = unsafe { heap.GetDesc() };
    tracing::info!(
        section = format_args!("{section:#x}"),
        bytes = desc.SizeInBytes,
        kind = desc.Properties.Type.0,
        cpu_pages = desc.Properties.CPUPageProperty.0,
        pool = desc.Properties.MemoryPoolPreference.0,
        flags = format_args!("{:#x}", desc.Flags.0),
        shader_atomics = desc.Flags.0 & D3D12_HEAP_FLAG_ALLOW_SHADER_ATOMICS.0 != 0,
        "renderer port 1: the heap the host made of a committed section (0x1 shared, 0x20 cross-adapter, 0x400 shader atomics)"
    );
}

/// `pieces` kept to [`MOST`] bytes: all of them if they are no more, else
/// only what `[at, end)` needs of them.
fn fit(pieces: Vec<NativePiece>, at: u64, end: u64) -> Result<Vec<NativePiece>, (usize, String)> {
    let total: u64 = pieces.iter().map(|p| p.bytes as u64).sum();
    if total <= MOST {
        return Ok(pieces);
    }
    if end - at > MOST {
        return Err((3, format!("{:#x} bytes, over the most of a region", end - at)));
    }
    let mut kept = Vec::new();
    for mut p in pieces {
        let (from, to) = ((p.first as u64).max(at), ((p.first + p.bytes) as u64).min(end));
        if from >= to {
            continue;
        }
        p.offset += from - p.first as u64;
        (p.first, p.bytes) = (from as usize, (to - from) as usize);
        kept.push(p);
    }
    Ok(kept)
}

/// Views of ours of title pages, side by side, while a heap opened on them
/// may stand: each part's address, bytes, and whether it is a view (else a
/// placeholder of ours). Unmapped and given back when dropped, which may
/// only happen once no heap opened on them stands (Windows refuses to unmap
/// a view a heap holds).
pub(crate) struct OurViews {
    parts: Vec<(usize, usize, bool)>,
}

// SAFETY: addresses of our own views; nothing is shared through them.
unsafe impl Send for OurViews {}

impl OurViews {
    fn base(&self) -> usize {
        self.parts.first().map_or(0, |p| p.0)
    }

    fn bytes(&self) -> usize {
        self.parts.iter().map(|p| p.1).sum()
    }
}

impl Drop for OurViews {
    fn drop(&mut self) {
        // SAFETY: a process pseudo-handle needs no closing.
        let process = unsafe { windows_sys::Win32::System::Threading::GetCurrentProcess() };
        for &(at, _, view) in &self.parts {
            // SAFETY: our own views and placeholders; nothing opened on them
            // stands (see the type).
            unsafe {
                if view {
                    mem::UnmapViewOfFile2(process, mem::MEMORY_MAPPED_VIEW_ADDRESS { Value: at as *mut _ }, 0);
                } else {
                    mem::VirtualFree(at as *mut _, 0, mem::MEM_RELEASE);
                }
            }
        }
    }
}

/// Views of ours of `pieces`, side by side (one plain view if there is one
/// piece), checked committed, and a heap opened over all of them. `Err`
/// with the statistic to count ([`STATS`]: 4 not committed, 5 refused by
/// the host or no view) and why; nothing of ours is left mapped then.
pub(crate) fn open_views(device: &ID3D12Device, pieces: &[NativePiece]) -> Result<(ID3D12Heap, OurViews), (usize, String)> {
    let total: usize = pieces.iter().map(|p| p.bytes).sum();
    if pieces.is_empty() || total == 0 {
        return Err((3, "nothing to open".to_owned()));
    }
    // SAFETY: a process pseudo-handle needs no closing.
    let process = unsafe { windows_sys::Win32::System::Threading::GetCurrentProcess() };
    let mut views = OurViews { parts: Vec::with_capacity(pieces.len()) };
    if let [p] = pieces {
        // SAFETY: the section of views the title has (the handle is our
        // duplicate); the range is inside it.
        let view = unsafe { mem::MapViewOfFile(p.section, mem::FILE_MAP_WRITE, (p.offset >> 32) as u32, p.offset as u32, p.bytes) }.Value as usize;
        if view == 0 {
            return Err((5, format!("no view of the stretch: {}", std::io::Error::last_os_error())));
        }
        views.parts.push((view, p.bytes, true));
    } else {
        // SAFETY: a reservation of our own, split and replaced below.
        let base = unsafe {
            mem::VirtualAlloc2(process, std::ptr::null(), total, mem::MEM_RESERVE | mem::MEM_RESERVE_PLACEHOLDER, mem::PAGE_NOACCESS, std::ptr::null_mut(), 0)
        } as usize;
        if base == 0 {
            return Err((5, format!("no room for views of ours: {}", std::io::Error::last_os_error())));
        }
        views.parts.push((base, total, false));
        // One placeholder per piece.
        let mut at = base;
        for p in &pieces[..pieces.len() - 1] {
            // SAFETY: the last part is our placeholder from `at` on.
            if unsafe { mem::VirtualFree(at as *mut _, p.bytes, mem::MEM_RELEASE | mem::MEM_PRESERVE_PLACEHOLDER) } == 0 {
                return Err((5, format!("placeholder not split: {}", std::io::Error::last_os_error())));
            }
            let rest = views.parts.pop().map_or(0, |part| part.1);
            views.parts.push((at, p.bytes, false));
            views.parts.push((at + p.bytes, rest - p.bytes, false));
            at += p.bytes;
        }
        for (i, p) in pieces.iter().enumerate() {
            let place = views.parts[i].0;
            // SAFETY: our placeholder of exactly the piece's bytes, a view
            // of the title's section put in its place.
            let view = unsafe {
                mem::MapViewOfFile3(p.section, process, place as *const _, p.offset, p.bytes, mem::MEM_REPLACE_PLACEHOLDER, mem::PAGE_READWRITE, std::ptr::null_mut(), 0)
            }
            .Value as usize;
            if view != place {
                return Err((5, format!("no view of a piece: {}", std::io::Error::last_os_error())));
            }
            views.parts[i].2 = true;
        }
    }
    if !views.parts.iter().all(|&(at, bytes, _)| committed(at, bytes)) {
        return Err((4, "pages of the stretch are not committed".to_owned()));
    }
    match crate::inplace::open(device, crate::inplace::From::Part(views.base(), total)) {
        Ok(heap) => Ok((heap, views)),
        Err(e) => Err((5, format!("refused by the host: {e}"))),
    }
}

/// (`VICTORY_INPLACE_BUFFERS`, [`crate::inbuf`]) Title memory `[start,
/// start + len)` anywhere (not only below 4 GiB) in place: views of ours of
/// exactly its 64 KiB pages (one per section's piece), a heap over them and
/// a buffer placed over all of it. The views stay while the heap does
/// ([`reap`] gives them back once nothing but the list here holds it).
/// `Err` with why ([`crate::inbuf::Refused`]).
pub(crate) fn place_general(device: &ID3D12Device, start: u64, len: u64) -> Result<Placed, (crate::inbuf::Refused, String)> {
    use crate::inbuf::Refused;
    let at = start & !(K64 - 1);
    let end = (start + len.max(1)).next_multiple_of(K64);
    if end - at > MOST {
        return Err((Refused::TooBig, format!("{:#x} bytes", end - at)));
    }
    let pieces = native_pieces(at as usize, (end - at) as usize, None).map_err(|why| {
        (if why == PiecesRefused::NotViews { Refused::NotViews } else { Refused::Backing }, format!("{why:?}"))
    })?;
    if pieces.len() > 1 && MULTI_REFUSED.load(Ordering::Relaxed) {
        return Err((Refused::Several, "the host refuses one heap over views of several sections".to_owned()));
    }
    let (heap, views) = open_views(device, &pieces).map_err(|(stat, why)| {
        if stat == 5 && pieces.len() > 1 {
            MULTI_REFUSED.store(true, Ordering::Relaxed);
            STATS2[4].fetch_add(1, Ordering::Relaxed);
            (Refused::Several, why)
        } else if stat == 4 {
            (Refused::NotCommitted, why)
        } else {
            (Refused::Host, why)
        }
    })?;
    let buffer = crate::inplace::place(device, &heap, 0, end - at).map_err(|e| (Refused::Host, format!("no buffer placed: {e}")))?;
    // SAFETY: a live buffer.
    let gpu = unsafe { buffer.GetGPUVirtualAddress() } + (start - at);
    GENERAL.lock().unwrap_or_else(|e| e.into_inner()).push(General(heap.clone(), views));
    Ok(Placed { buffer, heap, gpu, bias: start - at })
}

/// One of [`place_general`]'s heaps and the views of ours under it (the
/// heap drops first; the views are only held, for their drop).
#[allow(dead_code)]
struct General(ID3D12Heap, OurViews);

// SAFETY: D3D12 heaps are free-threaded; the views are addresses of ours.
unsafe impl Send for General {}

/// [`place_general`]'s heaps and the views of ours under them.
static GENERAL: Mutex<Vec<General>> = Mutex::new(Vec::new());

/// Heaps of [`place_general`] nothing else holds any more go, then their
/// views (once a second, from the sweep). Returns how many stay.
pub(crate) fn reap() -> usize {
    let mut general = GENERAL.lock().unwrap_or_else(|e| e.into_inner());
    general.retain(|g| crate::host::references(&g.0) > 1);
    general.len()
}

/// Whether every page of `[at, at + len)` is committed.
fn committed(at: usize, len: usize) -> bool {
    let mut here = at;
    while here < at + len {
        // SAFETY: plain data filled in by the query.
        let mut info: mem::MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a valid out pointer of the right size.
        if unsafe { mem::VirtualQuery(here as *const _, &mut info, size_of_val(&info)) } == 0 || info.State != mem::MEM_COMMIT {
            return false;
        }
        here = (info.BaseAddress as usize).saturating_add(info.RegionSize);
    }
    true
}

fn bounds(regions: &[Region]) {
    let lo = regions.iter().map(|r| r.start).min().unwrap_or(0);
    let hi = regions.iter().map(|r| r.end).max().unwrap_or(0);
    BOUNDS[0].store(lo, Ordering::Relaxed);
    BOUNDS[1].store(hi, Ordering::Relaxed);
}

/// The title maps other pages at `[at, at + len)`: the regions over it are
/// forgotten (what is placed in them is let go by the caller).
pub(crate) fn forget(at: usize, len: usize) {
    let (at, end) = (at as u64, (at as u64).saturating_add(len as u64));
    if BOUNDS[1].load(Ordering::Relaxed) <= at || BOUNDS[0].load(Ordering::Relaxed) >= end {
        return;
    }
    let mut regions = REGIONS.lock().unwrap_or_else(|e| e.into_inner());
    let before = regions.len();
    regions.retain(|r| r.end <= at || r.start >= end);
    STATS[7].fetch_add((before - regions.len()) as u64, Ordering::Relaxed);
    bounds(&regions);
}

/// Whether any region is ported at all (a quick look).
pub(crate) fn holds_any() -> bool {
    BOUNDS[1].load(Ordering::Relaxed) != 0
}

/// Whether `[at, at + len)` touches ported memory (a quick look).
fn touches(at: usize, len: usize) -> bool {
    let hi = BOUNDS[1].load(Ordering::Relaxed);
    hi != 0 && (at as u64) < hi && (at as u64).saturating_add(len as u64) > BOUNDS[0].load(Ordering::Relaxed)
}

/// A fill of upload memory read `len` bytes at `src` on the CPU.
pub(crate) fn filled(src: usize, len: usize) {
    if touches(src, len) {
        STATS[9].fetch_add(1, Ordering::Relaxed);
        STATS[10].fetch_add(len as u64, Ordering::Relaxed);
    }
}

/// A title buffer copy was done on the CPU.
pub(crate) fn copied(dst: usize, src: usize, len: usize) {
    if touches(dst, len) || touches(src, len) {
        STATS[11].fetch_add(1, Ordering::Relaxed);
        STATS[12].fetch_add(len as u64, Ordering::Relaxed);
    }
}

/// For the frame-rate line: what is in place, and what of ours read or
/// wrote it on the CPU per frame.
pub(crate) fn log(frames: f64) {
    census_log(frames);
    upload_log(frames);
    if !on() {
        return;
    }
    let s: Vec<u64> = STATS.iter().map(|s| s.load(Ordering::Relaxed)).collect();
    let t: Vec<u64> = STATS2.iter().map(|s| s.load(Ordering::Relaxed)).collect();
    let per: Vec<f64> = STATS[9..].iter().map(|s| s.swap(0, Ordering::Relaxed) as f64 / frames).collect();
    tracing::info!(
        "renderer port 1, sections: {} regions over views of several sections ({} pieces, one view of ours each); refused since the start: {} not views of          physical pages, {} a section not eligible (backing), {} the host refused one heap over several views ({} one section's piece opened instead), {} over          the most of a region; committed sections opened as heaps (VICTORY_PORT_SECTION) {}, refused {}, asks over pieces no one heap holds {}; general regions \
         alive (VICTORY_INPLACE_BUFFERS) {}",
        t[0],
        t[1],
        t[2],
        t[3],
        t[4],
        t[5],
        t[6],
        t[7],
        t[8],
        t[9],
        GENERAL.lock().unwrap_or_else(|e| e.into_inner()).len(),
    );
    tracing::info!(
        "renderer port 1 (VICTORY_PORT_CONSTANTS=1): {} regions of the title's graphics memory in place ({} MB), {} title buffers and windows placed in them \
         (no host copy, nothing sent up or fetched back for them); per frame on the CPU: {:.0} fills read out of them ({:.1} KB), {:.1} buffer copies \
         touching them ({:.1} KB); since the start refused: {} not one stretch of a section, {} not committed, {} by the host, {} no buffer; {} regions \
         forgotten (other pages mapped there)",
        s[0],
        s[1] >> 20,
        s[2],
        per[0],
        per[1] / 1024.0,
        per[2],
        per[3] / 1024.0,
        s[3],
        s[4],
        s[5],
        s[6],
        s[7],
    );
}

/// `VICTORY_PORT_UPLOAD=verify` (off by default): what the per-submission
/// update of the title's 32-bit heap's card copy costs, split by what a
/// copy-queue upload straight from the title's pages could take over.
///
/// The plan it measures (`=1`, not built yet): the heap's pages are a
/// committed section the card can open as a heap (`VICTORY_PORT_SECTION`);
/// a buffer placed over it is a copy source. For 64 KiB blocks shaders never
/// wrote (166 of its 185 MB, census port1f), each submission's refreshed
/// ranges go from that buffer to the card copy on the card (coalesced copies
/// before the lists, the lists waiting on the card), and the CPU neither
/// copies them nor keeps the copy's CPU side for them. Blocks shaders write
/// keep today's path (their CPU side is what copy-back compares against).
/// What `=1` needs first, and why it is not built: every reader of a card
/// copy's CPU side must then go to title memory for those blocks (fills
/// forwarded from copies, the card steps' plan, merges, checks), and the
/// change detection (page guards) stays unless whole asked ranges are sent.
///
/// Per line: the heap copy's refreshes, their CPU ms and MB copied, and of
/// them those wholly in blocks shaders never landed in (what `=1` takes off
/// the submitting thread), with their asked MB (what a copy of whole asked
/// ranges, with no change detection at all, would send); landings in blocks
/// that had been shader-free (they become shader-written).
pub(crate) fn upload_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("VICTORY_PORT_UPLOAD").is_ok_and(|v| matches!(v.trim(), "verify" | "1")))
}

/// 64 KiB blocks below 4 GiB shaders' writes ever landed in.
static UPLOAD_LANDED: std::sync::RwLock<std::collections::BTreeSet<u64>> = std::sync::RwLock::new(std::collections::BTreeSet::new());

/// Since the line: refreshes, ns, bytes copied, bytes asked; then the same
/// for those wholly in blocks shaders never landed in; then landings into
/// blocks that were shader-free; distinct copies (heap copies seen).
static UPLOAD: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];

fn upload_landed(at: u64, len: u64) {
    let (first, last) = (at / K64, (at + len - 1).min(LOW - 1) / K64);
    if (first..=last).all(|b| UPLOAD_LANDED.read().unwrap_or_else(|e| e.into_inner()).contains(&b)) {
        return;
    }
    let mut landed = UPLOAD_LANDED.write().unwrap_or_else(|e| e.into_inner());
    for b in first..=last {
        if landed.insert(b) {
            UPLOAD[8].fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// A refresh of the heap's card copy `[start, start + len)` for `[at, at +
/// asked)` copied `copied` bytes in `ns`.
pub(crate) fn upload_note(start: u64, len: u64, at: u64, asked: u64, copied: u64, ns: u64) {
    let from = at.max(start);
    let to = at.saturating_add(asked).min(start + len);
    if from >= to {
        return;
    }
    for (i, v) in [1, ns, copied, to - from].into_iter().enumerate() {
        UPLOAD[i].fetch_add(v, Ordering::Relaxed);
    }
    let free = {
        let landed = UPLOAD_LANDED.read().unwrap_or_else(|e| e.into_inner());
        landed.range(from / K64..=(to - 1) / K64).next().is_none()
    };
    if free {
        for (i, v) in [1, ns, copied, to - from].into_iter().enumerate() {
            UPLOAD[4 + i].fetch_add(v, Ordering::Relaxed);
        }
    }
}

fn upload_log(frames: f64) {
    if !upload_on() {
        return;
    }
    let s: Vec<f64> = UPLOAD[..8].iter().map(|a| a.swap(0, Ordering::Relaxed) as f64 / frames.max(1.0)).collect();
    let landed_new = UPLOAD[8].swap(0, Ordering::Relaxed);
    let mb = |b: f64| b / (1 << 20) as f64;
    tracing::info!(
        "renderer port 1 upload (VICTORY_PORT_UPLOAD=verify, nothing changed): per frame the 32-bit heap's card copy took {:.0} refreshes in {:.2} ms on the CPU,          {:.1} MB copied of {:.1} MB asked; of them wholly in blocks shaders never wrote (=1 would send these from the title's pages on the card): {:.0} refreshes,          {:.2} ms, {:.1} MB copied, {:.1} MB asked (whole asked ranges, no change detection); blocks newly shader-written since the line {} ({} in all)",
        s[0],
        s[1] / 1e6,
        mb(s[2]),
        mb(s[3]),
        s[4],
        s[5] / 1e6,
        mb(s[6]),
        mb(s[7]),
        landed_new,
        UPLOAD_LANDED.read().unwrap_or_else(|e| e.into_inner()).len(),
    );
}

/// `VICTORY_PORT_CENSUS=1` (off by default; runs with renderer port 1 off,
/// where the 32-bit heap has its host copy): who uses which part of the
/// title's 32-bit graphics memory, by 64 KiB block, to tell whether its
/// placement can be split by use (bench port1e-time: in place, the CPU side
/// saved 9 ms of refreshes, 134 -> 76 MB a frame, but the card went from
/// 20 ms idle to 2 and the frame from 60.7 to 68.3 ms).
///
/// Per block since the start: pages the title's CPU was found writing
/// (write tracking), bytes shaders' writes landed, bytes draws asked of a
/// copy. Per line: the asked ranges, each wholly inside blocks the CPU writes
/// and shaders never wrote, wholly inside blocks shaders wrote, or over
/// both: only the first kind could be read in place while the rest stays on
/// the card, a view over both cannot be split (one view is one buffer, and
/// tile mappings into a heap opened on title memory remove the device).
pub(crate) fn census_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("VICTORY_PORT_CENSUS").is_ok_and(|v| v.trim() == "1"))
}

#[derive(Default, Clone, Copy)]
struct Block {
    cpu: u64,
    gpu: u64,
    asked: u64,
}

#[derive(Default)]
struct Census {
    blocks: std::collections::HashMap<u64, Block>,
    /// Asked ranges since the line (64 KiB blocks first and last) and bytes.
    asks: std::collections::HashMap<(u64, u64), u64>,
    cpu_line: u64,
    gpu_line: u64,
}

static CENSUS: Mutex<Option<Census>> = Mutex::new(None);

/// The title's CPU was found writing these 64 KiB pages (page numbers).
pub(crate) fn census_cpu(pages: impl Iterator<Item = usize>) {
    if !census_on() {
        return;
    }
    let mut census = CENSUS.lock().unwrap_or_else(|e| e.into_inner());
    let c = census.get_or_insert_with(Census::default);
    for page in pages {
        let block = page as u64;
        if block * K64 >= LOW {
            continue;
        }
        c.blocks.entry(block).or_default().cpu += 1;
        c.cpu_line += K64;
    }
}

/// Shaders' writes landed in `[at, at + len)`.
pub(crate) fn census_gpu(at: u64, len: u64) {
    if upload_on() && at < LOW && len > 0 {
        upload_landed(at, len);
    }
    if !census_on() || at >= LOW || len == 0 {
        return;
    }
    let mut census = CENSUS.lock().unwrap_or_else(|e| e.into_inner());
    let c = census.get_or_insert_with(Census::default);
    for block in at / K64..=(at + len - 1).min(LOW - 1) / K64 {
        c.blocks.entry(block).or_default().gpu += K64.min(len);
    }
    c.gpu_line += len;
}

/// A draw asked `[at, at + len)` of a copy.
pub(crate) fn census_ask(at: u64, len: u64) {
    if !census_on() || at >= LOW || len == 0 {
        return;
    }
    let (first, last) = (at / K64, (at + len - 1).min(LOW - 1) / K64);
    let mut census = CENSUS.lock().unwrap_or_else(|e| e.into_inner());
    let c = census.get_or_insert_with(Census::default);
    *c.asks.entry((first, last)).or_default() += len;
    for block in first..=last {
        c.blocks.entry(block).or_default().asked += 1;
    }
}

fn census_log(frames: f64) {
    if !census_on() {
        return;
    }
    let mut census = CENSUS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(c) = census.as_mut() else {
        return;
    };
    // Blocks by class, MB: CPU only, shaders only, both, asked only.
    let mut class = [0u64; 4];
    for b in c.blocks.values() {
        let i = match (b.cpu > 0, b.gpu > 0) {
            (true, false) => 0,
            (false, true) => 1,
            (true, true) => 2,
            (false, false) => 3,
        };
        class[i] += K64;
    }
    // Asked bytes since the line by where they lie: CPU-only blocks, shader-
    // written blocks (with or without the CPU), over both kinds, neither.
    let mut asked = [0u64; 4];
    let (mut ranges, mut over_mb) = (0u64, 0u64);
    for (&(first, last), &bytes) in &c.asks {
        ranges += 1;
        let (mut cpu_only, mut gpu) = (false, false);
        for block in first..=last {
            let b = c.blocks.get(&block).copied().unwrap_or_default();
            cpu_only |= b.cpu > 0 && b.gpu == 0;
            gpu |= b.gpu > 0;
        }
        let i = match (cpu_only, gpu) {
            (true, false) => 0,
            (false, true) => 1,
            (true, true) => {
                over_mb += (last - first + 1) * K64;
                2
            }
            (false, false) => 3,
        };
        asked[i] += bytes;
    }
    let per = |b: u64| b as f64 / frames.max(1.0) / (1 << 20) as f64;
    tracing::info!(
        "renderer port 1 census (VICTORY_PORT_CENSUS=1), title memory below 4 GiB by 64 KiB block since the start: CPU-written only {} MB, shader-written only {} MB,          both {} MB, asked only {} MB; per frame: the CPU wrote {:.1} MB, shaders' writes landed {:.1} MB; draws asked {:.1} MB in {} distinct ranges: {:.1} MB          wholly in CPU-only blocks (could be read in place), {:.1} MB in shader-written blocks (card), {:.1} MB over both kinds (one view over both: not splittable;          those views span {} MB), {:.1} MB in neither",
        class[0] >> 20,
        class[1] >> 20,
        class[2] >> 20,
        class[3] >> 20,
        per(c.cpu_line),
        per(c.gpu_line),
        per(asked.iter().sum()),
        ranges,
        per(asked[0]),
        per(asked[1]),
        per(asked[2]),
        over_mb >> 20,
        per(asked[3]),
    );
    c.asks.clear();
    c.cpu_line = 0;
    c.gpu_line = 0;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the title's 32-bit memory is asked for.
    #[test]
    fn only_memory_below_4_gib_is_wanted_with_the_switch() {
        // The switch is read once from the environment; tests do not set
        // it, so nothing is wanted.
        if !on() {
            assert!(!wanted(0x3431_0000, 0x1000));
        }
        let low = |at: u64, len: u64| at.checked_add(len).is_some_and(|end| end <= LOW && len > 0);
        assert!(low(0x34e1_0000, 0xae0_0000));
        assert!(!low(0xffff_0000, 0x2_0000));
        assert!(!low(0x000e_1c80_0000, 0x1000));
        assert!(!low(u64::MAX, 2));
    }

    /// A stretch of a reserved section, mapped as `xmem` maps physical
    /// pages (views of consecutive pages in turn, committed), is opened
    /// through a view of ours: the card reads the bytes the title's views
    /// show, at the buffer's offset, and its writes show in them; a second
    /// buffer in the stretch is placed in the same region.
    #[test]
    fn warp_a_stretch_of_a_reserved_section_is_used_in_place_through_a_view_of_ours() {
        let _turn = crate::indirect::tests::warp_turn();
        let Some(device) = crate::inplace::tests::warp() else { return };
        if windows::core::Interface::cast::<ID3D12Device13>(&device).is_err() {
            return;
        }
        const K: usize = 64 << 10;
        // SAFETY (the whole test): the section, placeholder and views made
        // here.
        unsafe {
            let process = windows_sys::Win32::System::Threading::GetCurrentProcess();
            let section = mem::CreateFileMappingW(
                windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE,
                std::ptr::null(),
                mem::PAGE_READWRITE | mem::SEC_RESERVE,
                0,
                8 * K as u32,
                std::ptr::null(),
            );
            assert!(!section.is_null());
            crate::inplace::title_memory_section(section as usize, (8 * K) as u64, true);
            let hole = mem::VirtualAlloc2(process, std::ptr::null(), 8 * K, mem::MEM_RESERVE | mem::MEM_RESERVE_PLACEHOLDER, mem::PAGE_NOACCESS, std::ptr::null_mut(), 0)
                .cast::<u8>();
            assert!(!hole.is_null());
            // Two views, pages 0..3 and 3..8 of the section, in turn.
            mem::VirtualFree(hole.cast(), 3 * K, mem::MEM_RELEASE | mem::MEM_PRESERVE_PLACEHOLDER);
            let mut views = Vec::new();
            for (page, n) in [(0usize, 3usize), (3, 5)] {
                let view = mem::MapViewOfFile3(section, process, hole.add(page * K).cast(), (page * K) as u64, n * K, mem::MEM_REPLACE_PLACEHOLDER, mem::PAGE_READWRITE, std::ptr::null_mut(), 0);
                assert!(!view.Value.is_null(), "{}", std::io::Error::last_os_error());
                assert!(!mem::VirtualAlloc(view.Value, n * K, mem::MEM_COMMIT, mem::PAGE_READWRITE).is_null());
                crate::inplace::title_memory_view(view.Value as usize, n * K, section as usize, (page * K) as u64);
                views.push(view);
            }
            let base = hole as u64;
            let (start, len) = (base + K as u64 + 0x40, 5 * K as u64);
            let placed = place_in(&device, start, len).unwrap_or_else(|e| panic!("not placed: {e:?}"));
            assert_eq!(placed.bias, 0x40);
            let mut rig = crate::inplace::Rig::new(&device).unwrap();
            for (i, b) in std::slice::from_raw_parts_mut(start as *mut u8, len as usize).iter_mut().enumerate() {
                *b = (i * 7 + 3) as u8;
            }
            let got = rig.fetch(&placed.buffer, placed.bias, len as usize).unwrap();
            assert!(got == std::slice::from_raw_parts(start as *const u8, len as usize), "the card reads the title's bytes, across both views");
            rig.store(&placed.buffer, placed.bias + 3 * K as u64, &[0x5a; 256]).unwrap();
            assert!(std::slice::from_raw_parts((start + 3 * K as u64) as *const u8, 256).iter().all(|&b| b == 0x5a), "the card's write shows in the title's view");
            // Another buffer in the same stretch: the same region.
            let regions = REGIONS.lock().unwrap().len();
            let second = place_in(&device, base + 6 * K as u64, 100).unwrap_or_else(|e| panic!("not placed: {e:?}"));
            assert_eq!(REGIONS.lock().unwrap().len(), regions, "one region for the stretch");
            assert_eq!(second.bias, 0);
            // The title's views may change under the heap.
            drop((placed, second));
            forget(base as usize, 8 * K);
            for view in views {
                assert!(mem::UnmapViewOfFile2(process, view, mem::MEM_PRESERVE_PLACEHOLDER) != 0, "the title's own view can be unmapped");
            }
            crate::inplace::views_gone(base as usize, 8 * K);
            mem::VirtualFree(hole.cast(), 0, mem::MEM_RELEASE);
            mem::VirtualFree(hole.add(3 * K).cast(), 0, mem::MEM_RELEASE);
            crate::inplace::title_memory_section_gone(section as usize);
            windows_sys::Win32::Foundation::CloseHandle(section);
        }
    }

    #[test]
    fn parse_mode_handles_explicit_values_and_defaults_to_none() {
        assert_eq!(parse_mode(Some("1")), Some(true));
        assert_eq!(parse_mode(Some(" true ")), Some(true));
        assert_eq!(parse_mode(Some("ON")), Some(true));
        assert_eq!(parse_mode(Some("0")), Some(false));
        assert_eq!(parse_mode(Some("off")), Some(false));
        assert_eq!(parse_mode(Some("auto")), None);
        assert_eq!(parse_mode(None), None);
    }

    #[test]
    fn resolve_port_mode_disables_default_on_ampere_but_honors_explicit_override() {
        assert!(!resolve_port_mode(None, Some("NVIDIA GeForce RTX 3090")));
        assert!(!resolve_port_mode(Some("auto"), Some("NVIDIA GeForce RTX 3060 Ti")));
        assert!(resolve_port_mode(Some("1"), Some("NVIDIA GeForce RTX 3090")));
        assert!(!resolve_port_mode(Some("0"), Some("NVIDIA GeForce RTX 4090")));
        assert!(!resolve_port_mode(None, Some("NVIDIA GeForce RTX 4090")), "unset: off");
    }
}