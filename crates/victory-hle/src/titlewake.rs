//! `VICTORY_TITLE_WAKE=1` (default off; ghidra-thin 5.A): the title's sleeps
//! that wait for one of its fences become waits that end when a fence moves.
//!
//! Four call sites (5-byte `call`s, each checked before it is changed):
//!
//! - 0x144fb0c22, the frame-end loop of 0x144fb0ad0 (flag 1, the render
//!   thread's wait for the previous present's token): `call 0x144fb0e90`
//!   (= Sleep(0)) after a monitorx/mwaitx pair that the layer turns into
//!   nops, so on the PC it spins a processor.
//! - 0x144fb0d8e, the same function's flag-0 loop: `call 0x14092eca0`
//!   (Sleep(1), `mov ecx,1` before it).
//! - 0x140004b01 and 0x140031ce3, the chunk loops of 0x1400049b0 and its
//!   twin (no reusable chunk: flush, Sleep(1), scan again).
//!
//! In both loops of 0x144fb0ad0, RDI holds the address of the fence's value
//! (our `Fence.value`, handed out as its GPU address), RSI the value wanted,
//! R12 the comparison and R14 its context (0 for the plain one). The call is
//! replaced by a tail jump to [`frame_wait`] with those four in the argument
//! registers: with the plain comparison (R14 = 0, R12 = 0x14010a330, whose
//! inline form in the same function is `(value - wanted) & 1<<55 == 0`) it
//! returns at once if the value is there (or -1, the device-lost value the
//! title handles), otherwise waits on the value's address with
//! `WaitOnAddress(.., 1 ms)`; any other comparison keeps the title's own
//! Sleep. `fence::set` and `fence::written` wake that address.
//!
//! The chunk sites wait on `victory_gpu::fence::FENCES_MOVED`, bumped at
//! every move of any fence: a thread returns at once if the counter moved
//! since its last return (a fence moved after it last looked), otherwise it
//! waits for the next move or 1 ms.
//!
//! Exact: the title re-reads its condition after each call (the value, or the
//! free list), so only how long the call takes changes, never what it
//! decides. `WaitOnAddress` compares before sleeping atomically with respect
//! to `WakeByAddress*`, so a move between our read and the wait is not lost;
//! the 1 ms time-out bounds a move that wakes nobody (no worse than the
//! Sleep(1) it replaces). The frame-end site was Sleep(0): there the wait
//! can now take up to 1 ms past a move that does not wake (none known).
//!
//! The meter (always with the switch, a line a second): per frame, calls
//! and their ms at each site.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use victory_loader::callhook;

/// Where the title's image was meant to load.
const PREFERRED: usize = 0x1_4000_0000;
/// The frame-end sites, the thunk each calls, and the plain comparison.
const FRAME_SITES: [(usize, usize); 2] = [(0x04fb_0c22, 0x04fb_0e90), (0x04fb_0d8e, 0x0092_eca0)];
const PLAIN_COMPARE: usize = 0x0010_a330;
/// The chunk sites (`mov ecx,1; call 0x14092eca0`).
const CHUNK_SITES: [usize; 2] = [0x0000_4b01, 0x0003_1ce3];
const SLEEP: usize = 0x0092_eca0;
/// mov rcx,rdi; mov rdx,rsi; mov r8,r12; mov r9,r14.
const FRAME_PRELUDE: [u8; 12] = [0x48, 0x89, 0xF9, 0x48, 0x89, 0xF2, 0x4D, 0x89, 0xE0, 0x4D, 0x89, 0xF1];

static BASE: AtomicUsize = AtomicUsize::new(0);
/// Per site (c22, d8e, 4b01, 1ce3): calls, microseconds, calls that returned
/// at once (value there / counter moved), calls left to the title's Sleep.
static METER: [[AtomicU64; 4]; 4] = [const { [const { AtomicU64::new(0) }; 4] }; 4];

thread_local! {
    /// The moves counter as this thread last returned with it.
    static LAST: Cell<u64> = const { Cell::new(u64::MAX) };
}

pub fn on() -> bool {
    std::env::var_os("VICTORY_TITLE_WAKE").is_some_and(|v| v == "1")
}

