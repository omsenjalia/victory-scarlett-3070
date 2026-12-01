//! Title buffers in place (`VICTORY_INPLACE_BUFFERS`, off by default): title
//! memory that the title's CPU writes and the card only reads (its constants,
//! its dynamic vertex data: what a PC game keeps in an upload heap) is read
//! by the card where the title wrote it, as on the console. No host copy, no
//! refresh, no write tracking for it, and nothing to copy back (the card
//! never writes it).
//!
//! What it does today without the switch: a host copy of every title buffer
//! and window of title memory a draw names, the title's writes found (page
//! guards, write watching) and copied into it at every submission
//! (`crate::shadow`, "refreshes": ~14 ms a frame on the submitting thread in
//! the busy open world, ~8,000 small copies), so the bytes are held twice.
//!
//! Which memory, and why only that (one home for each byte, by who uses it):
//!
//! - CPU-written, card-read: in place here (system memory, write-back, read
//!   over the bus like a PC upload heap). Picked by what the copies saw:
//!   a copy whose refreshes found the title's writes in at least
//!   `VICTORY_INPLACE_BUFFERS_FRAMES` frames (4; the first fill does not
//!   count), never declared written by shaders, and whose asked bytes are
//!   no more than `VICTORY_INPLACE_BUFFERS_READS` (16) times the bytes the
//!   title wrote there: memory the card reads over and over for each byte
//!   the CPU writes is better read from a copy in the card's memory, and
//!   keeps it.
//! - Card-only memory (render targets, what shaders write, static geometry,
//!   textures): its copies stay as they are, in the card's memory where the
//!   layer puts them; textures must be detiled anyway.
//! - Card-written, CPU-read memory: renderer port 1 (`crate::port`) has the
//!   title's 32-bit graphics heap (the ring of constants, what skinning
//!   writes) in place already. Elsewhere it stays copied and copied back
//!   here: in place, what shaders write would not be seen by other copies of
//!   the same bytes, nor waited for by the CPU steps of ours that read title
//!   memory at submission (fills, buffer copies), which the flights' rules
//!   do for copies. Not exact, so not done.
//!
//! How a copy becomes title memory in place: once picked, at the next
//! sweep (once a second) its copy is taken out of the tables if nothing
//! but they holds it (no list, no slot: what `crate::shadow::let_go_idle`
//! asks), and the next ask of the same range opens it in place: views of
//! ours of exactly its 64 KiB pages, one per section's piece, side by side,
//! and one host heap over them (`OpenExistingHeapFromAddress1`;
//! [`crate::port::place_general`]). On our views, so the title's own
//! views stay free: it may protect, decommit, unmap or map other pages
//! there (`crate::inplace::title_memory_freeing` lets what is in place go
//! and the next ask makes a copy). Private memory (`XMemVirtualAlloc`'s) is
//! not taken: a heap on it would hold its pages, and the title's
//! `VirtualFree`/`VirtualProtect` there would fail. No tile mapping is ever
//! made into these heaps (that removes the device), nor any compare pass.
//!
//! What it assumes: the title does not write bytes a submission still in
//! the air reads (the console's card reads them when it runs, as here).
//! `=verify` checks exactly that, with nothing in place: everything runs as
//! without the switch, the same copies are picked, and for each of their
//! refreshes the title's bytes are hashed at submission and again when the
//! submission has run, before the title is told (`read_backs`): differ
//! counts ranges whose bytes changed meanwhile, which the card would have
//! read changed in place (an upper bound: a write after the card's read
//! counts too). Must be 0 before `=1` is timed.
//!
//! Exactness guards in `=1`: shaders declared to write memory in place here
//! (picked wrongly) is a conflict: counted, the range let go from the
//! tables at the next sweep and never picked again; the title mapping other
//! pages under it likewise (remapped while in place). Both must stay 0.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::shadow::Shadow;

/// `VICTORY_INPLACE_BUFFERS`: 0 off (unset), 1 on, 2 `verify`.
pub(crate) fn mode() -> u8 {
    static MODE: OnceLock<u8> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = match std::env::var("VICTORY_INPLACE_BUFFERS").ok().as_deref().map(str::trim) {
            Some("1" | "on" | "true") => 1,
            Some("verify") => 2,
            _ => 0,
        };
        if mode != 0 {
            tracing::info!(
                mode = if mode == 1 { "1" } else { "verify" },
                frames = frames_needed(),
                reads = reads_most(),
                most_mb = most_bytes() >> 20,
                "VICTORY_INPLACE_BUFFERS: CPU-written title buffers the card only reads go in place (verify: nothing in place, the same picks checked)"
            );
        }
        mode
    })
}

