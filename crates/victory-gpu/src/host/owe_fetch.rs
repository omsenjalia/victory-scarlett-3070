//! The path `crate::land::touch`'s owes are fetched on (`VICTORY_BACK_LAZY`):
//! a copy queue, list, fence and event of its own, and the PC's memory the
//! bytes come down to.
//!
//! Nothing here waits for anything but this path's own fence, and nothing
//! sent on its queue is given anything to wait for: a copy sent here runs
//! when the card gets to it, whatever any thread holds. Its lock is taken
//! after a stripe of `land::touch` (never the other way) and nothing under
//! it takes another lock or touches title memory. The drawing queue is the
//! one that waits ([`aside`]): for copies aside, before the submission that
//! may write their bytes.
//!
//! Copies aside go to slots of [`SLOT`] bytes in one buffer of the PC's
//! memory (`VICTORY_BACK_LAZY_ASIDE_MB`, 64); a slot is given back when its
//! owe goes.

use super::*;

/// The most an owe holds: one 64 KiB block.
const SLOT: usize = 64 << 10;

struct Path {
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
    event: HANDLE,
    /// The last value signalled on `fence`.
    sent: u64,
    /// Where fetches on a touch come down: buffer, mapping.
    scratch: (ID3D12Resource, usize),
    /// The slots for copies aside: buffer, mapping, those free.
    slots: (ID3D12Resource, usize),
    free: Vec<u32>,
}

// SAFETY: D3D12 objects are free-threaded; the event and mappings are used
// under the lock.
unsafe impl Send for Path {}

static PATH: Mutex<Option<Path>> = Mutex::new(None);
/// Whether it was tried (and said if it failed).
static TRIED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn path() -> std::sync::MutexGuard<'static, Option<Path>> {
    PATH.lock().unwrap_or_else(|e| e.into_inner())
}

/// Copies aside at most (`VICTORY_BACK_LAZY_ASIDE_MB`, 64).
fn slots() -> usize {
    static N: OnceLock<usize> = OnceLock::new();
    *N.get_or_init(|| {
        let mb = std::env::var("VICTORY_BACK_LAZY_ASIDE_MB").ok().and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(64);
        ((mb << 20) / SLOT).clamp(16, 1 << 16)
    })
}

/// Makes the path if it is not there: whether it is (made once; with the
/// host made). From the thread that lands, before the first owe.
pub(crate) fn ready() -> bool {
    if path().is_some() {
        return true;
    }
    if TRIED.swap(true, Ordering::AcqRel) {
        return path().is_some();
    }
    let Some(host) = host_made() else {
        TRIED.store(false, Ordering::Release);
        return false;
    };
    // SAFETY: plain object creation.
    let made = unsafe {
        (|| -> windows::core::Result<Path> {
            let allocator: ID3D12CommandAllocator = host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY)?;
            let list: ID3D12GraphicsCommandList = host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &allocator, None)?;
            list.Close()?;
            let queue: ID3D12CommandQueue = host.device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_COPY,
                Priority: D3D12_COMMAND_QUEUE_PRIORITY_HIGH.0,
                ..Default::default()
            })?;
            let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
            let event = CreateEventW(None, false, false, None)?;
            let fail = || windows::core::Error::from(windows::Win32::Foundation::E_OUTOFMEMORY);
            let scratch = host.shared_buffer_own(SLOT as u64).ok_or_else(fail)?;
            let count = slots();
            let aside = host.shared_buffer_own((count * SLOT) as u64).ok_or_else(fail)?;
            Ok(Path {
                queue,
                allocator,
                list,
                fence,
                event,
                sent: 0,
                scratch: (scratch.0, scratch.1 as usize),
                slots: (aside.0, aside.1 as usize),
                free: (0..count as u32).rev().collect(),
            })
        })()
    };
    match made {
        Ok(p) => {
            tracing::info!(aside_mb = (slots() * SLOT) >> 20, "VICTORY_BACK_LAZY: a copy queue of its own fetches owed pieces");
            *path() = Some(p);
            true
        }
        Err(e) => {
            tracing::warn!(error = %e, "VICTORY_BACK_LAZY: no copy queue of its own, nothing is owed");
            false
        }
    }
}

/// Waits for `value` on the path's fence (its own copies only).
fn wait(p: &Path, value: u64) {
    // SAFETY: the path's fence and event, under its lock.
    unsafe {
        if p.fence.GetCompletedValue() >= value {
            return;
        }
        if let Err(e) = p.fence.SetEventOnCompletion(value, p.event) {
            fail(format_args!("VICTORY_BACK_LAZY: SetEventOnCompletion({value}) failed: {e}"));
        }
        let mut waited = 0u32;
        while WaitForSingleObject(p.event, 5000) != WAIT_OBJECT_0 {
            if p.fence.GetCompletedValue() >= value {
                break;
            }
            waited += 5;
            tracing::warn!(value, seconds = waited, "VICTORY_BACK_LAZY: a copy of the owed pieces' path has not run yet");
        }
    }
}

