//! Whether leaving the write-combined parts of mixed copies out of the copy-back
//! (`VICTORY_WC_SUBRANGE_NO_BACK=1`, [`crate::shadow::wc_subrange_mode`]) would change
//! anything the CPU sees: `VICTORY_WC_SUBRANGE_NO_BACK=verify`.
//!
//! In that mode nothing is left out: every declared range is copied back as before, so the
//! run's picture is the exact one. What the switch would have left out is noted instead:
//! each merge into title memory that lands bytes in a write-combined part the switch would
//! not have copied back counts those bytes (an upper bound: the merge's span from its first
//! to its last changed byte, or the 4 KiB page a landing put new bytes into), and their pages
//! are made no-access. The first touch of such a page by anything but our own landing opens
//! it again and charges the bytes changed in it since it was watched to who touched it:
//!
//! - the title's code reading it: it would have read older bytes (stale results);
//! - the title's code writing it: the page would go up whole from title memory and put the
//!   older bytes over what shaders wrote on the card;
//! - our code reading or writing it (a refresh of another copy, a fill, a kernel call).
//!
//! The switch is exact only if all of those stay 0. Bytes in pages that could not be watched
//! (a block the guards hold, the first page of a 64 KiB block, whose protection the guards
//! take for the whole block) or whose protection something else changed before a touch
//! ("lost") are unknown, and must be 0 too for the run to prove it. Not seen: reads through
//! another view of the same pages, the card's, and the kernel's (a call given such an address
//! fails instead of faulting); a touch in the moment our own landing has a page open.
//! Ported as a check for ProjectLeonida/mandy 51fbf718b / f85d1790a (`LEONIDA_WC_SUBRANGE_NO_BACK`).

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use windows_sys::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, NTSTATUS};
use windows_sys::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, EXCEPTION_CONTINUE_EXECUTION, EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS,
};
use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_NOACCESS, VirtualProtect, VirtualQuery};

const PAGE: usize = 4096;
const BLOCK: usize = 64 << 10;

/// `VICTORY_WC_SUBRANGE_NO_BACK=verify`.
pub(crate) fn on() -> bool {
    crate::shadow::wc_subrange_mode() == 2
}

/// A watched page: the protection it had, the bytes changed in it since it was watched, and
/// whether our landing has it open right now.
struct Page {
    old: u32,
    bytes: u64,
    open: bool,
}

static KEPT: Mutex<BTreeMap<usize, Page>> = Mutex::new(BTreeMap::new());
static ANY: AtomicBool = AtomicBool::new(false);

/// Bytes, since the last frame-rate line ([`n`]) and since the start (`TOTAL`).
mod n {
    pub(super) const CHANGED: usize = 0;
    pub(super) const TITLE_READ: usize = 1;
    pub(super) const TITLE_WRITTEN: usize = 2;
    pub(super) const OURS_READ: usize = 3;
    pub(super) const OURS_WRITTEN: usize = 4;
    pub(super) const UNWATCHED: usize = 5;
    pub(super) const LOST: usize = 6;
    pub(super) const COUNT: usize = 7;
}
static COUNTS: [AtomicU64; n::COUNT] = [const { AtomicU64::new(0) }; n::COUNT];
static TOTAL: [AtomicU64; n::COUNT] = [const { AtomicU64::new(0) }; n::COUNT];

fn count(which: usize, by: u64) {
    if by > 0 {
        COUNTS[which].fetch_add(by, Ordering::Relaxed);
        TOTAL[which].fetch_add(by, Ordering::Relaxed);
    }
}

fn kept() -> std::sync::MutexGuard<'static, BTreeMap<usize, Page>> {
    KEPT.lock().unwrap_or_else(|e| e.into_inner())
}

/// The protection of the committed page at `at`; none if it is not committed.
fn protection(at: usize) -> Option<u32> {
    // SAFETY: plain data filled in by the query.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out pointer of the right size.
    let got = unsafe { VirtualQuery(at as *const _, &mut info, size_of_val(&info)) };
    (got != 0 && info.State == MEM_COMMIT).then_some(info.Protect)
}

fn protect(page: usize, to: u32) -> bool {
    let mut was = 0;
    // SAFETY: a committed page of title memory (callers checked), given a protection the
    // fault handler below undoes on the first touch, or the one it had.
    unsafe { VirtualProtect((page * PAGE) as *const _, PAGE, to, &mut was) != 0 }
}