/// Whether `=verify` is on.
pub(crate) fn verifying() -> bool {
    mode() == 2
}

fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}

/// `VICTORY_INPLACE_BUFFERS_FRAMES` (4, at least 2): frames whose refreshes
/// found the title's writes before a copy is picked.
fn frames_needed() -> u32 {
    static N: OnceLock<u32> = OnceLock::new();
    *N.get_or_init(|| env_u64("VICTORY_INPLACE_BUFFERS_FRAMES", 4).clamp(2, 1 << 20) as u32)
}

/// `VICTORY_INPLACE_BUFFERS_READS` (16): the most bytes asked of a copy per
/// byte the title wrote there for it to be picked.
fn reads_most() -> u64 {
    static N: OnceLock<u64> = OnceLock::new();
    *N.get_or_init(|| env_u64("VICTORY_INPLACE_BUFFERS_READS", 16).max(1))
}

/// `VICTORY_INPLACE_BUFFERS_MB` (2048): the most bytes in place at once
/// (their pages are locked into the PC's memory while a heap stands).
fn most_bytes() -> u64 {
    static N: OnceLock<u64> = OnceLock::new();
    *N.get_or_init(|| env_u64("VICTORY_INPLACE_BUFFERS_MB", 2048) << 20)
}

/// Why title memory was not opened in place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// A byte of it is in no view of physical pages (private memory, a soft
    /// view, unmapped).
    NotViews,
    /// A view's section is not eligible (its backing).
    Backing,
    /// It spans several sections, and the host refuses one heap over views
    /// of several.
    Several,
    /// Pages not committed.
    NotCommitted,
    /// The host refused the heap or the buffer.
    Host,
    /// Over 512 MiB.
    TooBig,
}

impl Refused {
    fn stat(self) -> usize {
        7 + self as usize
    }
}

/// Counters (since the start unless said):
/// 0 picked, 1 their bytes, 2 kept as copies (read too often per byte
/// written), 3 let go to go in place, 4 asks to let go that found it held,
/// 5 placed, 6 their bytes, 7-12 refused by [`Refused`], 13 over
/// [`most_bytes`], 14 conflicts (shaders write it), 15 remapped while in
/// place, 16 verify checks, 17 their bytes, 18 differ, 19 unreadable,
/// 20 refreshes of picked copies that copied (since the line), 21 their
/// bytes (since the line), 22 verify: picked copies later written by
/// shaders, 23 verify: picked copies remapped, 24 refreshes asked of copies
/// (since the line), 25 their bytes copied (since the line), 26 not
/// picked or let go because another copy of the same bytes is written by
/// shaders (its writes come back through the flights, which nothing in
/// place waits for).
static STATS: [AtomicU64; 27] = [const { AtomicU64::new(0) }; 27];

fn add(i: usize, n: u64) {
    STATS[i].fetch_add(n, Ordering::Relaxed);
}

/// What the copies' refreshes saw, by copy.
struct Seen {
    /// Frames whose refreshes copied the title's writes (not the first fill).
    frames: u32,
    /// The frame of the last such refresh (`u64::MAX`: none yet).
    last: u64,
    /// Bytes copied after the first fill, bytes asked.
    copied: u64,
    asked: u64,
    /// 0 watching, 1 picked, 2 kept as a copy (read too often), 3 never
    /// (written by shaders, refused).
    state: u8,
    /// The frame it was first or last reset at, and last asked at.
    since: u64,
    touched: u64,
}

const SHARDS: usize = 16;

static SEEN: [Mutex<Option<HashMap<u64, Seen>>>; SHARDS] = [const { Mutex::new(None) }; SHARDS];

/// Ranges by (start, bytes, window) with a number each, and the longest
/// range, for looks by address.
#[derive(Default)]
struct Ranges {
    map: BTreeMap<(u64, u64, bool), u64>,
    longest: u64,
}

impl Ranges {
    fn insert(&mut self, key: (u64, u64, bool), n: u64) {
        self.longest = self.longest.max(key.1);
        self.map.insert(key, n);
    }

