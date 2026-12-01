//! What shaders wrote goes into title memory when the CPU first touches it
//! (`VICTORY_BACK_ON_TOUCH=1`, off by default; `=verify` lands as before and
//! keeps the books the touch path would keep, to count what it would miss).
//!
//! A landing merges what the card wrote (fetched) with what the copy held
//! before, into title memory: some 12,800 pages of 4 KiB and 25 MB of dwords
//! a frame in the open world (run cw-base), of which most no CPU code reads
//! before shaders write them again (`VICTORY_LAND_READS`: 821 of 858 blocks
//! a frame landed beside the guards are never taken again by another copy).
//! Here a page put through a view of ours ([`crate::inplace::beside`]) is not
//! stored: what would have been stored is kept beside it (a patch: the bytes
//! and which of them), the title's view of the page is made no-access, and
//! the first touch of it puts the patch in through our view and gives the
//! page its protection back. A page landed in again before that takes the
//! newer bytes into its patch: that store, and every one before it, was
//! never made.
//!
//! What may read title memory and must find the bytes there, and how each
//! is covered (`crate::land::touch` is told, or faults):
//! - the title's code, and our own copies of title memory (refreshes,
//!   compares, the merge of a later landing through the title's address,
//!   our safe copies, descriptor reads): they read through the title's
//!   address and fault. The guards' handler (`crate::watch::install`) asks
//!   [`fault`] first, before anything else looks at the fault.
//! - the guards' changes of protection (a 64 KiB block at a time, the old
//!   protection taken from its first page): every one goes through
//!   [`protect`], under the same lock a landing holds while it makes pages
//!   no-access. The guards read nothing: a kept page stays kept and
//!   no-access, and the protection they asked for is the one it gets back
//!   when a reader puts it in (the old one they are told is its own).
//! - the kernel (a call given a no-access page fails instead of faulting):
//!   what writes title memory for the title (`crate::watch::kernel_writing`,
//!   `crate::watch::writing`: file reads, DirectStorage) and what reads it
//!   (`kernel_reading`, the title's `WriteFile`) put the range's patches in
//!   first. Our own kernel copies (`VICTORY_SAFE_COPY=0`) are refused: the
//!   switch is off then.
//! - other views of the same pages: a page shown at another address too
//!   ([`crate::inplace::shown_twice`]) is never kept; a view mapped later of
//!   a kept page ([`release_beside`], from `crate::inplace::title_memory_view`)
//!   and a mapping change at a kept address (`title_memory_unmapping`,
//!   `title_memory_splitting`, `title_memory_remapped`) put the patches in
//!   first; so does the end of our view of a section.
//! - what writes through a view of ours: a landing (its patch is merged
//!   into), the guards' put-beside of a faulting store (the block's patches
//!   go in first), the descriptor heap hooks (their heap is never kept).
//! - the card reading title memory itself (`VICTORY_INPLACE`): the switch is
//!   off then.
//! - pages kept only while the landing holds `title_memory_reading` (no
//!   mapping change under way), only read-only or read-write committed views.
//!
//! The verify mode lands as before and makes the same pages no-access; the
//! first touch only gives the protection back. At every page given back it
//! checks (a) that the page was still no-access (`lost`: something changed
//! its protection without telling, and read the bytes it would have missed)
//! and (b) that title memory holds what the patch says (`differ`: the patch
//! would have put in other bytes than the landing did, or something wrote
//! the page without telling). Both must stay 0.
//!
//! Not covered (as today, for the guards too): the title's own
//! `VirtualProtect` of GPU memory, and kernel calls other than file reads and
//! writes given GPU memory the shaders wrote.
//!
//! # Lazy fetch (`VICTORY_BACK_LAZY=1|verify`, with the switch above)
//!
//! A piece of a copy in the card's memory that its compare flagged is, as a
//! rule, fetched (read back over the bus), compared and merged at every
//! landing. Of the pages written so, most are never read by the CPU before
//! shaders write them again. Per MiB of title memory ([`wants`]) the
//! landings that wrote it are counted since a reader last touched one of its
//! kept pages: after [`lazy_after`] (8) such landings the MiB is GPU-only,
//! and a flagged piece of it is not fetched at all. It is owed ([`Owe`]):
//! the card's copy holds its bytes; the title's pages stay (or are made)
//! no-access and kept, as above; the copy's CPU side (its record of what the
//! card held, which later landings compare against and refreshes send up)
//! keeps its older bytes there, as title memory does, and both are brought
//! in together ([`discharge`]) by the first of:
//! - a reader's touch of one of its pages, as above (fault, the kernel, a
//!   mapping change, another view): the piece is fetched from the card on a
//!   path of its own (`crate::host::owe_fetch`), what of it differs from
//!   the CPU side goes into the pages' patches and into the CPU side, and
//!   the page touched is put in. The MiB is eager again for
//!   [`lazy_eager`] (16) landings.
//! - a later landing of the same block: one of the same copy that fetches
//!   the whole owed range takes it over (its merge compares the card's bytes
//!   with the older CPU side: what both landings wrote goes in); else the
//!   owed piece is fetched first.
//! - a change of the copy's CPU side there (`Shadow::card_changed_runs`:
//!   what goes up next): fetched first, so nothing older goes up over it.
//! - a later submission that may write the range on the card
//!   ([`declares`], from `Host::card_take`, before it is sent): the piece is
//!   copied aside on the copy path ([`Aside`], a slot of the PC's memory),
//!   and the drawing queue waits for that copy before anything sent after
//!   it. A touch then takes those bytes, exactly what the landing would have
//!   fetched. Without room for it the piece is fetched there and then.
//!
//! A piece is owed only if no submission not landed yet may write its range
//! on the card (none sent since its flight: [`declares`] notes each before
//! it is sent, and the landing looks after it has noted the owe, so that
//! one of the two sees the other), the copy's CPU side has nothing there to
//! go up or gone up behind the flight, no other copy lands in the block in
//! the same landing, and its pages could be kept as above.
//!
//! Why the fetch on a touch cannot wait for something the toucher holds
//! (any thread, any lock: the title's code, the thread that submits under
//! its lock, the thread that lands and its helpers, a refresh): it waits
//! only on its own fence, on a copy queue of its own that is given nothing
//! to wait for; the flight whose bytes it fetches has run (owes are made
//! when it lands), and a later one that may write them waits for the copy
//! aside instead (the drawing queue waits for the copy queue, never the
//! other way). Nothing on that path takes a lock but its own (after a
//! stripe, which nothing holds while it waits for anything else) or touches
//! title memory. What it cannot rule out: a fault inside the graphics
//! driver itself, reading title memory under a lock the copy path's
//! `ExecuteCommandLists` wants too; nothing of ours hands title memory to
//! the driver to read (the card's copies are filled by our own code).
//!
//! The verify mode (`VICTORY_BACK_LAZY=verify`) lands everything as
//! before, makes the same owes after the merge with the bytes fetched, and
//! at the moment an owed page is put in fetches the piece the lazy way (or
//! takes its copy aside) and compares: `differ` must stay 0. A read of an
//! owed page that was not trapped is counted as lost (the page found
//! readable when it is put in, or at the audit every line).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_NOACCESS, PAGE_READONLY, PAGE_READWRITE, VirtualProtect, VirtualQuery,
};

const PAGE: usize = 4096;
const BLOCK: usize = super::BLOCK;
/// Locks, one for every 64 KiB block that maps to it.
const STRIPES: usize = 64;
/// The unit regions are classified in.
const REGION: usize = 1 << 20;

pub(crate) const OFF: u8 = 0;
pub(crate) const ON: u8 = 1;
pub(crate) const VERIFY: u8 = 2;