/// Records `copies` (destination offset in `into`, source, source offset,
/// bytes) and sends them; the value signalled behind them.
fn send(p: &mut Path, into: &ID3D12Resource, copies: &[(u64, &ID3D12Resource, u64, u64)]) -> u64 {
    // The list's last run is done with before it is reset.
    wait(p, p.sent);
    p.sent += 1;
    let sent = p.sent;
    // SAFETY: the path's own allocator and list, their last run waited for;
    // live buffers; the queue is the path's.
    let ran = unsafe {
        (|| -> windows::core::Result<()> {
            p.allocator.Reset()?;
            p.list.Reset(&p.allocator, None)?;
            for &(at, source, from, bytes) in copies {
                p.list.CopyBufferRegion(into, at, source, from, bytes);
            }
            p.list.Close()?;
            p.queue.ExecuteCommandLists(&[Some(p.list.cast::<ID3D12CommandList>()?)]);
            p.queue.Signal(&p.fence, sent)
        })()
    };
    if let Err(e) = ran {
        fail(format_args!("VICTORY_BACK_LAZY: an owed piece could not be fetched ({e})"));
    }
    sent
}

/// Fetches `[lo, lo + out.len())` of the card's `buffer` into `out`: sent
/// on the path's queue, waited for there alone.
pub(crate) fn fetch(buffer: &ID3D12Resource, lo: usize, out: &mut [u8]) -> bool {
    if out.is_empty() {
        return true;
    }
    let mut guard = path();
    let Some(p) = guard.as_mut() else {
        return false;
    };
    let mut done = 0;
    while done < out.len() {
        let n = (out.len() - done).min(SLOT);
        let scratch = p.scratch.0.clone();
        let sent = send(p, &scratch, &[(0, buffer, (lo + done) as u64, n as u64)]);
        wait(p, sent);
        // SAFETY: the scratch mapping, `SLOT` bytes, the copy into it done.
        unsafe { std::ptr::copy_nonoverlapping(p.scratch.1 as *const u8, out.as_mut_ptr().add(done), n) };
        done += n;
    }
    true
}

/// A copy aside in a slot: read once its value is signalled.
struct Slot {
    slot: u32,
    value: u64,
    len: usize,
}

impl crate::land::touch::Aside for Slot {
    fn read(&self, out: &mut [u8]) -> bool {
        let guard = path();
        let Some(p) = guard.as_ref() else {
            return false;
        };
        wait(p, self.value);
        let n = out.len().min(self.len);
        // SAFETY: the slots' mapping; this slot is this copy's until it is
        // dropped, and its copy has run.
        unsafe { std::ptr::copy_nonoverlapping((p.slots.1 + self.slot as usize * SLOT) as *const u8, out.as_mut_ptr(), n) };
        n == out.len()
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut guard = path();
        if let Some(p) = guard.as_mut() {
            // (Given back once its copy has run: a later one may take it.)
            wait(p, self.value);
            p.free.push(self.slot);
        }
    }
}

/// Copies `items` (card buffer, offset, bytes; each one owe's) aside,
/// together, and makes the drawing queue wait for them before anything
/// sent after this. None for those there was no room for.
pub(crate) fn aside(items: &[(&ID3D12Resource, usize, usize)]) -> Vec<Option<Box<dyn crate::land::touch::Aside>>> {
    let mut out: Vec<Option<Box<dyn crate::land::touch::Aside>>> = (0..items.len()).map(|_| None).collect();
    let Some(host) = host_made() else {
        return out;
    };
    let mut guard = path();
    let Some(p) = guard.as_mut() else {
        return out;
    };
    let mut copies: Vec<(u64, &ID3D12Resource, u64, u64)> = Vec::new();
    let mut taken: Vec<(usize, u32, usize)> = Vec::new();
    for (i, &(buffer, lo, len)) in items.iter().enumerate() {
        if len > SLOT {
            continue;
        }
        let Some(slot) = p.free.pop() else {
            break;
        };
        copies.push((slot as u64 * SLOT as u64, buffer, lo as u64, len as u64));
        taken.push((i, slot, len));
    }
    if copies.is_empty() {
        return out;
    }
    let slots = p.slots.0.clone();
    let value = send(p, &slots, &copies);
    // The drawing queue waits for them: the submission this is made for is
    // sent after this call. (The path's queue waits for nothing.)
    // SAFETY: a live queue and our fence.
    if let Err(e) = unsafe { host.queue.Wait(&p.fence, value) } {
        fail(format_args!("VICTORY_BACK_LAZY: the drawing queue could not wait for copies aside ({e})"));
    }
    drop(guard);
    for (i, slot, len) in taken {
        out[i] = Some(Box::new(Slot { slot, value, len }));
    }
    out
}