    /// Those that overlap `[at, end)`.
    fn overlapping(&self, at: u64, end: u64) -> Vec<(u64, u64, bool)> {
        let from = at.saturating_sub(self.longest);
        self.map.range((from, 0, false)..(end, 0, false)).filter(|(k, _)| k.0.saturating_add(k.1) > at).map(|(k, _)| *k).collect()
    }

    /// Those that overlap `[at, end)`, taken out.
    fn take_over(&mut self, at: u64, end: u64) -> Vec<((u64, u64, bool), u64)> {
        let from = at.saturating_sub(self.longest);
        let keys: Vec<(u64, u64, bool)> =
            self.map.range((from, 0, false)..(end, 0, false)).filter(|(k, _)| k.0.saturating_add(k.1) > at).map(|(k, _)| *k).collect();
        keys.into_iter().filter_map(|k| self.map.remove(&k).map(|n| (k, n))).collect()
    }
}

/// Picked copies (with their copy's number).
static PICKED: Mutex<Option<Ranges>> = Mutex::new(None);
/// With `=1`: ranges to open in place at their next ask (with the bytes per
/// frame their copy took), and the bytes of them.
static PLACE: Mutex<Option<Ranges>> = Mutex::new(None);
static PLACE_N: AtomicU64 = AtomicU64::new(0);
static PLACE_BYTES: AtomicU64 = AtomicU64::new(0);
/// Copies picked, to be let go at the next sweep: range, number, tries.
static TO_LET_GO: Mutex<Vec<((u64, u64, bool), u64, u32)>> = Mutex::new(Vec::new());
/// In place, to be let go (conflicts): range, tries.
static TO_DROP: Mutex<Vec<((u64, u64, bool), u32)>> = Mutex::new(Vec::new());
/// Bytes a frame the copies let go took in refreshes (an estimate of what
/// is no longer copied).
static AVOIDED: AtomicU64 = AtomicU64::new(0);

/// A check of `=verify`: title memory `[at, at + len)` hashed `hash` when a
/// submission that reads it was prepared.
pub(crate) struct Check {
    at: usize,
    len: usize,
    hash: u64,
}

static CHECKS: Mutex<Vec<Check>> = Mutex::new(Vec::new());
/// The most checks kept for one submission.
const CHECKS_MOST: usize = 1 << 20;

fn hash(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325 ^ bytes.len() as u64;
    let mut words = bytes.chunks_exact(8);
    for w in &mut words {
        let v = u64::from_le_bytes([w[0], w[1], w[2], w[3], w[4], w[5], w[6], w[7]]);
        h = (h ^ v).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29);
    }
    for &b in words.remainder() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// The title bytes of `[at, at + len)` hashed, `None` if a page is not