#[cfg(test)]
pub(crate) static TEST_MODE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
#[cfg(test)]
pub(crate) static TEST_LAZY: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// `VICTORY_BACK_ON_TOUCH`: 0 (unset), 1, verify. Off where it could not be
/// exact (see the file).
pub(crate) fn mode() -> u8 {
    #[cfg(test)]
    {
        let m = TEST_MODE.load(Ordering::Relaxed);
        if m != OFF {
            return m;
        }
    }
    static MODE: OnceLock<u8> = OnceLock::new();
    *MODE.get_or_init(|| {
        let asked = match std::env::var("VICTORY_BACK_ON_TOUCH").ok().as_deref().map(str::trim) {
            Some("1") => ON,
            Some("verify") => VERIFY,
            _ => OFF,
        };
        if asked == OFF {
            return OFF;
        }
        let why = if !super::on() {
            Some("VICTORY_LAND=0")
        } else if !super::beside_on() {
            Some("VICTORY_LAND_BESIDE=0")
        } else if !crate::safecopy::on() {
            Some("VICTORY_SAFE_COPY=0 (kernel copies do not fault)")
        } else if crate::inplace::level() != 0 {
            Some("VICTORY_INPLACE (the card reads title memory itself)")
        } else if super::reads::on() {
            Some("VICTORY_LAND_READS=1 (its own no-access pages)")
        } else {
            None
        };
        if let Some(why) = why {
            tracing::warn!("VICTORY_BACK_ON_TOUCH is off: {why}");
            return OFF;
        }
        tracing::info!(mode = asked, most_mb = (most_pages() * PAGE) >> 20, "VICTORY_BACK_ON_TOUCH: what shaders wrote goes into title memory on the CPU's first touch");
        asked
    })
}

pub(crate) fn on() -> bool {
    mode() != OFF
}

/// `VICTORY_BACK_LAZY`: 0 (unset), 1, verify (see the file). Needs the
/// switch above, the relay (its count of flights) and copies in the card's
/// memory; `=1` with `VICTORY_BACK_ON_TOUCH=verify` is taken as verify.
pub(crate) fn lazy() -> u8 {
    #[cfg(test)]
    {
        let m = TEST_LAZY.load(Ordering::Relaxed);
        if m != OFF {
            return m;
        }
    }
    static LAZY: OnceLock<u8> = OnceLock::new();
    *LAZY.get_or_init(|| {
        let asked = match std::env::var("VICTORY_BACK_LAZY").ok().as_deref().map(str::trim) {
            Some("1") => ON,
            Some("verify") => VERIFY,
            _ => OFF,
        };
        if asked == OFF {
            return OFF;
        }
        let why = if mode() == OFF {
            Some("VICTORY_BACK_ON_TOUCH is off")
        } else if !crate::shadow::relay() {
            Some("VICTORY_RELAY=0")
        } else if !crate::shadow::cards() {
            Some("VICTORY_CARD_BUFFERS=0")
        } else {
            None
        };
        if let Some(why) = why {
            tracing::warn!("VICTORY_BACK_LAZY is off: {why}");
            return OFF;
        }
        let lazy = if asked == ON && mode() == VERIFY { VERIFY } else { asked };
        tracing::info!(
            mode = lazy,
            after = lazy_after(),
            eager = lazy_eager(),
            "VICTORY_BACK_LAZY: pieces of GPU-only MiB are not fetched until the CPU touches them"
        );
        lazy
    })
}

/// Landings with GPU writes and no reader's touch before a MiB is GPU-only
/// (`VICTORY_BACK_LAZY_AFTER`, 8).
pub(crate) fn lazy_after() -> u32 {
    static N: OnceLock<u32> = OnceLock::new();
    *N.get_or_init(|| std::env::var("VICTORY_BACK_LAZY_AFTER").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(8).max(1))
}

/// Landings a touched MiB stays eager (`VICTORY_BACK_LAZY_EAGER`, 16).
pub(crate) fn lazy_eager() -> u32 {
    static N: OnceLock<u32> = OnceLock::new();
    *N.get_or_init(|| std::env::var("VICTORY_BACK_LAZY_EAGER").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(16))
}

/// Pages kept at most (`VICTORY_BACK_ON_TOUCH_MB`, 512): over that, pages
/// land as before.
fn most_pages() -> usize {
    static MOST: OnceLock<usize> = OnceLock::new();
    *MOST.get_or_init(|| {
        let mb = std::env::var("VICTORY_BACK_ON_TOUCH_MB").ok().and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(512);
        (mb << 20) / PAGE
    })
}

/// What is kept of a page: the bytes to put in and which of them.
struct Entry {
    /// Our address of the page (a view of the whole section).
    beside: usize,
    /// The title view's protection to give back (the guards' last asked);
    /// 0 while it is not no-access yet.
    old: u32,
    /// Made at the first byte kept.
    val: Option<Box<[u8; PAGE]>>,
    mask: [u64; PAGE / 64],
    /// Bytes of it are owed by its block's [`Owe`].
    owed: bool,
}

impl Entry {
    fn new(beside: usize) -> Entry {
        Entry { beside, old: 0, val: None, mask: [0; PAGE / 64], owed: false }
    }

    fn set(&mut self, at: usize, bytes: &[u8]) {
        let val = self.val.get_or_insert_with(|| Box::new([0; PAGE]));
        val[at..at + bytes.len()].copy_from_slice(bytes);
        for k in at..at + bytes.len() {
            self.mask[k / 64] |= 1 << (k % 64);
        }
    }

    /// Runs of bytes to put in: offset, length.
    fn runs(&self, mut f: impl FnMut(usize, usize)) {
        let mut at = 0;
        while at < PAGE {
            let word = self.mask[at / 64] >> (at % 64);
            if word == 0 {
                at = (at / 64 + 1) * 64;
                continue;
            }
            let from = at + word.trailing_zeros() as usize;
            let mut to = from;
            while to < PAGE && self.mask[to / 64] >> (to % 64) & 1 != 0 {
                if to % 64 == 0 && self.mask[to / 64] == u64::MAX {
                    to += 64;
                } else {
                    to += 1;
                }
            }
            f(from, to - from);
            at = to;
        }
    }

    /// Puts the bytes in through our view; whether all could be.
    fn apply(&self) -> bool {
        let Some(val) = &self.val else {
            return true;
        };
        let mut all = true;
        self.runs(|at, n| {
            // SAFETY: our view of the page; a page of the section that is not
            // there fails the copy.
            all &= unsafe { crate::safecopy::copy((self.beside + at) as *mut u8, val.as_ptr().add(at), n) };
        });
        all
    }

    /// (verify) Whether title memory, read through our view, holds the
    /// patch's bytes.
    fn holds(&self) -> bool {
        let Some(val) = &self.val else {
            return true;
        };
        let mut there = [0u8; PAGE];
        // SAFETY: our view of the page, into a buffer of ours.
        if !unsafe { crate::safecopy::copy(there.as_mut_ptr(), self.beside as *const u8, PAGE) } {
            return true;
        }
        let mut same = true;
        self.runs(|at, n| same &= there[at..at + n] == val[at..at + n]);
        same
    }
}

/// A copy in the card's memory, as an owe sees it.
pub(crate) trait Card: Send + Sync {
    /// Its CPU side: where the bytes of offset 0 are kept.
    fn held(&self) -> *mut u8;
    /// Fetches offsets `[lo, lo + out.len())` as the card holds them now,
    /// waiting for nothing but the copy itself.
    fn fetch(&self, lo: usize, out: &mut [u8]) -> bool;
    /// The card's buffer, for copies aside sent together; none for a test's
    /// card, which copies aside at once ([`Card::aside_now`]).
    fn buffer(&self) -> Option<&windows::Win32::Graphics::Direct3D12::ID3D12Resource>;
    /// (tests) A copy aside of offsets `[lo, lo + len)`, made now.
    fn aside_now(&self, _lo: usize, _len: usize) -> Option<Box<dyn Aside>> {
        None
    }
}

/// Bytes of a card's copy put aside ([`declares`]), as the card held them
/// before a later submission could write them.
pub(crate) trait Aside: Send {
    /// Its bytes into `out` (waits for the copy if it has not run).
    fn read(&self, out: &mut [u8]) -> bool;
}

