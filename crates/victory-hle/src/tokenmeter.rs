//! `VICTORY_TOKEN_METER=1` (default off; a meter; ghidra-thin 5.B): the
//! title's present tokens and the render thread's wait for them.
//!
//! - 0x140cd72b0 enqueues the PRESENT on stream 0 and writes its token T_N
//!   to `[rcx]` (`[0x1475e0ec8]` as it was, bits 56+ the stream index): rcx
//!   kept at the entry, the token read at the return; the time is kept.
//! - 0x142474740, the frame token ring, called right after with T_N on the
//!   render thread: it waits (0x144fb0a50 -> the frame-end loop of
//!   0x144fb0ad0) for T_(N-1). Entry to return is that wait; the thread is
//!   named once in the log.
//! - Each move of the stream-0 fence (`[0x1475e0e98 + 0x10]`, through
//!   `victory_gpu::fence::on_moved`): a present token whose value it reaches
//!   is "set" (the value the title signals is `[0x1475e0ec8]` itself, so
//!   token and fence value share numbering in the low 56 bits).
//!
//! A line a second, per frame: presents enqueued, enqueue -> set latency of
//! their tokens (mean, max), the render thread's wait in 0x142474740 (mean,
//! max), the gap between consecutive token sets (mean) and how many gaps
//! were under 4 ms (pairs: T_(N-1) and T_N set together every other frame),
//! and stream-0 fence moves.

use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use victory_loader::callhook::{self, Regs};

/// The present enqueue: `push rsi; push rdi; sub rsp,0x38`.
const ENQUEUE: usize = 0x00cd_72b0;
const ENQUEUE_PROLOGUE: [u8; 6] = [0x56, 0x57, 0x48, 0x83, 0xEC, 0x38];
/// The frame token ring: `push rsi; push rdi; push rbp; push rbx; sub rsp,0x28`.
const RING: usize = 0x0247_4740;
const RING_PROLOGUE: [u8; 8] = [0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x28];
/// Stream 0's fence pointer (stream at 0x1475e0e98, fence at +0x10).
const STREAM0_FENCE: usize = 0x075e_0ea8;
/// Gaps between token sets under this are pairs.
const PAIR_NS: u64 = 4_000_000;
const LOW56: u64 = (1 << 56) - 1;

static BASE: AtomicUsize = AtomicUsize::new(0);
static AFTER: AtomicUsize = AtomicUsize::new(0);
static NAMED: AtomicBool = AtomicBool::new(false);
/// Since the last line: presents enqueued, ring calls, ring ns, ring max ns,
/// tokens set, enqueue->set ns, its max, gaps, gap ns, pairs, stream-0 moves.
static C: [AtomicU64; 11] = [const { AtomicU64::new(0) }; 11];

/// Present tokens in flight and the last set.
#[derive(Default)]
struct Tokens {
    /// (low 56 bits of the token, enqueue ns), oldest first.
    pending: std::collections::VecDeque<(u64, u64)>,
    /// When the last token was set.
    last_set: Option<u64>,
}

static TOKENS: Mutex<Tokens> = Mutex::new(Tokens { pending: std::collections::VecDeque::new(), last_set: None });