/// readable.
fn title_hash(at: usize, len: usize) -> Option<u64> {
    thread_local! {
        static ROOM: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    ROOM.with(|room| {
        let mut room = room.borrow_mut();
        room.clear();
        room.resize(len, 0);
        crate::host::read_into(at as *const u8, &mut room).then(|| hash(&room))
    })
}

/// A refresh of `shadow` (a copy, not in place) for `[address, address +
/// len)` copied `copied` bytes (`crate::shadow::Shadow::update`).
pub(crate) fn refreshed(shadow: &Shadow, address: usize, len: usize, copied: usize) {
    let mode = mode();
    if mode == 0 || shadow.in_place() {
        return;
    }
    let (start, bytes, window) = shadow.title_range();
    let (from, to) = (address.max(start as usize), address.saturating_add(len).min(start.saturating_add(bytes) as usize));
    if from >= to {
        return;
    }
    add(24, 1);
    add(25, copied as u64);
    let id = shadow.id();
    let frame = crate::frame::current();
    let written = shadow.written();
    let (picked_now, picked) = {
        let mut shard = SEEN[id as usize % SHARDS].lock().unwrap_or_else(|e| e.into_inner());
        let map = shard.get_or_insert_with(HashMap::new);
        let seen = map.entry(id).or_insert(Seen {
            frames: 0,
            last: u64::MAX,
            copied: 0,
            asked: 0,
            state: 0,
            since: frame,
            touched: frame,
        });
        seen.touched = frame;
        seen.asked += (to - from) as u64;
        if copied > 0 {
            if seen.last == u64::MAX {
                // The first fill: everything, whoever writes it.
                seen.last = frame;
            } else {
                seen.copied += copied as u64;
                if seen.last != frame {
                    seen.frames += 1;
                    seen.last = frame;
                }
            }
        }
        if written && seen.state != 3 {
            if seen.state == 1 {
                add(22, 1);
            }
            seen.state = 3;
        }
        // Kept as a copy a while ago: looked at again (the traffic changes).
        if seen.state == 2 && frame.saturating_sub(seen.since) > 600 {
            (seen.state, seen.frames, seen.copied, seen.asked, seen.since) = (0, 0, 0, 0, frame);
        }
        let mut now = None;
        if seen.state == 0 && seen.frames >= frames_needed() {
            if seen.asked <= reads_most().saturating_mul(seen.copied) {
                seen.state = 1;
                let frames = u64::from(seen.frames).max(1);
                now = Some(seen.copied / frames);
            } else {
                seen.state = 2;
                seen.since = frame;
                add(2, 1);
            }
        }
        (now, seen.state == 1)
    };
    // Another copy of these bytes that shaders write: not exact in place.
    let clash = picked_now.is_some() && written_beside(start, bytes, id);
    if clash {
        add(26, 1);
        if let Some(seen) = SEEN[id as usize % SHARDS].lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|m| m.get_mut(&id)) {
            seen.state = 3;
        }
    }
    let (picked_now, picked) = if clash { (None, false) } else { (picked_now, picked) };
    if let Some(per_frame) = picked_now {
        add(0, 1);
        add(1, bytes);
        let key = (start, bytes, window);
        PICKED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Ranges::default).insert(key, id);
        if mode == 1 {
            TO_LET_GO.lock().unwrap_or_else(|e| e.into_inner()).push((key, id, 0));
            let _ = per_frame;
            LET_GO_PER_FRAME.lock().unwrap_or_else(|e| e.into_inner()).insert(id, per_frame);
        }
        let n = STATS[0].load(Ordering::Relaxed);
        if n <= 16 || n.is_power_of_two() {
            tracing::info!(
                start = format_args!("{start:#x}"),
                bytes,
                window,
                per_frame,
                "title memory in place (VICTORY_INPLACE_BUFFERS): picked, the title writes it and the card only reads it"
            );
        }
    }
    if picked {
        if copied > 0 {
            add(20, 1);
            add(21, copied as u64);
        }
        if mode == 2
            && let Some(hash) = title_hash(from, to - from)
        {
            let mut checks = CHECKS.lock().unwrap_or_else(|e| e.into_inner());
            if checks.len() < CHECKS_MOST {
                checks.push(Check { at: from, len: to - from, hash });
            }
        }
    }
}

/// Bytes a frame each picked copy took, by its number, until it is let go.
static LET_GO_PER_FRAME: Mutex<BTreeMap<u64, u64>> = Mutex::new(BTreeMap::new());

/// Whether a copy of `[start, start + bytes)` other than `id` was declared
/// written by shaders.
fn written_beside(start: u64, bytes: u64, id: u64) -> bool {
    crate::shadow::peek_overlapping(start, bytes).iter().any(|s| s.id() != id && (s.written() || s.in_place() && !ours_in_place(s)))
}

/// Whether `shadow` (in place) is one of ours, not renderer port 1's.
fn ours_in_place(shadow: &Shadow) -> bool {
    PLACE_N.load(Ordering::Relaxed) != 0 && PLACE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|p| p.map.contains_key(&shadow.title_range()))
}