/// Whether `value` meets `wanted` by the title's plain comparison (or is
/// the device-lost value -1, which the title handles itself).
pub fn reached(value: u64, wanted: u64) -> bool {
    value == u64::MAX || value.wrapping_sub(wanted) & (1 << 55) == 0
}

fn sleep(ms: u32) {
    // SAFETY: plain Sleep.
    unsafe { windows_sys::Win32::System::Threading::Sleep(ms) };
}

/// Waits on `at` while it holds `seen`, at most 1 ms.
fn wait_on(at: *const u64, seen: u64) {
    // SAFETY: `at` is a live u64 (a fence value or our counter).
    unsafe { windows_sys::Win32::System::Threading::WaitOnAddress(at.cast(), (&raw const seen).cast(), 8, 1) };
}

/// One frame-end wait: see the module.
fn frame_wait(site: usize, at: *const u64, wanted: u64, compare: usize, context: usize, fallback_ms: u32) {
    let start = std::time::Instant::now();
    let m = &METER[site];
    m[0].fetch_add(1, Ordering::Relaxed);
    if context != 0 || compare != BASE.load(Ordering::Relaxed) + PLAIN_COMPARE {
        m[3].fetch_add(1, Ordering::Relaxed);
        sleep(fallback_ms);
    } else {
        // SAFETY: the fence's value, which the title just read at this address.
        let value = unsafe { (*at.cast::<AtomicU64>()).load(Ordering::Acquire) };
        if reached(value, wanted) {
            m[2].fetch_add(1, Ordering::Relaxed);
        } else {
            wait_on(at, value);
        }
    }
    m[1].fetch_add(start.elapsed().as_micros() as u64, Ordering::Relaxed);
}

extern "system" fn frame_end_spin(at: *const u64, wanted: u64, compare: usize, context: usize) {
    frame_wait(0, at, wanted, compare, context, 0);
}

extern "system" fn frame_end_sleep(at: *const u64, wanted: u64, compare: usize, context: usize) {
    frame_wait(1, at, wanted, compare, context, 1);
}

/// One chunk-loop wait: see the module.
fn chunk_wait(site: usize) {
    let start = std::time::Instant::now();
    let m = &METER[site];
    m[0].fetch_add(1, Ordering::Relaxed);
    let moves = &victory_gpu::fence::FENCES_MOVED;
    let now = moves.load(Ordering::Acquire);
    if LAST.with(Cell::get) != now {
        m[2].fetch_add(1, Ordering::Relaxed);
        LAST.with(|l| l.set(now));
    } else {
        wait_on(moves.as_ptr(), now);
        LAST.with(|l| l.set(moves.load(Ordering::Acquire)));
    }
    m[1].fetch_add(start.elapsed().as_micros() as u64, Ordering::Relaxed);
}

extern "system" fn chunk_wait_a() {
    chunk_wait(2);
}

extern "system" fn chunk_wait_b() {
    chunk_wait(3);
}

fn line_thread() {
    let _ = std::thread::Builder::new().name("victory-title-wake".into()).spawn(|| {
        let mut frame = victory_gpu::frame::current();
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let now = victory_gpu::frame::current();
            let frames = now.saturating_sub(frame).max(1) as f64;
            frame = now;
            let m: Vec<[f64; 4]> =
                METER.iter().map(|s| [0, 1, 2, 3].map(|k| s[k].swap(0, Ordering::Relaxed) as f64 / frames)).collect();
            tracing::info!(
                "title wake per frame over {frames:.0} frames (VICTORY_TITLE_WAKE=1): frame-end 0x144fb0c22 {:.2} calls ({:.2} ms, {:.2} already there, \
                 {:.2} other comparison), 0x144fb0d8e {:.2} ({:.2} ms, {:.2}, {:.2}); chunk loops 0x140004b01 {:.2} ({:.2} ms, {:.2} fence moved since), \
                 0x140031ce3 {:.2} ({:.2} ms, {:.2})",
                m[0][0], m[0][1] / 1e3, m[0][2], m[0][3], m[1][0], m[1][1] / 1e3, m[1][2], m[1][3],
                m[2][0], m[2][1] / 1e3, m[2][2], m[3][0], m[3][1] / 1e3, m[3][2],
            );
        }
    });
}