/// A piece of a card's copy not fetched (see the file): within one 64 KiB
/// block of title memory, kept with its block's stripe.
struct Owe {
    card: Arc<dyn Card>,
    /// The copy's address (its key), the piece's offset in it, its title
    /// address and bytes.
    key: usize,
    lo: usize,
    title: usize,
    len: usize,
    /// Its bytes as they were before a later submission could write them.
    aside: Option<Box<dyn Aside>>,
    /// (verify) The bytes the landing fetched.
    verify: Option<Box<[u8]>>,
}

/// A stripe's books: kept pages, and owes by 64 KiB block.
struct Books {
    pages: BTreeMap<usize, Entry>,
    owes: BTreeMap<usize, Owe>,
}

type Stripe = Mutex<Books>;

static STRIPE: [Stripe; STRIPES] = [const { Mutex::new(Books { pages: BTreeMap::new(), owes: BTreeMap::new() }) }; STRIPES];
/// Kept pages by our address: the title's page. Locked after a stripe.
static BESIDE: Mutex<BTreeMap<usize, usize>> = Mutex::new(BTreeMap::new());
/// Owes by copy and block. Locked after a stripe (or alone).
static OWED: Mutex<BTreeSet<(usize, usize)>> = Mutex::new(BTreeSet::new());
/// Ranges that submissions not landed yet may write on the card, by copy
/// ([`declares`]): number, copy, title address from and to. Locked after a
/// stripe (or alone).
static DECLARED: Mutex<Vec<(u64, usize, usize, usize)>> = Mutex::new(Vec::new());
/// Pages kept now.
static KEPT: AtomicUsize = AtomicUsize::new(0);
/// Owes now.
static OWES: AtomicUsize = AtomicUsize::new(0);
/// Whether a page was ever kept (faults are looked at from then on).
static EVER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// (tests) The title memory a test keeps pages of; nothing else is kept.
#[cfg(test)]
static TEST_RANGE: Mutex<(usize, usize)> = Mutex::new((0, 0));
/// (tests) Our view's distance from the title's, for owes.
#[cfg(test)]
static TEST_BESIDE: AtomicUsize = AtomicUsize::new(0);

std::thread_local! {
    /// Whether this thread is inside our own work with a stripe held: a fault
    /// there (a page of our view that is not there) is not ours to take, and
    /// taking a stripe again would wait for this thread.
    static BUSY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// [`BUSY`] while it stands.
struct Busy(bool);

impl Busy {
    fn new() -> Busy {
        Busy(BUSY.with(|b| b.replace(true)))
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.with(|b| b.set(self.0));
    }
}

fn stripe_of(page: usize) -> usize {
    page / (BLOCK / PAGE) % STRIPES
}

fn lock(i: usize) -> MutexGuard<'static, Books> {
    STRIPE[i].lock().unwrap_or_else(|e| e.into_inner())
}

fn beside_index() -> MutexGuard<'static, BTreeMap<usize, usize>> {
    BESIDE.lock().unwrap_or_else(|e| e.into_inner())
}

fn owed_index() -> MutexGuard<'static, BTreeSet<(usize, usize)>> {
    OWED.lock().unwrap_or_else(|e| e.into_inner())
}

fn declared() -> MutexGuard<'static, Vec<(u64, usize, usize, usize)>> {
    DECLARED.lock().unwrap_or_else(|e| e.into_inner())
}

/// Counts since the last line.
mod n {
    /// Pages a landing put new bytes into beside the guards (switch on).
    pub(super) const LANDED: usize = 0;
    /// Of them, kept anew; kept already (landed in again untouched).
    pub(super) const KEPT_NEW: usize = 1;
    pub(super) const AGAIN: usize = 2;
    /// Not kept: shown at another address; over the most; protection not
    /// one we take (or the change failed).
    pub(super) const TWICE: usize = 3;
    pub(super) const FULL: usize = 4;
    pub(super) const PROTECTION: usize = 5;
    /// First touches, by the title's code and by ours; nanoseconds in them.
    pub(super) const FAULT_TITLE: usize = 6;
    pub(super) const FAULT_OURS: usize = 7;
    pub(super) const FAULT_NS: usize = 8;
    /// Put in when told: by the guards' change of protection, the kernel,
    /// a mapping change, a view of the same pages, a landing that does not
    /// keep, the descriptor heap's or the guards' own write beside.
    pub(super) const BY_GUARDS: usize = 9;
    pub(super) const BY_KERNEL: usize = 10;
    pub(super) const BY_MAPPING: usize = 11;
    pub(super) const BY_ALIAS: usize = 12;
    pub(super) const BY_LANDING: usize = 13;
    pub(super) const BY_BESIDE: usize = 14;
    /// Given back but no longer no-access (verify: what was missed); patch
    /// and title memory differ (verify); a patch that could not be put in.
    pub(super) const LOST: usize = 15;
    pub(super) const DIFFER: usize = 16;
    pub(super) const UNPUT: usize = 17;
    /// Read faults on pages given back by another thread meanwhile.
    pub(super) const RACED: usize = 18;
    /// Bytes put in (on), or that would have been (verify).
    pub(super) const PUT_BYTES: usize = 19;
    /// Kept pages a change of the guards' protection left kept (no-access),
    /// the protection noted for when they are put in.
    pub(super) const GUARDS_LEFT: usize = 20;
    /// (lazy) Pieces owed anew or again, their bytes (not fetched: on).
    pub(super) const OWED: usize = 21;
    pub(super) const OWED_BYTES: usize = 22;
    /// (lazy) Pieces of GPU-only MiB fetched after all: a submission in the
    /// air may write them, the CPU side has bytes there to go up, another
    /// copy lands in the block, the pages could not be kept.
    pub(super) const NOT_AIR: usize = 23;
    pub(super) const NOT_SIDE: usize = 24;
    pub(super) const NOT_OTHER: usize = 25;
    pub(super) const NOT_PAGES: usize = 26;
    /// (lazy) Owes brought in on a reader's touch: count, bytes, the
    /// nanoseconds the fetch (or the wait for the copy aside) took; of them
    /// from a copy aside.
    pub(super) const IN_TOUCH: usize = 27;
    pub(super) const IN_BYTES: usize = 28;
    pub(super) const IN_NS: usize = 29;
    pub(super) const IN_ASIDE: usize = 30;
    /// (lazy) Owes a later landing took over (it fetched the range), owes
    /// fetched for a later landing, for a change of the CPU side, for a
    /// submission when no room was left aside.
    pub(super) const TAKEN_OVER: usize = 31;
    pub(super) const IN_LANDING: usize = 32;
    pub(super) const IN_SIDE: usize = 33;
    pub(super) const IN_FULL: usize = 34;
    /// (lazy) Copies aside: count, bytes.
    pub(super) const ASIDE: usize = 35;
    pub(super) const ASIDE_BYTES: usize = 36;
    /// (lazy) MiB that became GPU-only; went back to eager on a touch.
    pub(super) const PROMOTED: usize = 37;
    pub(super) const DEMOTED: usize = 38;
    /// (lazy verify) Owes compared when put in: same, different; owes the
    /// fetch failed for (on: their bytes are lost).
    pub(super) const V_SAME: usize = 39;
    pub(super) const V_DIFFER: usize = 40;
    pub(super) const UNFETCHED: usize = 41;
    pub(super) const COUNT: usize = 42;
}

static COUNTS: [AtomicU64; n::COUNT] = [const { AtomicU64::new(0) }; n::COUNT];
/// Since the start: pages put in on a touch (or told), and kept pages
/// landed in again before one (stores never made); (lazy) MB not fetched.
static TOTAL: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

fn count(which: usize, by: u64) {
    COUNTS[which].fetch_add(by, Ordering::Relaxed);
}

/// Why a page is put in.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Why {
    /// (Phase 1 only: the guards' changes leave kept pages kept now.)
    #[allow(dead_code)]
    Guards,
    Kernel,
    Mapping,
    Landing,
    Beside,
}

impl Why {
    fn counter(self) -> usize {
        match self {
            Why::Guards => n::BY_GUARDS,
            Why::Kernel => n::BY_KERNEL,
            Why::Mapping => n::BY_MAPPING,
            Why::Landing => n::BY_LANDING,
            Why::Beside => n::BY_BESIDE,
        }
    }