/// Shaders are declared to write through `shadow`.
pub(crate) fn written(shadow: &Shadow) {
    let mode = mode();
    if mode == 0 {
        return;
    }
    let (start, bytes, window) = shadow.title_range();
    if !shadow.in_place() && !shadow.written() {
        // A copy written by shaders for the first time: what is in place
        // (or picked) over the same bytes is not exact any more.
        let end = start.saturating_add(bytes);
        if mode == 1 && PLACE_N.load(Ordering::Relaxed) != 0 {
            let over = PLACE.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(|p| p.take_over(start, end)).unwrap_or_default();
            for (key, _) in over {
                PLACE_N.fetch_sub(1, Ordering::Relaxed);
                PLACE_BYTES.fetch_sub(key.1, Ordering::Relaxed);
                add(14, 1);
                tracing::warn!(start = format_args!("{:#x}", key.0), bytes = key.1, "title memory in place (VICTORY_INPLACE_BUFFERS): another copy of its bytes is written by shaders, let go (a conflict)");
                TO_DROP.lock().unwrap_or_else(|e| e.into_inner()).push((key, 0));
                never(key.0, key.1, key.2);
            }
        }
        if mode == 2 {
            let n = PICKED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(0, |p| p.overlapping(start, end).len());
            add(26, n as u64);
        }
        return;
    }
    if shadow.in_place() {
        // One of ours? (Renderer port 1's are written by design.)
        let ours = mode == 1 && PLACE_N.load(Ordering::Relaxed) != 0 && PLACE.lock().unwrap_or_else(|e| e.into_inner()).as_mut().is_some_and(|p| p.map.remove(&(start, bytes, window)).is_some());
        if ours {
            PLACE_N.fetch_sub(1, Ordering::Relaxed);
            PLACE_BYTES.fetch_sub(bytes, Ordering::Relaxed);
            add(14, 1);
            if STATS[14].load(Ordering::Relaxed) <= 8 {
                tracing::warn!(start = format_args!("{start:#x}"), bytes, window, "title memory in place (VICTORY_INPLACE_BUFFERS): shaders write it, let go (a conflict)");
            }
            TO_DROP.lock().unwrap_or_else(|e| e.into_inner()).push(((start, bytes, window), 0));
            never(start, bytes, window);
        }
        return;
    }
    // Copies: [`refreshed`] sees `written` at its next refresh.
}

/// `[start, start + bytes)` is not picked again.
fn never(start: u64, bytes: u64, window: bool) {
    NEVER.lock().unwrap_or_else(|e| e.into_inner()).insert((start, bytes, window));
}

static NEVER: Mutex<std::collections::BTreeSet<(u64, u64, bool)>> = Mutex::new(std::collections::BTreeSet::new());

/// Title memory `[start, start + len)`, a title buffer or a window, in place
/// if it was picked and its copy let go (`=1`); `None`: a copy as before.
pub(crate) fn place_for(start: u64, len: u64, window: bool) -> Option<crate::inplace::Placed> {
    if mode() != 1 || PLACE_N.load(Ordering::Relaxed) == 0 {
        return None;
    }
    let key = (start, len, window);
    if !PLACE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|p| p.map.contains_key(&key)) {
        return None;
    }
    let host = crate::host::host()?;
    match crate::port::place_general(&host.device, start, len) {
        Ok(placed) => {
            add(5, 1);
            add(6, len);
            crate::inplace::counted(window, len);
            let n = STATS[5].load(Ordering::Relaxed);
            if n <= 16 || n.is_power_of_two() {
                tracing::info!(start = format_args!("{start:#x}"), len, window, "title memory in place (VICTORY_INPLACE_BUFFERS): the card reads the title's bytes, no copy");
            }
            Some(placed)
        }
        Err((why, detail)) => {
            add(why.stat(), 1);
            if let Some(p) = PLACE.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
                && p.map.remove(&key).is_some()
            {
                PLACE_N.fetch_sub(1, Ordering::Relaxed);
                PLACE_BYTES.fetch_sub(len, Ordering::Relaxed);
            }
            never(start, len, window);
            let n = STATS[why.stat()].load(Ordering::Relaxed);
            if n <= 8 || n.is_power_of_two() {
                tracing::warn!(start = format_args!("{start:#x}"), len, window, ?why, detail, "title memory in place (VICTORY_INPLACE_BUFFERS): refused, a copy as before");
            }
            None
        }
    }
}