/// A merge put bytes the switch would have left on the card into `[at, at + len)` of title
/// memory: counted, and their pages watched; with `later` from the [`landed`] that ends the
/// landing writing them (more of it may go into the same pages first).
pub(crate) fn merged(at: usize, len: usize, later: bool) {
    if len == 0 {
        return;
    }
    install();
    count(n::CHANGED, len as u64);
    let mut kept = kept();
    let end = at + len;
    let mut page = at / PAGE;
    while page * PAGE < end {
        let bytes = ((page + 1) * PAGE).min(end) - (page * PAGE).max(at);
        if let Some(p) = kept.get_mut(&page) {
            p.bytes += bytes as u64;
        } else if page % (BLOCK / PAGE) == 0 || crate::watch::guarded(page * PAGE, page * PAGE + PAGE) {
            count(n::UNWATCHED, bytes as u64);
        } else {
            match protection(page * PAGE) {
                Some(old) if old != PAGE_NOACCESS && later => {
                    kept.insert(page, Page { old, bytes: bytes as u64, open: true });
                    ANY.store(true, Ordering::Relaxed);
                }
                Some(old) if old != PAGE_NOACCESS && protect(page, PAGE_NOACCESS) => {
                    kept.insert(page, Page { old, bytes: bytes as u64, open: false });
                    ANY.store(true, Ordering::Relaxed);
                }
                _ => count(n::UNWATCHED, bytes as u64),
            }
        }
        page += 1;
    }
}

/// Our landing is about to write `[at, at + len)` through the title's own address
/// (`crate::watch::landing`): watched pages there are opened until [`landed`].
pub(crate) fn landing(at: usize, len: usize) {
    if !ANY.load(Ordering::Relaxed) || len == 0 {
        return;
    }
    let mut kept = kept();
    let pages: Vec<usize> = kept.range(at / PAGE..(at + len).div_ceil(PAGE)).filter(|(_, p)| !p.open).map(|(&k, _)| k).collect();
    for page in pages {
        let Some(p) = kept.get_mut(&page) else { continue };
        if protection(page * PAGE) == Some(PAGE_NOACCESS) && protect(page, p.old) {
            p.open = true;
        } else {
            let bytes = p.bytes;
            kept.remove(&page);
            count(n::LOST, bytes);
        }
    }
}

/// Our landing's bytes are in `[at, at + len)`: the pages [`landing`] opened are watched again.
pub(crate) fn landed(at: usize, len: usize) {
    if !ANY.load(Ordering::Relaxed) || len == 0 {
        return;
    }
    let mut kept = kept();
    let pages: Vec<usize> = kept.range(at / PAGE..(at + len).div_ceil(PAGE)).filter(|(_, p)| p.open).map(|(&k, _)| k).collect();
    for page in pages {
        let Some(p) = kept.get_mut(&page) else { continue };
        match protection(page * PAGE) {
            Some(now) if now != PAGE_NOACCESS && protect(page, PAGE_NOACCESS) => {
                p.old = now;
                p.open = false;
            }
            _ => {
                let bytes = p.bytes;
                kept.remove(&page);
                count(n::LOST, bytes);
            }
        }
    }
}

/// Where our own code lies: from, to.
fn ours() -> (usize, usize) {
    static OURS: std::sync::OnceLock<(usize, usize)> = std::sync::OnceLock::new();
    *OURS.get_or_init(|| {
        use windows_sys::Win32::System::LibraryLoader::{
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, GetModuleHandleExW,
        };
        const FLAGS: u32 = GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        let mut module = std::ptr::null_mut();
        // SAFETY: an address of ours, and room for the answer.
        if unsafe { GetModuleHandleExW(FLAGS, ours as *const u16, &mut module) } == 0 {
            return (0, 0);
        }
        let base = module as usize;
        // SAFETY: a loaded image's headers: e_lfanew at 0x3c, and in the
        // optional header (24 bytes after the signature) SizeOfImage at 56.
        let size = unsafe {
            let nt = base + std::ptr::read_unaligned((base + 0x3c) as *const u32) as usize;
            std::ptr::read_unaligned((nt + 24 + 56) as *const u32) as usize
        };
        (base, base + size)
    })
}

fn install() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        ours();
        // SAFETY: the handler only acts on the pages kept here.
        unsafe { AddVectoredExceptionHandler(1, Some(on_fault)) };
    });
}