    /// Whether it reads (or writes) title memory for the title: a MiB it
    /// touches is eager again. (A landing through the title's address is
    /// our merge, not a reader.)
    fn reader(self) -> bool {
        self != Why::Landing
    }
}

/// What the query says of the pages from `at`: protection, bytes from `at`
/// that have it; none if not committed.
fn query(at: usize) -> Option<(u32, usize)> {
    // SAFETY: plain data filled in by the query.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out pointer of the right size.
    let got = unsafe { VirtualQuery(at as *const _, &mut info, size_of_val(&info)) };
    if got == 0 || info.State != MEM_COMMIT {
        return None;
    }
    Some((info.Protect, info.BaseAddress as usize + info.RegionSize - at))
}

/// Puts a kept page in and forgets it (the stripe is held); its block's owe
/// is brought in first. `give_back`: the title's page gets its protection
/// back (not when its mapping is already another). `reader`: a reader
/// touched it (its MiB is eager again).
fn put(books: &mut Books, page: usize, give_back: bool, reader: bool) -> Option<Entry> {
    if books.pages.get(&page)?.owed {
        discharge(books, page * PAGE / BLOCK, if reader { n::IN_TOUCH } else { n::IN_LANDING });
    }
    let e = books.pages.remove(&page)?;
    let _busy = Busy::new();
    beside_index().remove(&(e.beside / PAGE));
    KEPT.fetch_sub(1, Ordering::Relaxed);
    if reader {
        touched(page * PAGE);
    }
    let verify = mode() == VERIFY;
    if verify {
        if !e.holds() {
            count(n::DIFFER, 1);
            note_once("a kept page's patch differs from what the landing put in", page);
        }
    } else if !e.apply() {
        count(n::UNPUT, 1);
    }
    count(n::PUT_BYTES, e.mask.iter().map(|w| u64::from(w.count_ones())).sum());
    TOTAL[0].fetch_add(1, Ordering::Relaxed);
    if e.old != 0 && give_back {
        let mut was = 0;
        // SAFETY: the title's committed page, given what it had.
        let done = unsafe { VirtualProtect((page * PAGE) as *const _, PAGE, e.old, &mut was) } != 0;
        if done && was != PAGE_NOACCESS {
            count(n::LOST, 1);
            note_once("a kept page was no longer no-access: something changed its protection without telling", page);
        }
    }
    Some(e)
}

/// Brings in `block`'s owe, if it has one (the stripe is held): the piece
/// is fetched (or its copy aside read), and what of it differs from the
/// copy's CPU side goes into the pages' patches and into the CPU side (on);
/// it is compared with what the landing fetched (verify). The pages stay
/// kept. `why` counts it.
fn discharge(books: &mut Books, block: usize, why: usize) {
    let Some(o) = books.owes.remove(&block) else {
        return;
    };
    let _busy = Busy::new();
    owed_index().remove(&(o.key, block));
    OWES.fetch_sub(1, Ordering::Relaxed);
    let mut bytes = vec![0u8; o.len];
    let began = std::time::Instant::now();
    let got = match &o.aside {
        Some(aside) => aside.read(&mut bytes),
        None => o.card.fetch(o.lo, &mut bytes),
    };
    count(why, 1);
    if why == n::IN_TOUCH {
        count(n::IN_BYTES, o.len as u64);
        count(n::IN_NS, began.elapsed().as_nanos() as u64);
        count(n::IN_ASIDE, u64::from(o.aside.is_some()));
    }
    let (first, last) = (o.title / PAGE, (o.title + o.len).div_ceil(PAGE));
    if !got {
        count(n::UNFETCHED, 1);
        note_once("an owed piece could not be fetched: its bytes stay as they were", first);
    }
    let on = lazy() == ON;
    let held = o.card.held();
    for page in first..last {
        let from = (page * PAGE).max(o.title);
        let to = ((page + 1) * PAGE).min(o.title + o.len);
        let Some(e) = books.pages.get_mut(&page) else {
            continue;
        };
        e.owed = false;
        if got && on {
            let i = from - o.title;
            // SAFETY: `bytes` is ours; the CPU side holds the copy's length
            // from `held`, and the piece lies in it; nothing else writes
            // these bytes of it while its pages are owed (see the file).
            unsafe { diff(e, from % PAGE, bytes.as_ptr().add(i), held.add(o.lo + i), to - from, true) };
        }
    }
    // (verify: a landing through the title's address merges newer bytes.)
    if got && !on && why != n::IN_LANDING {
        if let Some(v) = &o.verify {
            if v[..] == bytes[..] {
                count(n::V_SAME, 1);
            } else {
                count(n::V_DIFFER, 1);
                note_once("an owed piece fetched the lazy way differs from what the landing fetched", first);
            }
        }
    }
}

fn note_once(what: &'static str, page: usize) {
    static SAID: AtomicU64 = AtomicU64::new(0);
    let n = SAID.fetch_add(1, Ordering::Relaxed) + 1;
    if n.is_power_of_two() {
        tracing::warn!(n, at = format_args!("{:#x}", page * PAGE), "VICTORY_BACK_ON_TOUCH: {what}");
    }
}