/// Title memory `[at, at + len)` shows something else or is given up
/// (`crate::inplace::title_memory_freeing`).
pub(crate) fn remapped(at: usize, len: usize) {
    let mode = mode();
    if mode == 0 {
        return;
    }
    let (at, end) = (at as u64, (at as u64).saturating_add(len as u64));
    let gone = PICKED.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(|p| p.take_over(at, end)).unwrap_or_default();
    for ((start, bytes, window), id) in &gone {
        if mode == 2 {
            add(23, 1);
        }
        // Watched again from nothing: what shows there now is other memory.
        if let Some(seen) = SEEN[*id as usize % SHARDS].lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|m| m.get_mut(id))
            && seen.state == 1
        {
            let frame = crate::frame::current();
            (seen.state, seen.frames, seen.copied, seen.asked, seen.last, seen.since) = (0, 0, 0, 0, u64::MAX, frame);
        }
        let _ = (start, bytes, window);
    }
    if mode == 1 && !gone.is_empty() {
        let keys: Vec<(u64, u64, bool)> = gone.iter().map(|(k, _)| *k).collect();
        TO_LET_GO.lock().unwrap_or_else(|e| e.into_inner()).retain(|(k, _, _)| !keys.contains(k));
    }
    if mode == 1 && PLACE_N.load(Ordering::Relaxed) != 0 {
        let gone = PLACE.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(|p| p.take_over(at, end)).unwrap_or_default();
        for ((_, bytes, _), _) in &gone {
            PLACE_N.fetch_sub(1, Ordering::Relaxed);
            PLACE_BYTES.fetch_sub(*bytes, Ordering::Relaxed);
            add(15, 1);
        }
        // (What is in place there `crate::shadow::in_place_let_go` takes
        // out of the tables; the next ask makes a copy, watched again.)
    }
}

/// The checks of the submission being prepared (`=verify`), for its last
/// list to take.
pub(crate) fn take_checks() -> Vec<Check> {
    if !verifying() {
        return Vec::new();
    }
    std::mem::take(&mut *CHECKS.lock().unwrap_or_else(|e| e.into_inner()))
}

/// A submission has run, the title not yet told: its checks.
pub(crate) fn check(checks: &[Check]) {
    for c in checks {
        add(16, 1);
        add(17, c.len as u64);
        match title_hash(c.at, c.len) {
            None => add(19, 1),
            Some(h) if h != c.hash => {
                add(18, 1);
                let n = STATS[18].load(Ordering::Relaxed);
                if n <= 16 || n.is_power_of_two() {
                    tracing::warn!(
                        at = format_args!("{:#x}", c.at),
                        len = c.len,
                        "title memory in place (VICTORY_INPLACE_BUFFERS=verify): DIFFER, the title wrote bytes a submission reading them was still running on"
                    );
                }
            }
            Some(_) => {}
        }
    }
}

/// Once a second (the sweep, before a submission): picked copies let go
/// (`=1`), heaps nothing holds given back, old books pruned.
pub(crate) fn tick() {
    let mode = mode();
    if mode == 0 {
        return;
    }
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms();
    let last = LAST.load(Ordering::Relaxed);
    if now < last + 1000 || LAST.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    crate::port::reap();
    if mode == 1 {
        let_go_picked();
    }
    // Copies not asked for in 600 frames: forgotten.
    let frame = crate::frame::current();
    for shard in &SEEN {
        if let Some(map) = shard.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            map.retain(|_, s| frame.saturating_sub(s.touched) < 600);
        }
    }
}

fn let_go_picked() {
    let picked = std::mem::take(&mut *TO_LET_GO.lock().unwrap_or_else(|e| e.into_inner()));
    let mut again = Vec::new();
    for (key, id, tries) in picked {
        let (start, bytes, window) = key;
        if NEVER.lock().unwrap_or_else(|e| e.into_inner()).contains(&key) {
            continue;
        }
        // Only what can be opened (no handle made, nothing mapped).
        let at = start & !0xffff;
        let end = (start + bytes.max(1)).next_multiple_of(0x1_0000);
        if let Err(why) = crate::inplace::native_pieces_there(at as usize, (end - at) as usize) {
            let why = if why == crate::inplace::PiecesRefused::NotViews { Refused::NotViews } else { Refused::Backing };
            add(why.stat(), 1);
            never(start, bytes, window);
            continue;
        }
        if written_beside(start, bytes, id) {
            add(26, 1);
            never(start, bytes, window);
            continue;
        }
        if PLACE_BYTES.load(Ordering::Relaxed) + bytes > most_bytes() {
            add(13, 1);
            again.push((key, id, tries));
            continue;
        }
        match crate::shadow::let_go_for_in_place(start, bytes, window, Some(id)) {
            Some(true) => {
                PLACE.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Ranges::default).insert(key, id);
                PLACE_N.fetch_add(1, Ordering::Relaxed);
                PLACE_BYTES.fetch_add(bytes, Ordering::Relaxed);
                add(3, 1);
                let per = LET_GO_PER_FRAME.lock().unwrap_or_else(|e| e.into_inner()).remove(&id).unwrap_or(0);
                AVOIDED.fetch_add(per, Ordering::Relaxed);
            }
            Some(false) => {
                add(4, 1);
                if tries < 60 {
                    again.push((key, id, tries + 1));
                } else {
                    LET_GO_PER_FRAME.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                }
            }
            None => {
                LET_GO_PER_FRAME.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
            }
        }
    }
    TO_LET_GO.lock().unwrap_or_else(|e| e.into_inner()).extend(again);
    let drops = std::mem::take(&mut *TO_DROP.lock().unwrap_or_else(|e| e.into_inner()));
    let mut again = Vec::new();
    for (key, tries) in drops {
        if crate::shadow::let_go_for_in_place(key.0, key.1, key.2, None) == Some(false) && tries < 600 {
            again.push((key, tries + 1));
        }
    }
    TO_DROP.lock().unwrap_or_else(|e| e.into_inner()).extend(again);
}