unsafe extern "system" fn on_fault(info: *mut EXCEPTION_POINTERS) -> i32 {
    // SAFETY: the system passes the exception being dispatched.
    let r = unsafe { &*(*info).ExceptionRecord };
    if r.ExceptionCode != EXCEPTION_ACCESS_VIOLATION as NTSTATUS || r.NumberParameters < 2 || !ANY.load(Ordering::Relaxed) {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    let (write, at) = (r.ExceptionInformation[0] == 1, r.ExceptionInformation[1]);
    let mut kept = kept();
    let page = at / PAGE;
    match kept.get(&page) {
        Some(p) if !p.open => {}
        _ => return EXCEPTION_CONTINUE_SEARCH,
    }
    let Some(p) = kept.remove(&page) else {
        return EXCEPTION_CONTINUE_SEARCH;
    };
    if !protect(page, p.old) {
        count(n::LOST, p.bytes);
        return EXCEPTION_CONTINUE_SEARCH;
    }
    drop(kept);
    let (from, to) = ours();
    let by_us = (from..to).contains(&(r.ExceptionAddress as usize));
    count(
        match (by_us, write) {
            (false, false) => n::TITLE_READ,
            (false, true) => n::TITLE_WRITTEN,
            (true, false) => n::OURS_READ,
            (true, true) => n::OURS_WRITTEN,
        },
        p.bytes,
    );
    EXCEPTION_CONTINUE_EXECUTION
}

/// For the frame-rate line.
pub(crate) fn log(frames: f64) {
    if !on() {
        return;
    }
    // Watched pages whose protection something else changed since: their touches are not seen.
    let waiting = {
        let mut kept = kept();
        let lost: Vec<usize> = kept.iter().filter(|&(&k, p)| !p.open && protection(k * PAGE) != Some(PAGE_NOACCESS)).map(|(&k, _)| k).collect();
        for page in lost {
            if let Some(p) = kept.remove(&page) {
                count(n::LOST, p.bytes);
            }
        }
        (kept.len(), kept.values().map(|p| p.bytes).sum::<u64>())
    };
    let c: Vec<u64> = COUNTS.iter().map(|c| c.swap(0, Ordering::Relaxed)).collect();
    let t: Vec<u64> = TOTAL.iter().map(|c| c.load(Ordering::Relaxed)).collect();
    let touched = t[n::TITLE_READ] + t[n::TITLE_WRITTEN] + t[n::OURS_READ] + t[n::OURS_WRITTEN];
    let unknown = t[n::UNWATCHED] + t[n::LOST];
    tracing::info!(
        "write-combined parts VICTORY_WC_SUBRANGE_NO_BACK would leave on the card (verify, all copied back): {:.2} MB a frame merged; \
         bytes the CPU touched first, a frame: title read {:.0}, title written {:.0}, ours read {:.0}, ours written {:.0}; \
         unknown {:.0} unwatchable, {:.0} lost. Since the start: {} B merged, {touched} B touched ({} title read, {} title written, \
         {} ours read, {} ours written), {unknown} B unknown; {} pages ({} B) watched now. Exact only if touched and unknown are 0: {}",
        c[n::CHANGED] as f64 / frames / 1e6,
        c[n::TITLE_READ] as f64 / frames,
        c[n::TITLE_WRITTEN] as f64 / frames,
        c[n::OURS_READ] as f64 / frames,
        c[n::OURS_WRITTEN] as f64 / frames,
        c[n::UNWATCHED] as f64 / frames,
        c[n::LOST] as f64 / frames,
        t[n::CHANGED],
        t[n::TITLE_READ],
        t[n::TITLE_WRITTEN],
        t[n::OURS_READ],
        t[n::OURS_WRITTEN],
        waiting.0,
        waiting.1,
        if touched == 0 && unknown == 0 { "so far yes" } else { "NO" },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A watched page charges the bytes merged into it to its first touch, and a landing that
    /// opens and closes it again is not a touch.
    #[test]
    fn touches_are_charged_to_their_kind() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        // SAFETY: a fresh allocation of ours, freed at the end.
        let base = unsafe { VirtualAlloc(std::ptr::null(), 4 * BLOCK, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert_ne!(base, 0);
        let at = base + BLOCK + PAGE; // not a block's first page
        let before = TOTAL.each_ref().map(|c| c.load(Ordering::Relaxed));
        merged(at + 16, 64, false);
        assert_eq!(protection(at), Some(PAGE_NOACCESS));
        // Our landing writes it: opened, then watched again, no touch.
        landing(at, PAGE);
        // SAFETY: the page is open now.
        unsafe { (at as *mut u32).write_volatile(7) };
        landed(at, PAGE);
        assert_eq!(protection(at), Some(PAGE_NOACCESS));
        merged(at + 128, 32, false);
        // A read by code in this image (the test): ours.
        // SAFETY: committed memory; the handler opens it.
        let v = unsafe { (at as *const u32).read_volatile() };
        assert_eq!(v, 7);
        assert_eq!(protection(at), Some(PAGE_READWRITE));
        let after = TOTAL.each_ref().map(|c| c.load(Ordering::Relaxed));
        assert_eq!(after[n::OURS_READ] - before[n::OURS_READ], 96);
        // A block's first page is not watched: unknown.
        merged(base + 2 * BLOCK, 8, false);
        let last = TOTAL.each_ref().map(|c| c.load(Ordering::Relaxed));
        assert_eq!(last[n::UNWATCHED] - after[n::UNWATCHED], 8);
        assert_eq!(protection(base + 2 * BLOCK), Some(PAGE_READWRITE));
        // SAFETY: ours.
        unsafe { VirtualFree(base as *mut _, 0, MEM_RELEASE) };
    }
}