/// Runs `then` with the stripes of the blocks of `[at, at + len)` held, in
/// order (all of them for a long range).
fn with_stripes<R>(at: usize, len: usize, then: impl FnOnce(&mut [MutexGuard<'static, Books>]) -> R) -> R {
    let (first, last) = (at / BLOCK, at.saturating_add(len).div_ceil(BLOCK));
    let mut stripes: Vec<usize> =
        if last - first >= STRIPES { (0..STRIPES).collect() } else { (first..last).map(|b| b % STRIPES).collect() };
    stripes.sort_unstable();
    stripes.dedup();
    let _busy = Busy::new();
    let mut held: Vec<MutexGuard<'static, Books>> = stripes.iter().map(|&i| lock(i)).collect();
    then(&mut held)
}

/// Puts in every kept page of `[at, at + len)` (`why` counted), with the
/// stripes of its blocks held while `then` runs (if given), so no landing
/// keeps a page of it in between.
fn release_then<R>(at: usize, len: usize, why: Why, give_back: bool, then: impl FnOnce() -> R) -> R {
    if len == 0 {
        return then();
    }
    let (from, to) = (at / PAGE, at.saturating_add(len).div_ceil(PAGE));
    with_stripes(at, len, |held| {
        for books in held.iter_mut() {
            if books.pages.is_empty() {
                continue;
            }
            let pages: Vec<usize> = books.pages.range(from..to).map(|(&p, _)| p).collect();
            for page in pages {
                if put(books, page, give_back, why.reader()).is_some() {
                    count(why.counter(), 1);
                }
            }
        }
        then()
    })
}

/// Puts in every kept page of `[at, at + len)` of title memory.
pub(crate) fn release(at: usize, len: usize, why: Why) {
    if KEPT.load(Ordering::Acquire) == 0 {
        return;
    }
    release_then(at, len, why, true, || ());
}

/// [`release`] where the title's addresses show other memory already: the
/// patches go in through our view, no protection is given back.
pub(crate) fn release_gone(at: usize, len: usize) {
    if KEPT.load(Ordering::Acquire) == 0 {
        return;
    }
    release_then(at, len, Why::Mapping, false, || ());
}

/// Puts in every kept page whose bytes lie in `[at, at + len)` of our own
/// views (a view of them mapped anew, or ours let go).
pub(crate) fn release_beside(at: usize, len: usize) {
    if KEPT.load(Ordering::Acquire) == 0 || len == 0 {
        return;
    }
    let pages: Vec<(usize, usize)> =
        beside_index().range(at / PAGE..at.saturating_add(len).div_ceil(PAGE)).map(|(&b, &t)| (b, t)).collect();
    for (b, page) in pages {
        let _busy = Busy::new();
        let mut books = lock(stripe_of(page));
        if books.pages.get(&page).is_some_and(|e| e.beside / PAGE == b) && put(&mut books, page, true, true).is_some() {
            count(n::BY_ALIAS, 1);
        }
    }
}

/// The kernel is about to read title memory `[at, at + len)` for the title.
pub fn kernel_reading(at: usize, len: usize) {
    release(at, len, Why::Kernel);
}

/// `VirtualProtect` for the guards. A kept page in the range is not put in
/// (`VICTORY_BACK_ON_TOUCH` phase 2: the guards are no reader): it stays
/// no-access and kept, and the protection asked for becomes the one it gets
/// back when it is put in ([`Entry::old`]); the other pages are changed as
/// asked, in runs. `old` says the first page's protection as the caller
/// would have found it (a kept page's own, not no-access). No page is kept
/// anew until the change is done (the stripes are held).
///
/// # Safety
/// `VirtualProtect`'s.
pub(crate) unsafe fn protect(at: *const core::ffi::c_void, len: usize, protection: u32, old: *mut u32) -> i32 {
    if !on() || len == 0 {
        // SAFETY: the caller's.
        return unsafe { VirtualProtect(at, len, protection, old) };
    }
    let (from, to) = (at as usize / PAGE, (at as usize).saturating_add(len).div_ceil(PAGE));
    with_stripes(at as usize, len, |held| {
        let mut kept: Vec<usize> = Vec::new();
        for books in held.iter() {
            if !books.pages.is_empty() {
                kept.extend(books.pages.range(from..to).map(|(&p, _)| p));
            }
        }
        if kept.is_empty() {
            // SAFETY: the caller's.
            return unsafe { VirtualProtect(at, len, protection, old) };
        }
        kept.sort_unstable();
        count(n::GUARDS_LEFT, kept.len() as u64);
        let mut first_old: Option<u32> = None;
        let mut all = true;
        let mut page = from;
        let mut k = 0;
        while page < to {
            if k < kept.len() && kept[k] == page {
                let e = held.iter_mut().find_map(|b| b.pages.get_mut(&page)).expect("kept, under the stripe");
                first_old.get_or_insert(e.old);
                e.old = protection;
                k += 1;
                page += 1;
                continue;
            }
            let end = kept.get(k).copied().unwrap_or(to);
            let mut was = 0;
            // SAFETY: the caller's range, the pages not kept.
            all &= unsafe { VirtualProtect((page * PAGE) as *const _, (end - page) * PAGE, protection, &mut was) } != 0;
            first_old.get_or_insert(was);
            page = end;
        }
        if !old.is_null() {
            // SAFETY: the caller's out pointer.
            unsafe { old.write(first_old.unwrap_or(0)) };
        }
        i32::from(all)
    })
}

/// A landing's piece (in one 64 KiB block), with the block's stripe held
/// from [`begin`] to [`Piece::finish`].
pub(crate) struct Piece {
    books: MutexGuard<'static, Books>,
    mode: u8,
    /// Whether new pages may be kept.
    keep: bool,
    /// Pages kept anew in this piece.
    new: Vec<usize>,
    /// (After the stripe: fields go in this order.)
    _busy: Busy,
}

/// A landing is about to put a piece into `[title, title + len)` (one 64
/// KiB block). `through` is our view's address of `title` when it is put
/// through one while no mapping change can come (`title_memory_reading` is
/// held), else none: then the block's kept pages are put in first, and the
/// piece is landed as before. `copy` is the copy it is landed from (its
/// address) and `parts` what of it is merged (offsets from `title`): the
/// block's owe is taken over if it is the same copy's and lies in them,
/// else brought in first. None if the switch is off or nothing is to be
/// kept.
pub(crate) fn begin(title: usize, len: usize, through: Option<usize>, copy: usize, parts: &[(usize, usize)]) -> Option<Piece> {
    let mode = mode();
    if mode == OFF || len == 0 {
        return None;
    }
    #[cfg(test)]
    {
        let r = *TEST_RANGE.lock().unwrap_or_else(|e| e.into_inner());
        if !(r.0..r.1).contains(&title) {
            return None;
        }
    }
    let block = title / BLOCK;
    if through.is_none() {
        release(title, len, Why::Landing);
        return None;
    }
    // (Looked at with the stripe held: who makes a page shown twice, or
    // hooks a heap, puts in what is kept there after that, under it.)
    let busy = Busy::new();
    let mut books = lock(block % STRIPES);
    if let Some(o) = books.owes.get(&block) {
        let inside = |(from, to): (usize, usize)| title + from <= o.title && o.title + o.len <= title + to;
        // (verify: this landing merges the newer bytes; nothing to compare.)
        if o.key == copy && copy != 0 && parts.iter().any(|&p| inside(p)) || lazy() == VERIFY {
            // Its merge compares what the card holds now with the CPU side
            // as it was before the owe: what both landings wrote goes in.
            drop_owe(&mut books, block);
            count(n::TAKEN_OVER, 1);
        } else {
            discharge(&mut books, block, n::IN_LANDING);
        }
    }
    let twice = crate::inplace::shown_twice(block, block + 1) || crate::heap_hooks::holds(title, len);
    if twice {
        count(n::TWICE, 1);
        let pages: Vec<usize> = books.pages.range(title / PAGE..(title + len).div_ceil(PAGE)).map(|(&p, _)| p).collect();
        for page in pages {
            if put(&mut books, page, true, true).is_some() {
                count(n::BY_ALIAS, 1);
            }
        }
        return None;
    }
    let keep = KEPT.load(Ordering::Relaxed) < most_pages();
    if !keep && books.pages.range(title / PAGE..(title + len).div_ceil(PAGE)).next().is_none() {
        count(n::FULL, 1);
        return None;
    }
    Some(Piece { books, mode, keep, new: Vec::new(), _busy: busy })
}

impl Piece {
    /// A part `[title, title + len)` within one 4 KiB page: what of `now`
    /// differs from `held` is kept (dwords where both are whole and aligned,
    /// else bytes, as [`crate::safecopy::merge`] stores them), and goes into
    /// `held` if the switch is on. `through` is our view's address of
    /// `title`. Returns the merge's counts if it was kept (nothing to store
    /// now), none if it is to be merged as before (verify keeps the books
    /// and merges too).
    ///
    /// # Safety
    /// `now` and `held` are `len` bytes of ours, as for the merge.
    pub(crate) unsafe fn part(
        &mut self,
        title: usize,
        through: usize,
        now: *const u8,
        held: *mut u8,
        len: usize,
    ) -> Option<crate::safecopy::Merged> {
        let page = title / PAGE;
        let off = title % PAGE;
        if !self.books.pages.contains_key(&page) {
            if !self.keep {
                return None;
            }
            self.books.pages.insert(page, Entry::new(through - off));
            beside_index().insert((through - off) / PAGE, page);
            KEPT.fetch_add(1, Ordering::Relaxed);
            EVER.store(true, Ordering::Release);
            self.new.push(page);
        } else if !self.new.contains(&page) {
            count(n::AGAIN, 1);
            TOTAL[1].fetch_add(1, Ordering::Relaxed);
        }
        let update = self.mode == ON;
        let e = self.books.pages.get_mut(&page).expect("just put there");
        // SAFETY: the caller's.
        let (new, dwords) = unsafe { diff(e, off, now, held, len, update) };
        if new > 0 {
            count(n::LANDED, 1);
        }
        update.then_some(crate::safecopy::Merged { new, dwords, there: true })
    }

    /// The pages kept anew are made no-access (one call for a run with one
    /// protection); those that cannot be are put in now.
    pub(crate) fn finish(mut self) {
        let new = std::mem::take(&mut self.new);
        let mut i = 0;
        while i < new.len() {
            let first = new[i];
            let mut end = i + 1;
            while end < new.len() && new[end] == new[end - 1] + 1 {
                end += 1;
            }
            match no_access(first, end - i) {
                Some((old, n)) => {
                    for page in first..first + n {
                        if let Some(e) = self.books.pages.get_mut(&page) {
                            e.old = old;
                        }
                    }
                    count(n::KEPT_NEW, n as u64);
                    i += n;
                }
                None => {
                    count(n::PROTECTION, 1);
                    put(&mut self.books, first, false, false);
                    i += 1;
                }
            }
        }
    }
}

/// Makes up to `pages` pages from `first` no-access, those of one
/// committed read-only or read-write run: their protection and how many.
fn no_access(first: usize, pages: usize) -> Option<(u32, usize)> {
    match query(first * PAGE) {
        Some((old, bytes)) if old == PAGE_READONLY || old == PAGE_READWRITE => {
            let n = pages.min(bytes / PAGE).max(1);
            let mut was = 0;
            // SAFETY: committed pages of a title view; the fault handler
            // gives each its protection back on a touch.
            let done = unsafe { VirtualProtect((first * PAGE) as *const _, n * PAGE, PAGE_NOACCESS, &mut was) } != 0;
            done.then_some((old, n))
        }
        _ => None,
    }
}

/// What of `now` differs from `held` in `[0, len)` goes into `e` from `off`
/// on (and into `held` if `update`). Returns blocks of 32 bytes with a new
/// byte, and dwords (or bytes) kept.
///
/// # Safety
/// `now` and `held` are `len` bytes of ours; `off + len` is in the page.
unsafe fn diff(e: &mut Entry, off: usize, now: *const u8, held: *mut u8, len: usize, update: bool) -> (u64, u64) {
    let (mut blocks, mut dwords) = (0u64, 0u64);
    let mut last_block = usize::MAX;
    let mut i = 0;
    while i < len {
        let at = off + i;
        if at % 4 != 0 || len - i < 4 {
            // SAFETY: inside both.
            let (x, y) = unsafe { (now.add(i).read_volatile(), held.add(i).read()) };
            if x != y {
                e.set(at, &[x]);
                if update {
                    // SAFETY: as above.
                    unsafe { held.add(i).write(x) };
                }
                dwords += 1;
                if at / 32 != last_block {
                    blocks += 1;
                    last_block = at / 32;
                }
            }
            i += 1;
            continue;
        }
        // SAFETY: 32 bytes inside both.
        if at % 32 == 0 && len - i >= 32 && !unsafe { crate::safecopy::differ(now.add(i), held.add(i), 32) } {
            i += 32;
            continue;
        }
        // SAFETY: a dword inside both.
        let (x, y) = unsafe { (now.add(i).cast::<u32>().read_unaligned(), held.add(i).cast::<u32>().read_unaligned()) };
        if x != y {
            e.set(at, &x.to_ne_bytes());
            if update {
                // SAFETY: as above.
                unsafe { held.add(i).cast::<u32>().write_unaligned(x) };
            }
            dwords += 1;
            if at / 32 != last_block {
                blocks += 1;
                last_block = at / 32;
            }
        }
        i += 4;
    }
    (blocks, dwords)
}

/// Per MiB of title memory: the last landing that wrote it, landings with
/// writes since a reader touched it, landings it stays eager, whether it is
/// GPU-only.
#[derive(Default)]
struct Region {
    seq: u64,
    quiet: u32,
    eager: u32,
    lazy: bool,
}

static REGIONS: Mutex<Option<HashMap<usize, Region>>> = Mutex::new(None);
/// Landings since the start ([`landing`]).
static SEQ: AtomicU64 = AtomicU64::new(0);

fn regions() -> MutexGuard<'static, Option<HashMap<usize, Region>>> {
    REGIONS.lock().unwrap_or_else(|e| e.into_inner())
}

/// A landing begins that lands flights up to submission `number`: ranges
/// they and earlier ones declared are no longer in the air.
pub(crate) fn landing(number: u64) {
    SEQ.fetch_add(1, Ordering::Relaxed);
    declared().retain(|d| d.0 > number);
}

/// The landing under way has a piece in title memory `title` flagged
/// written: whether its MiB is GPU-only (and the piece may be owed).
pub(crate) fn wants(title: usize) -> bool {
    let seq = SEQ.load(Ordering::Relaxed);
    let mut map = regions();
    let r = map.get_or_insert_with(HashMap::new).entry(title / REGION).or_default();
    if r.seq != seq {
        r.seq = seq;
        r.quiet = r.quiet.saturating_add(1);
        r.eager = r.eager.saturating_sub(1);
    }
    let lazy = r.quiet >= lazy_after() && r.eager == 0;
    if lazy && !r.lazy {
        count(n::PROMOTED, 1);
    }
    r.lazy = lazy;
    lazy
}

/// A reader touched a kept page at `at`: its MiB is eager again.
fn touched(at: usize) {
    if lazy() == OFF {
        return;
    }
    let mut map = regions();
    let Some(r) = map.as_mut().and_then(|m| m.get_mut(&(at / REGION))) else {
        return;
    };
    if r.lazy {
        count(n::DEMOTED, 1);
    }
    r.quiet = 0;
    r.lazy = false;
    r.eager = lazy_eager();
}

/// Why a piece was not owed.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// The switch, the piece, a view of ours: nothing to count.
    No,
    /// A submission in the air may write it.
    Air,
    /// Another copy owes its block.
    Other,
    /// Its pages could not be kept.
    Pages,
}