thread_local! {
    /// Return addresses taken: (return, 0 enqueue / 1 ring, rcx, ns).
    static TAKEN: std::cell::RefCell<Vec<(u64, u8, u64, u64)>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub fn on() -> bool {
    std::env::var_os("VICTORY_TOKEN_METER").is_some_and(|v| v == "1")
}

fn ns() -> u64 {
    static EPOCH: OnceLock<std::time::Instant> = OnceLock::new();
    EPOCH.get_or_init(std::time::Instant::now).elapsed().as_nanos() as u64
}

fn max(at: &AtomicU64, v: u64) {
    at.fetch_max(v, Ordering::Relaxed);
}

/// A present token enqueued at `now`.
fn enqueued(token: u64, now: u64) {
    C[0].fetch_add(1, Ordering::Relaxed);
    let mut t = TOKENS.lock().unwrap_or_else(|e| e.into_inner());
    if t.pending.len() >= 64 {
        t.pending.pop_front();
    }
    t.pending.push_back((token & LOW56, now));
}

/// The stream-0 fence moved to `value` at `now`: tokens it reaches are set.
fn stream0_moved(value: u64, now: u64) {
    C[10].fetch_add(1, Ordering::Relaxed);
    let mut t = TOKENS.lock().unwrap_or_else(|e| e.into_inner());
    while let Some(&(token, at)) = t.pending.front() {
        if token > value & LOW56 {
            break;
        }
        t.pending.pop_front();
        C[4].fetch_add(1, Ordering::Relaxed);
        let late = now.saturating_sub(at);
        C[5].fetch_add(late, Ordering::Relaxed);
        max(&C[6], late);
        if let Some(last) = t.last_set {
            let gap = now.saturating_sub(last);
            C[7].fetch_add(1, Ordering::Relaxed);
            C[8].fetch_add(gap, Ordering::Relaxed);
            if gap < PAIR_NS {
                C[9].fetch_add(1, Ordering::Relaxed);
            }
        }
        t.last_set = Some(now);
    }
}

fn fence_moved(fence: usize, value: u64) {
    let base = BASE.load(Ordering::Relaxed);
    if base == 0 {
        return;
    }
    // SAFETY: a u64 of the title's .data.
    let stream0 = unsafe { ((base + STREAM0_FENCE) as *const u64).read_volatile() } as usize;
    if stream0 != 0 && stream0 == fence {
        stream0_moved(value, ns());
    }
}

unsafe extern "C" fn enqueue_entered(regs: *mut Regs) {
    // SAFETY: the thunk's saved registers.
    let regs = unsafe { &mut *regs };
    TAKEN.with(|t| t.borrow_mut().push((regs.ret, 0, regs.rcx, ns())));
    regs.ret = AFTER.load(Ordering::Relaxed) as u64;
}

unsafe extern "C" fn ring_entered(regs: *mut Regs) {
    // SAFETY: the thunk's saved registers.
    let regs = unsafe { &mut *regs };
    if !NAMED.swap(true, Ordering::Relaxed) {
        // SAFETY: plain call.
        let id = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
        tracing::info!(thread = id, token = format_args!("{:#x}", regs.rcx), "token meter: the frame token ring 0x142474740 runs on this thread");
    }
    TAKEN.with(|t| t.borrow_mut().push((regs.ret, 1, regs.rcx, ns())));
    regs.ret = AFTER.load(Ordering::Relaxed) as u64;
}

unsafe extern "C" fn returned(_rax: u64, slot: *mut u64) {
    let Some((ret, which, rcx, began)) = TAKEN.with(|t| t.borrow_mut().pop()) else {
        // Nowhere to return to: cannot happen (each stub return was pushed).
        std::process::abort();
    };
    // SAFETY: the stub's slot for the return address.
    unsafe { *slot = ret };
    let now = ns();
    if which == 0 {
        if rcx >= 0x1_0000 && rcx & 7 == 0 {
            // SAFETY: the token the function just wrote to `[rcx]`.
            enqueued(unsafe { (rcx as *const u64).read_volatile() }, now);
        }
    } else {
        let took = now.saturating_sub(began);
        C[1].fetch_add(1, Ordering::Relaxed);
        C[2].fetch_add(took, Ordering::Relaxed);
        max(&C[3], took);
    }
}

fn line_thread() {
    let _ = std::thread::Builder::new().name("victory-token-meter".into()).spawn(|| {
        let mut frame = victory_gpu::frame::current();
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let now = victory_gpu::frame::current();
            let frames = now.saturating_sub(frame).max(1) as f64;
            frame = now;
            let c: Vec<f64> = C.iter().map(|c| c.swap(0, Ordering::Relaxed) as f64).collect();
            tracing::info!(
                "token meter per frame over {frames:.0} frames (VICTORY_TOKEN_METER=1): presents enqueued {:.2}; token enqueue -> stream-0 set {:.2} ms \
                 (max {:.2}, {:.0} set); render thread in 0x142474740 {:.2} ms a call (max {:.2}, {:.2} calls); gap between token sets {:.2} ms, \
                 under 4 ms (pairs) {:.0} of {:.0}; stream-0 fence moves {:.1}",
                c[0] / frames,
                c[5] / 1e6 / c[4].max(1.0),
                c[6] / 1e6,
                c[4],
                c[2] / 1e6 / c[1].max(1.0),
                c[3] / 1e6,
                c[1] / frames,
                c[8] / 1e6 / c[7].max(1.0),
                c[9],
                c[7],
                c[10] / frames,
            );
        }
    });
}

/// Installs `VICTORY_TOKEN_METER=1`.
///
/// # Safety
/// `base` is the title's mapped image, and no title code runs yet.
pub unsafe fn install(base: usize) {
    if !on() {
        return;
    }
    let Ok(stub) = callhook::after_stub(returned) else {
        tracing::warn!("token meter not installed: no stub");
        return;
    };
    AFTER.store(stub, Ordering::Relaxed);
    // SAFETY: the caller's promise; `hook_entry` checks the prologue.
    match unsafe { callhook::hook_entry(base + ENQUEUE, &ENQUEUE_PROLOGUE, enqueue_entered) } {
        Ok(()) => tracing::info!("token meter: present enqueue 0x140cd72b0 hooked"),
        Err(e) => tracing::warn!(error = %e, "token meter: present enqueue not hooked: the bytes differ (another build?)"),
    }
    // SAFETY: as above.
    match unsafe { callhook::hook_entry(base + RING, &RING_PROLOGUE, ring_entered) } {
        Ok(()) => tracing::info!("token meter: frame token ring 0x142474740 hooked"),
        Err(e) => tracing::warn!(error = %e, "token meter: frame token ring not hooked: the bytes differ (another build?)"),
    }
    BASE.store(base, Ordering::Relaxed);
    victory_gpu::fence::on_moved(fence_moved);
    line_thread();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_set_in_order_and_pairs_are_counted() {
        for c in &C {
            c.store(0, Ordering::Relaxed);
        }
        let ms = 1_000_000;
        enqueued(10 | 1 << 56, 0);
        enqueued(11, 5 * ms);
        // A move short of both sets nothing.
        stream0_moved(9, 6 * ms);
        assert_eq!(C[4].load(Ordering::Relaxed), 0);
        // Both at once: two sets, one gap of 0 (a pair).
        stream0_moved(11, 40 * ms);
        assert_eq!(C[4].load(Ordering::Relaxed), 2);
        assert_eq!(C[5].load(Ordering::Relaxed), 40 * ms + 35 * ms);
        assert_eq!(C[6].load(Ordering::Relaxed), 40 * ms);
        assert_eq!(C[9].load(Ordering::Relaxed), 1);
        // The next one alone, 33 ms later: a gap, no pair.
        enqueued(12, 45 * ms);
        stream0_moved(12, 73 * ms);
        assert_eq!(C[7].load(Ordering::Relaxed), 2);
        assert_eq!(C[9].load(Ordering::Relaxed), 1);
        assert_eq!(C[8].load(Ordering::Relaxed), 33 * ms);
        assert_eq!(C[10].load(Ordering::Relaxed), 3);
    }
}