/// Installs `VICTORY_TITLE_WAKE=1`; whether the chunk sites were taken (the
/// chunk meter then leaves them alone).
///
/// # Safety
/// `base` is the title's mapped image, and no title code runs yet.
pub unsafe fn install(base: usize) -> bool {
    if !on() {
        return false;
    }
    BASE.store(base, Ordering::Relaxed);
    victory_gpu::fence::keep_moves();
    let frame: [extern "system" fn(*const u64, u64, usize, usize); 2] = [frame_end_spin, frame_end_sleep];
    for (&(site, target), to) in FRAME_SITES.iter().zip(frame) {
        // SAFETY: the caller's promise; `replace_call` checks the call.
        match unsafe { callhook::replace_call(base + site, base + target, &FRAME_PRELUDE, to as usize) } {
            Ok(()) => tracing::info!(at = format_args!("{:#x}", PREFERRED + site), "title wake: frame-end sleep now waits on the fence value"),
            Err(e) => tracing::warn!(error = %e, "title wake: frame-end site not changed: the bytes differ (another build?)"),
        }
    }
    let chunk: [extern "system" fn(); 2] = [chunk_wait_a, chunk_wait_b];
    let mut taken = false;
    for (&site, to) in CHUNK_SITES.iter().zip(chunk) {
        // SAFETY: as above.
        match unsafe { callhook::replace_call(base + site, base + SLEEP, &[], to as usize) } {
            Ok(()) => {
                taken = true;
                tracing::info!(at = format_args!("{:#x}", PREFERRED + site), "title wake: chunk Sleep(1) now waits for a fence move");
            }
            Err(e) => tracing::warn!(error = %e, "title wake: chunk site not changed: the bytes differ (another build?)"),
        }
    }
    line_thread();
    taken
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plain_comparison_is_by_wrapping_difference() {
        assert!(reached(5, 5));
        assert!(reached(6, 5));
        assert!(!reached(4, 5));
        assert!(reached(u64::MAX, 5), "device lost: the title handles it");
        // A value far past the wanted one still counts as reached until the
        // difference reaches bit 55.
        assert!(reached(5 + (1 << 54), 5));
        assert!(!reached(5 + (1 << 55), 5));
    }

    #[test]
    fn a_chunk_wait_returns_at_once_after_a_move_and_otherwise_waits_at_most_about_a_ms() {
        // First call on a thread: the counter "moved" since (never looked).
        let start = std::time::Instant::now();
        chunk_wait(2);
        assert!(start.elapsed() < std::time::Duration::from_millis(50));
        // No move now: waits for the time-out (1 ms, timer granularity
        // permitting), and returns.
        let start = std::time::Instant::now();
        chunk_wait(2);
        assert!(start.elapsed() < std::time::Duration::from_millis(100));
        // A move since: at once.
        victory_gpu::fence::FENCES_MOVED.fetch_add(1, Ordering::AcqRel);
        let start = std::time::Instant::now();
        chunk_wait(2);
        assert!(start.elapsed() < std::time::Duration::from_millis(50));
    }

    #[test]
    fn a_frame_wait_returns_at_once_when_the_value_is_there() {
        BASE.store(0x1_4000_0000, Ordering::Relaxed);
        let value = AtomicU64::new(9);
        let start = std::time::Instant::now();
        frame_wait(0, value.as_ptr(), 9, 0x1_4000_0000 + PLAIN_COMPARE, 0, 0);
        assert!(start.elapsed() < std::time::Duration::from_millis(50));
        // Not there: woken by a store + wake from another thread.
        let shared = std::sync::Arc::new(AtomicU64::new(3));
        let s = shared.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(20));
            s.store(9, Ordering::Release);
            // SAFETY: a live atomic.
            unsafe { windows_sys::Win32::System::Threading::WakeByAddressAll(s.as_ptr().cast()) };
        });
        while shared.load(Ordering::Acquire) != 9 {
            frame_wait(0, shared.as_ptr(), 9, 0x1_4000_0000 + PLAIN_COMPARE, 0, 0);
        }
        t.join().unwrap();
    }
}