/// A piece `[lo, lo + len)` of `card` (address `key`) at title memory
/// `title`, flagged by the landing of flights up to submission `number`,
/// is owed instead of fetched (on), or besides (verify: `fetched` are the
/// bytes the landing fetched and merged). Within one 64 KiB block; the
/// caller has looked at the CPU side (nothing to go up there). On success
/// its pages are kept and no-access.
pub(crate) fn owe(card: Arc<dyn Card>, key: usize, lo: usize, title: usize, len: usize, number: u64, fetched: Option<&[u8]>) -> Result<(), Refused> {
    let lazy = lazy();
    if lazy == OFF || len == 0 || title / BLOCK != (title + len - 1) / BLOCK {
        return Err(Refused::No);
    }
    #[cfg(test)]
    let (_reading, beside) = {
        let r = *TEST_RANGE.lock().unwrap_or_else(|e| e.into_inner());
        if !(r.0..r.1).contains(&title) {
            return Err(Refused::No);
        }
        ((), title.wrapping_add(TEST_BESIDE.load(Ordering::Relaxed)))
    };
    // Until the pages are no-access no mapping change can come.
    #[cfg(not(test))]
    let (_reading, beside) = {
        let Some(reading) = crate::watch::title_memory_reading_now() else {
            return Err(Refused::No);
        };
        let Some(beside) = crate::inplace::beside(title, len) else {
            return Err(Refused::No);
        };
        (reading, beside)
    };
    let block = title / BLOCK;
    let (first, last) = (title / PAGE, (title + len).div_ceil(PAGE));
    let _busy = Busy::new();
    let mut books = lock(block % STRIPES);
    if crate::inplace::shown_twice(block, block + 1) || crate::heap_hooks::holds(title, len) {
        count(n::TWICE, 1);
        return Err(Refused::Pages);
    }
    let in_air = |from: usize, to: usize| declared().iter().any(|d| d.0 > number && d.1 == key && d.2 < to && from < d.3);
    if lazy == VERIFY && books.owes.contains_key(&block) {
        // (verify) This landing merged the newer bytes: the owe is made anew.
        drop_owe(&mut books, block);
    }
    if let Some(o) = books.owes.get_mut(&block) {
        if o.key != key {
            return Err(Refused::Other);
        }
        let (from, to) = (o.title.min(title), (o.title + o.len).max(title + len));
        // (The block's owe is in the books already, for submissions that
        // look: one that noted the range before this sees it.)
        if in_air(from, to) {
            return Err(Refused::Air);
        }
        // The card holds this landing's bytes of both, and nothing in the
        // air may write them: from the card.
        o.lo = from - (o.title - o.lo);
        o.len = to - from;
        o.title = from;
        o.aside = None;
        o.verify = None;
        for page in first..last {
            if !books.pages.contains_key(&page) {
                // (Owed pages are kept: a page of the new part not kept yet.)
                if keep_page(&mut books, page, beside + page * PAGE - title).is_err() {
                    // Fetched with what it owed: as if a landing came.
                    discharge(&mut books, block, n::IN_LANDING);
                    return Err(Refused::Pages);
                }
            }
            books.pages.get_mut(&page).expect("kept").owed = true;
        }
        count(n::OWED, 1);
        count(n::OWED_BYTES, len as u64);

        return Ok(());
    }
    if KEPT.load(Ordering::Relaxed) + (last - first) > most_pages() {
        count(n::FULL, 1);
        return Err(Refused::Pages);
    }
    // The pages: kept already, or kept anew and made no-access.
    let mut made: Vec<usize> = Vec::new();
    for page in first..last {
        if books.pages.contains_key(&page) {
            continue;
        }
        match keep_page(&mut books, page, beside + page * PAGE - title) {
            Ok(()) => made.push(page),
            Err(()) => {
                for page in made {
                    unkeep_page(&mut books, page);
                }
                return Err(Refused::Pages);
            }
        }
    }
    owed_index().insert((key, block));
    if in_air(title, title + len) {
        owed_index().remove(&(key, block));
        for page in made {
            unkeep_page(&mut books, page);
        }
        return Err(Refused::Air);
    }
    for page in first..last {
        books.pages.get_mut(&page).expect("kept").owed = true;
    }
    books.owes.insert(block, Owe { card, key, lo, title, len, aside: None, verify: fetched.map(Box::from) });
    OWES.fetch_add(1, Ordering::Relaxed);
    EVER.store(true, Ordering::Release);
    count(n::OWED, 1);
    count(n::OWED_BYTES, len as u64);

    Ok(())
}