/// For the frame-rate line.
pub(crate) fn log(frames: f64) {
    let mode = mode();
    if mode == 0 {
        return;
    }
    let s: Vec<u64> = STATS.iter().map(|s| s.load(Ordering::Relaxed)).collect();
    let per = |i: usize| STATS[i].swap(0, Ordering::Relaxed) as f64 / frames.max(1.0);
    let (picked_refreshes, picked_kb) = (per(20), per(21) / 1024.0);
    let (all_refreshes, all_kb) = (per(24), per(25) / 1024.0);
    if mode == 2 {
        tracing::info!(
            "title memory in place (VICTORY_INPLACE_BUFFERS=verify, nothing in place): picked {} copies ({} MB), {} kept as copies (read too often per byte written); \
             per frame the picked took {:.0} refreshes that copied ({:.0} KB) of all {:.0} refreshes ({:.0} KB copied): what =1 would not copy; \
             checks {} ({} MB), DIFFER {}, unreadable {}; picked later written by shaders {}, remapped {}; picks overlapped by copies shaders write {}",
            s[0],
            s[1] >> 20,
            s[2],
            picked_refreshes,
            picked_kb,
            all_refreshes,
            all_kb,
            s[16],
            s[17] >> 20,
            s[18],
            s[19],
            s[22],
            s[23],
            s[26],
        );
        return;
    }
    tracing::info!(
        "title memory in place (VICTORY_INPLACE_BUFFERS=1): {} ranges to open in place ({} MB), placed {} ({} MB) since the start, copies let go {} ({} held when asked); \
         refreshes no longer made ~{:.0} KB a frame (the let-go copies' own); picked {} ({} MB), {} kept as copies (read too often); refused: {} not views, {} backing, \
         {} several sections, {} not committed, {} host, {} too big, {} over VICTORY_INPLACE_BUFFERS_MB; CONFLICTS (shaders write it) {}, remapped while in place {},          not picked (another copy of the bytes is shader-written) {}; \
         per frame the picked still took {:.0} refreshes that copied ({:.0} KB) of all {:.0} ({:.0} KB)",
        PLACE_N.load(Ordering::Relaxed),
        PLACE_BYTES.load(Ordering::Relaxed) >> 20,
        s[5],
        s[6] >> 20,
        s[3],
        s[4],
        AVOIDED.load(Ordering::Relaxed) as f64 / 1024.0,
        s[0],
        s[1] >> 20,
        s[2],
        s[7],
        s[8],
        s[9],
        s[10],
        s[11],
        s[12],
        s[13],
        s[14],
        s[15],
        s[26],
        picked_refreshes,
        picked_kb,
        all_refreshes,
        all_kb,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_take_what_overlaps() {
        let mut r = Ranges::default();
        r.insert((0x1000, 0x100, false), 1);
        r.insert((0x2000, 0x4000, true), 2);
        r.insert((0x9000, 0x10, false), 3);
        let got = r.take_over(0x5000, 0x5001);
        assert_eq!(got, vec![((0x2000, 0x4000, true), 2)]);
        assert!(r.take_over(0x1100, 0x2000).is_empty(), "ends meet, no overlap");
        assert_eq!(r.map.len(), 2);
    }

    #[test]
    fn hash_tells_bytes_apart() {
        assert_ne!(hash(&[1, 2, 3, 4, 5, 6, 7, 8, 9]), hash(&[1, 2, 3, 4, 5, 6, 7, 8, 8]));
        assert_ne!(hash(&[0; 16]), hash(&[0; 17]));
        assert_eq!(hash(b"constants"), hash(b"constants"));
    }
}