/// Forgets `block`'s owe without fetching it (its pages stay kept).
fn drop_owe(books: &mut Books, block: usize) {
    let Some(o) = books.owes.remove(&block) else {
        return;
    };
    owed_index().remove(&(o.key, block));
    OWES.fetch_sub(1, Ordering::Relaxed);
    for page in o.title / PAGE..(o.title + o.len).div_ceil(PAGE) {
        if let Some(e) = books.pages.get_mut(&page) {
            e.owed = false;
        }
    }
}

/// Keeps `page` anew (no patch), made no-access.
fn keep_page(books: &mut Books, page: usize, beside: usize) -> Result<(), ()> {
    let (old, _) = no_access(page, 1).ok_or(())?;
    let mut e = Entry::new(beside);
    e.old = old;
    books.pages.insert(page, e);
    beside_index().insert(beside / PAGE, page);
    KEPT.fetch_add(1, Ordering::Relaxed);
    EVER.store(true, Ordering::Release);
    Ok(())
}

/// Undoes [`keep_page`].
fn unkeep_page(books: &mut Books, page: usize) {
    if let Some(e) = books.pages.remove(&page) {
        beside_index().remove(&(e.beside / PAGE));
        KEPT.fetch_sub(1, Ordering::Relaxed);
        let mut was = 0;
        // SAFETY: the page made no-access by `keep_page`, given back.
        unsafe { VirtualProtect((page * PAGE) as *const _, PAGE, e.old, &mut was) };
    }
}

/// Whether anything is owed now.
pub(crate) fn owes_any() -> bool {
    OWES.load(Ordering::Acquire) != 0
}

/// A submission (`number`) is being made that may write `ranges` (copy,
/// title address from, to) of copies in the card's memory, before anything
/// of it is sent: they are noted (the landing of an owe looks), and owes
/// of those ranges are copied aside (the drawing queue waits for the copy
/// before what is sent after this), or fetched now if there is no room.
pub(crate) fn declares(number: u64, ranges: &[(usize, usize, usize)]) {
    if lazy() == OFF || ranges.is_empty() {
        return;
    }
    // First noted, then the owes looked at (see the file).
    declared().extend(ranges.iter().map(|&(key, from, to)| (number, key, from, to)));
    if !owes_any() {
        return;
    }
    let mut blocks: Vec<usize> = Vec::new();
    {
        let owed = owed_index();
        for &(key, from, to) in ranges {
            if from < to {
                blocks.extend(owed.range((key, from / BLOCK)..(key, (to - 1) / BLOCK + 1)).map(|&(_, b)| b));
            }
        }
    }
    blocks.sort_unstable();
    blocks.dedup();
    if blocks.is_empty() {
        return;
    }
    // Copies aside, sent together: for each block, its owe's card and piece.
    let _busy = Busy::new();
    let mut asks: Vec<(usize, Arc<dyn Card>, usize, usize)> = Vec::new();
    for &block in &blocks {
        let books = lock(block % STRIPES);
        if let Some(o) = books.owes.get(&block).filter(|o| o.aside.is_none()) {
            asks.push((block, o.card.clone(), o.lo, o.len));
        }
    }
    let made = aside(&asks);
    for ((block, _, _, len), made) in asks.into_iter().zip(made) {
        let mut books = lock(block % STRIPES);
        match (made, books.owes.get_mut(&block)) {
            (Some(made), Some(o)) if o.aside.is_none() => {
                o.aside = Some(made);
                count(n::ASIDE, 1);
                count(n::ASIDE_BYTES, len as u64);
            }
            (None, Some(o)) if o.aside.is_none() => {
                discharge(&mut books, block, n::IN_FULL);
            }
            _ => {}
        }
    }
}

/// Copies aside of `asks` (block, card, offset, bytes), sent together.
fn aside(asks: &[(usize, Arc<dyn Card>, usize, usize)]) -> Vec<Option<Box<dyn Aside>>> {
    let mut out: Vec<Option<Box<dyn Aside>>> = Vec::with_capacity(asks.len());
    let mut sent: Vec<(usize, &windows::Win32::Graphics::Direct3D12::ID3D12Resource, usize, usize)> = Vec::new();
    for (i, (_, card, lo, len)) in asks.iter().enumerate() {
        match card.buffer() {
            Some(buffer) => {
                sent.push((i, buffer, *lo, *len));
                out.push(None);
            }
            None => out.push(card.aside_now(*lo, *len)),
        }
    }
    if !sent.is_empty() {
        let items: Vec<(&windows::Win32::Graphics::Direct3D12::ID3D12Resource, usize, usize)> =
            sent.iter().map(|s| (s.1, s.2, s.3)).collect();
        for (s, made) in sent.iter().zip(crate::host::owe_aside(&items)) {
            out[s.0] = made;
        }
    }
    out
}

/// The CPU side of copy `key` changes at title memory `runs` (from, to):
/// owes there are brought in first, so nothing older goes up over them.
pub(crate) fn side_changing(key: usize, runs: &[(usize, usize)]) {
    if !owes_any() {
        return;
    }
    let mut blocks: Vec<usize> = Vec::new();
    {
        let owed = owed_index();
        for &(from, to) in runs {
            if from < to {
                blocks.extend(owed.range((key, from / BLOCK)..(key, (to - 1) / BLOCK + 1)).map(|&(_, b)| b));
            }
        }
    }
    let _busy = Busy::new();
    for block in blocks {
        let mut books = lock(block % STRIPES);
        if books.owes.get(&block).is_some_and(|o| o.key == key) {
            discharge(&mut books, block, n::IN_SIDE);
        }
    }
}

/// For a landing that owes pieces (on): the notes a merge of them would
/// have made (their pages written beside the guards, through `copy`).
pub(crate) fn noted(notes: &mut super::Notes, title: usize, len: usize, copy: *const crate::shadow::Shadow) {
    for page in title / PAGE..(title + len).div_ceil(PAGE) {
        if notes.pages.last() != Some(&page) {
            notes.pages.push(page);
        }
    }
    notes.spans.push((title, len));
    notes.landed.push((title / BLOCK, copy));
    TOTAL[2].fetch_add(len as u64, Ordering::Relaxed);
}

/// The guards' handler asks this first: an access to a kept page puts its
/// patch in (on), gives its protection back, and the access is made again.
/// Whether the fault was one of these.
///
/// # Safety
/// The exception being dispatched.
pub(crate) unsafe fn fault(info: *mut windows_sys::Win32::System::Diagnostics::Debug::EXCEPTION_POINTERS) -> bool {
    use windows_sys::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, NTSTATUS};
    if !EVER.load(Ordering::Acquire) || BUSY.with(|b| b.get()) {
        return false;
    }
    // SAFETY: the caller's.
    let r = unsafe { &*(*info).ExceptionRecord };
    if r.ExceptionCode != EXCEPTION_ACCESS_VIOLATION as NTSTATUS || r.NumberParameters < 2 {
        return false;
    }
    let (write, at) = (r.ExceptionInformation[0] == 1, r.ExceptionInformation[1]);
    let page = at / PAGE;
    let began = std::time::Instant::now();
    let busy = Busy::new();
    let mut books = lock(stripe_of(page));
    if put(&mut books, page, true, true).is_some() {
        drop(books);
        drop(busy);
        let title = crate::loadmeter::title_range();
        let by_title = (title.0..title.1).contains(&(r.ExceptionAddress as usize));
        count(if by_title { n::FAULT_TITLE } else { n::FAULT_OURS }, 1);
        count(n::FAULT_NS, began.elapsed().as_nanos() as u64);
        return true;
    }
    drop(books);
    drop(busy);
    // Given back by another thread since this one faulted: a read goes on.
    // (A write is the guards' to look at: the page is what they made it.)
    // (A read fault on a page readable now can only be made again: its
    // protection changed since it faulted.)
    if !write && query(at).is_some_and(|q| q.0 == PAGE_READONLY || q.0 == PAGE_READWRITE) {
        count(n::RACED, 1);
        return true;
    }
    false
}

/// For the frame-rate line.
pub(crate) fn log(frames: f64) {
    let mode = mode();
    if mode == OFF {
        return;
    }
    let c: Vec<u64> = COUNTS.iter().map(|c| c.swap(0, Ordering::Relaxed)).collect();
    let f = |i: usize| c[i] as f64 / frames;
    let mb = |pages: f64| pages * PAGE as f64 / (1 << 20) as f64;
    let faults = c[n::FAULT_TITLE] + c[n::FAULT_OURS];
    let told = c[n::BY_GUARDS] + c[n::BY_KERNEL] + c[n::BY_MAPPING] + c[n::BY_ALIAS] + c[n::BY_LANDING] + c[n::BY_BESIDE];
    let kept = KEPT.load(Ordering::Relaxed);
    tracing::info!(
        "back on touch per frame (VICTORY_BACK_ON_TOUCH={}): pages written by shaders beside the guards {:.0}, kept anew {:.0} \
         ({:.1} MB), landed in again while kept {:.0} ({:.1} MB of stores never made); put in on a touch {:.1} ({:.0} by the title's \
         code, {:.0} by ours; {:.2} MB; {:.3} ms in the faults); put in when told {:.1} (guards {:.1}, kernel {:.1}, mapping {:.1}, \
         another view {:.1}, a landing not kept {:.1}); kept pages left kept by the guards' protection changes {:.1}; {} pages kept now \
         ({:.0} MB, never touched since kept); not kept: shown \
         twice {:.1}, over the most {:.1}, protection {:.1}; {:.2} MB put in (or verified); read faults raced {}; verify: lost \
         {} (must be 0), differ {} (must be 0); unput {}; since the start {} put in, {} landed again untouched",
        ["0", "1", "verify"][mode as usize],
        f(n::LANDED),
        f(n::KEPT_NEW),
        mb(f(n::KEPT_NEW)),
        f(n::AGAIN),
        mb(f(n::AGAIN)),
        faults as f64 / frames,
        f(n::FAULT_TITLE),
        f(n::FAULT_OURS),
        mb(faults as f64 / frames),
        c[n::FAULT_NS] as f64 / frames / 1e6,
        told as f64 / frames,
        f(n::BY_GUARDS),
        f(n::BY_KERNEL),
        f(n::BY_MAPPING),
        f(n::BY_ALIAS),
        f(n::BY_LANDING) + f(n::BY_BESIDE),
        f(n::GUARDS_LEFT),
        kept,
        mb(kept as f64),
        f(n::TWICE),
        f(n::FULL),
        f(n::PROTECTION),
        f(n::PUT_BYTES) / (1 << 20) as f64,
        c[n::RACED],
        c[n::LOST],
        c[n::DIFFER],
        c[n::UNPUT],
        TOTAL[0].load(Ordering::Relaxed),
        TOTAL[1].load(Ordering::Relaxed),
    );
    let lazy = lazy();
    if lazy != OFF {
        let (gpu_only, eager) = regions().as_ref().map_or((0, 0), |m| {
            let seq = SEQ.load(Ordering::Relaxed);
            // (Of MiB written in the last 64 landings.)
            m.values().filter(|r| r.seq + 64 >= seq).fold((0, 0), |(a, b), r| if r.lazy { (a + 1, b) } else { (a, b + 1) })
        });
        let mbs = |bytes: f64| bytes / (1 << 20) as f64;
        tracing::info!(
            "lazy fetch per frame (VICTORY_BACK_LAZY={}): pieces owed {:.1} ({:.2} MB {}); not owed though GPU-only: in the air {:.1}, \
             the CPU side's {:.1}, another copy's {:.1}, pages {:.1}; brought in on a touch {:.2} ({:.3} MB, {:.3} ms waited, {:.2} \
             from a copy aside), taken over by a landing {:.1}, fetched for a landing {:.2}, for the CPU side {:.2}, for want of room \
             aside {:.2}; copied aside {:.1} ({:.2} MB); MiB GPU-only {} and eager {} (written lately), became GPU-only {:.2}, back \
             to eager {:.2}; {} owed now; verify: same {}, differ {} (must be 0), lost {} (must be 0); unfetched {} (must be 0); since \
             the start {:.0} MB not fetched",
            ["0", "1", "verify"][lazy as usize],
            f(n::OWED),
            mbs(f(n::OWED_BYTES)),
            if lazy == ON { "not fetched" } else { "fetched too" },
            f(n::NOT_AIR),
            f(n::NOT_SIDE),
            f(n::NOT_OTHER),
            f(n::NOT_PAGES),
            f(n::IN_TOUCH),
            mbs(f(n::IN_BYTES)),
            c[n::IN_NS] as f64 / frames / 1e6,
            f(n::IN_ASIDE),
            f(n::TAKEN_OVER),
            f(n::IN_LANDING),
            f(n::IN_SIDE),
            f(n::IN_FULL),
            f(n::ASIDE),
            mbs(f(n::ASIDE_BYTES)),
            gpu_only,
            eager,
            f(n::PROMOTED),
            f(n::DEMOTED),
            OWES.load(Ordering::Relaxed),
            c[n::V_SAME],
            c[n::V_DIFFER],
            c[n::LOST],
            c[n::UNFETCHED],
            mbs(TOTAL[2].load(Ordering::Relaxed) as f64),
        );
    }
    if mode == VERIFY || lazy == VERIFY {
        audit();
    }
}

/// Counts a piece not owed though its MiB is GPU-only (`why`).
pub(crate) fn refused(why: &Refused) {
    match why {
        Refused::Air => count(n::NOT_AIR, 1),
        Refused::Other => count(n::NOT_OTHER, 1),
        Refused::Pages => count(n::NOT_PAGES, 1),
        Refused::No => {}
    }
}

/// Counts a piece not owed for the CPU side's bytes there.
pub(crate) fn refused_side() {
    count(n::NOT_SIDE, 1);
}

/// (verify) Up to 512 kept pages are looked at: each must still be
/// no-access (else something read it without telling: lost).
fn audit() {
    let mut looked = 0;
    for i in 0..STRIPES {
        let books = lock(i);
        // (Owed pages first: what lazy fetch would have missed.)
        let owed = books.pages.iter().filter(|(_, e)| e.owed).take(8);
        let rest = books.pages.iter().filter(|(_, e)| !e.owed).take(8);
        for (&page, e) in owed.chain(rest) {
            if e.old != 0 && query(page * PAGE).is_some_and(|q| q.0 != PAGE_NOACCESS) {
                count(n::LOST, 1);
                note_once("a kept page was found readable at the audit", page);
            }
            looked += 1;
        }
        if looked >= 512 {
            break;
        }
    }
}

#[cfg(test)]
mod tests;
