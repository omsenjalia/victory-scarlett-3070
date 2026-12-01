//! (VRAM census; `VICTORY_VRAM_CENSUS=1`, diagnostics, off by default) What
//! holds the card's memory, by holder, every 30 s.
//!
//! The client profile left ~2.3 GB of the card's use named by no meter (DLSS,
//! the swap chain, pipelines, view heaps, command memory). With this on, the
//! host device's methods that make memory are hooked at the device's making
//! (its method table, before anything is made with it, Streamline and DLSS
//! included, since they make theirs through the same device): committed,
//! placed and reserved resources, heaps, view heaps, and pipelines. Each
//! object made is weighed (`GetResourceAllocationInfo`; a view heap by its
//! slots times their size), sorted by where it lies (the card, or the PC's
//! memory) and kind, and noted with the code that asked for it (the first
//! frames of its stack, named at the line by the symbol library); an object
//! of ours held by the made one (private data) takes it off again when the
//! made one goes. Pipelines have no size to ask: the card's use is read
//! before and after each is made and the difference summed (other threads
//! make memory meanwhile: an estimate).
//!
//! The line: the card's use and budget; what the hooks saw made and alive,
//! by kind; the texture blocks' own meter (held, free inside); the use the
//! hooks did not see (the swap chain, the driver's own memory, pipelines'
//! code, command memory); the 12 code sites holding most and the same by
//! module; the 10 largest kinds of render target, depth and unordered-access
//! texture by format and size. Nothing the title or the card sees changes:
//! the hooks call the device's own methods with the same arguments and give
//! back what they gave.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

pub(crate) fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("VICTORY_VRAM_CENSUS").is_ok_and(|v| v.trim() == "1"))
}

/// What a made object is, for the line.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Kind {
    CardBuffer,
    CardBvh,
    CardTarget,
    CardUav,
    CardTexture,
    CardHeap,
    ViewHeap,
    PcBuffer,
    PcTexture,
    PcHeap,
    Placed,
    PlacedTarget,
    Reserved,
    CpuViewHeap,
}

const KINDS: usize = 14;
const KIND_NAMES: [&str; KINDS] = [
    "committed buffers on the card",
    "committed ray-tracing structures on the card",
    "committed render targets and depth on the card",
    "committed unordered-access textures on the card",
    "committed other textures on the card",
    "heaps on the card",
    "shader-visible view heaps",
    "committed buffers in the PC's memory",
    "committed textures in the PC's memory",
    "heaps in the PC's memory",
    "placed resources (inside heaps, not added)",
    "placed render targets and depth (of those)",
    "reserved resources (no memory of their own)",
    "CPU-only view heaps (not on the card)",
];

impl Kind {
    /// Whether its bytes are the card's and not counted in another's.
    fn card(self) -> bool {
        matches!(
            self,
            Kind::CardBuffer | Kind::CardBvh | Kind::CardTarget | Kind::CardUav | Kind::CardTexture | Kind::CardHeap | Kind::ViewHeap
        )
    }

    fn pc(self) -> bool {
        matches!(self, Kind::PcBuffer | Kind::PcTexture | Kind::PcHeap)
    }
}

#[derive(Default, Clone, Copy)]
struct Tally {
    n: u64,
    bytes: u64,
}

impl Tally {
    fn add(&mut self, bytes: u64) {
        self.n += 1;
        self.bytes += bytes;
    }

    fn sub(&mut self, bytes: u64) {
        self.n = self.n.saturating_sub(1);
        self.bytes = self.bytes.saturating_sub(bytes);
    }
}

/// A texture the host renders to or writes: format, width, height, layers
/// or depth, levels, flags (render target 1, depth 2, unordered access 4),
/// samples, placed (1) or committed (0).
type TargetKey = (u32, u32, u32, u16, u16, u8, u8, u8);

/// Frames of the stack each site is named by.
const FRAMES: usize = 6;
/// The most sites kept apart; later ones are site 0.
const SITES_MOST: usize = 4096;

#[derive(Default)]
struct Census {
    kinds: [Tally; KINDS],
    /// Per site: the card's bytes, the PC's.
    sites: HashMap<u32, [Tally; 2]>,
    targets: HashMap<TargetKey, Tally>,
    /// Site numbers by their frames, and the frames by number.
    site_of: HashMap<[usize; FRAMES], u32>,
    frames: Vec<[usize; FRAMES]>,
    /// Names already found, by site.
    names: HashMap<u32, String>,
}

static CENSUS: Mutex<Option<Census>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut Census) -> T) -> T {
    f(CENSUS.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(|| Census {
        frames: vec![[0; FRAMES]],
        ..Default::default()
    }))
}

/// Pipelines made, and the card's use moved over their making (bytes).
static PIPELINES: AtomicU64 = AtomicU64::new(0);
static PIPELINE_DELTA: AtomicI64 = AtomicI64::new(0);
/// Objects whose private data could not be set (counted, never taken off).
static UNTAGGED: AtomicU64 = AtomicU64::new(0);

/// The adapter of the device, for the card's use around pipelines.
static ADAPTER: std::sync::OnceLock<IDXGIAdapter3> = std::sync::OnceLock::new();

// The device's own methods, as they were before the hooks.
static CREATE_COMMITTED: AtomicUsize = AtomicUsize::new(0);
static CREATE_HEAP: AtomicUsize = AtomicUsize::new(0);
static CREATE_PLACED: AtomicUsize = AtomicUsize::new(0);
static CREATE_RESERVED: AtomicUsize = AtomicUsize::new(0);
static CREATE_VIEW_HEAP: AtomicUsize = AtomicUsize::new(0);
static CREATE_GRAPHICS: AtomicUsize = AtomicUsize::new(0);
static CREATE_COMPUTE: AtomicUsize = AtomicUsize::new(0);
static CREATE_STREAM: AtomicUsize = AtomicUsize::new(0);
static CREATE_COMMITTED1: AtomicUsize = AtomicUsize::new(0);
static CREATE_HEAP1: AtomicUsize = AtomicUsize::new(0);
static CREATE_COMMITTED2: AtomicUsize = AtomicUsize::new(0);
static CREATE_PLACED1: AtomicUsize = AtomicUsize::new(0);
static CREATE_COMMITTED3: AtomicUsize = AtomicUsize::new(0);
static CREATE_PLACED2: AtomicUsize = AtomicUsize::new(0);

/// Hooks `device`'s methods (once per process; with [`on`] only).
pub(crate) fn install(device: &ID3D12Device) {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !on() || DONE.swap(true, Relaxed) {
        return;
    }
    // SAFETY: plain DXGI queries for the device's own adapter.
    unsafe {
        if let Ok(adapter) = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))
            .and_then(|factory| factory.EnumAdapterByLuid::<IDXGIAdapter3>(device.GetAdapterLuid()))
        {
            let _ = ADAPTER.set(adapter);
        }
    }
    let mut hooked = 0u32;
    // SAFETY: each slot is a field of the interface's own method table, of
    // the type the hook has; the original is kept before the slot changes.
    unsafe {
        let v = device.vtable();
        hooked += u32::from(patch(&raw const v.CreateCommittedResource as *mut usize, committed as usize, &CREATE_COMMITTED));
        hooked += u32::from(patch(&raw const v.CreateHeap as *mut usize, heap as usize, &CREATE_HEAP));
        hooked += u32::from(patch(&raw const v.CreatePlacedResource as *mut usize, placed as usize, &CREATE_PLACED));
        hooked += u32::from(patch(&raw const v.CreateReservedResource as *mut usize, reserved as usize, &CREATE_RESERVED));
        hooked += u32::from(patch(&raw const v.CreateDescriptorHeap as *mut usize, view_heap as usize, &CREATE_VIEW_HEAP));
        hooked += u32::from(patch(&raw const v.CreateGraphicsPipelineState as *mut usize, graphics as usize, &CREATE_GRAPHICS));
        hooked += u32::from(patch(&raw const v.CreateComputePipelineState as *mut usize, compute as usize, &CREATE_COMPUTE));
        if let Ok(d) = device.cast::<ID3D12Device2>() {
            let v = d.vtable();
            hooked += u32::from(patch(&raw const v.CreatePipelineState as *mut usize, stream as usize, &CREATE_STREAM));
        }
        if let Ok(d) = device.cast::<ID3D12Device4>() {
            let v = d.vtable();
            hooked += u32::from(patch(&raw const v.CreateCommittedResource1 as *mut usize, committed1 as usize, &CREATE_COMMITTED1));
            hooked += u32::from(patch(&raw const v.CreateHeap1 as *mut usize, heap1 as usize, &CREATE_HEAP1));
        }
        if let Ok(d) = device.cast::<ID3D12Device8>() {
            let v = d.vtable();
            hooked += u32::from(patch(&raw const v.CreateCommittedResource2 as *mut usize, committed2 as usize, &CREATE_COMMITTED2));
            hooked += u32::from(patch(&raw const v.CreatePlacedResource1 as *mut usize, placed1 as usize, &CREATE_PLACED1));
        }
        if let Ok(d) = device.cast::<ID3D12Device10>() {
            let v = d.vtable();
            hooked += u32::from(patch(&raw const v.CreateCommittedResource3 as *mut usize, committed3 as usize, &CREATE_COMMITTED3));
            hooked += u32::from(patch(&raw const v.CreatePlacedResource2 as *mut usize, placed2 as usize, &CREATE_PLACED2));
        }
    }
    tracing::info!(hooked, "VRAM census: the host device's methods that make memory are counted (VICTORY_VRAM_CENSUS=1)");
}

/// Puts `hook` in the method table slot `slot`, keeping what was there in
/// `original`. Whether it did.
unsafe fn patch(slot: *mut usize, hook: usize, original: &AtomicUsize) -> bool {
    use windows_sys::Win32::System::Memory::{PAGE_READWRITE, VirtualProtect};
    // SAFETY: the caller's slot, a live method table's.
    unsafe {
        let now = slot.read();
        if now == 0 || now == hook {
            return false;
        }
        let mut old = 0u32;
        if VirtualProtect(slot.cast(), 8, PAGE_READWRITE, &mut old) == 0 {
            return false;
        }
        original.store(now, Relaxed);
        std::sync::atomic::AtomicUsize::from_ptr(slot).store(hook, Relaxed);
        let mut back = 0u32;
        VirtualProtect(slot.cast(), 8, old, &mut back);
    }
    true
}

/// The device's method table, from an object pointer.
unsafe fn device_vtable(this: *mut c_void) -> &'static ID3D12Device_Vtbl {
    // SAFETY: `this` is a device (the hooks' first argument).
    unsafe { &**(this as *const *const ID3D12Device_Vtbl) }
}

/// The bytes the device gives `desc`.
unsafe fn weigh(this: *mut c_void, desc: &D3D12_RESOURCE_DESC) -> u64 {
    let mut info = D3D12_RESOURCE_ALLOCATION_INFO::default();
    // SAFETY: the device's own method on its own pointer, one description.
    unsafe { (device_vtable(this).GetResourceAllocationInfo)(this, &mut info, 0, 1, desc) };
    if info.SizeInBytes == u64::MAX { desc.Width } else { info.SizeInBytes }
}

/// The plain description of a newer one.
fn plain(d: &D3D12_RESOURCE_DESC1) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: d.Dimension,
        Alignment: d.Alignment,
        Width: d.Width,
        Height: d.Height,
        DepthOrArraySize: d.DepthOrArraySize,
        MipLevels: d.MipLevels,
        Format: d.Format,
        SampleDesc: d.SampleDesc,
        Layout: d.Layout,
        Flags: d.Flags,
    }
}

/// Whether memory of these properties is the card's.
fn on_card(props: &D3D12_HEAP_PROPERTIES) -> bool {
    match props.Type {
        D3D12_HEAP_TYPE_DEFAULT => true,
        D3D12_HEAP_TYPE_CUSTOM => props.MemoryPoolPreference == D3D12_MEMORY_POOL_L1,
        D3D12_HEAP_TYPE_UPLOAD | D3D12_HEAP_TYPE_READBACK => false,
        // GPU upload heaps (the card's memory the CPU maps) and any newer kind.
        _ => props.Type.0 == 5,
    }
}

const TARGET_FLAGS: i32 = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET.0 | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL.0;
const BVH_FLAG: i32 = 0x1000;
const BVH_STATE: i32 = 0x0040_0000;

fn resource_kind(card: bool, desc: &D3D12_RESOURCE_DESC, state: i32) -> Kind {
    let buffer = desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER;
    match (card, buffer) {
        (true, true) if desc.Flags.0 & BVH_FLAG != 0 || state & BVH_STATE != 0 => Kind::CardBvh,
        (true, true) => Kind::CardBuffer,
        (true, false) if desc.Flags.0 & TARGET_FLAGS != 0 => Kind::CardTarget,
        (true, false) if desc.Flags.0 & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0 != 0 => Kind::CardUav,
        (true, false) => Kind::CardTexture,
        (false, true) => Kind::PcBuffer,
        (false, false) => Kind::PcTexture,
    }
}

fn target_key(desc: &D3D12_RESOURCE_DESC, placed: bool) -> Option<TargetKey> {
    let writes = desc.Flags.0 & (TARGET_FLAGS | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0);
    if desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER || writes == 0 {
        return None;
    }
    Some((
        desc.Format.0 as u32,
        desc.Width as u32,
        desc.Height,
        desc.DepthOrArraySize,
        desc.MipLevels,
        writes as u8,
        desc.SampleDesc.Count.min(255) as u8,
        u8::from(placed),
    ))
}

/// The site the hook's caller is: frames above `noted` and the hook.
#[inline(never)]
fn site() -> u32 {
    use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
    let mut frames = [std::ptr::null_mut::<c_void>(); FRAMES];
    // SAFETY: room for FRAMES frames; skips this function, `noted` and the hook.
    let n = unsafe { RtlCaptureStackBackTrace(3, FRAMES as u32, frames.as_mut_ptr(), std::ptr::null_mut()) } as usize;
    let mut key = [0usize; FRAMES];
    for (k, f) in key.iter_mut().zip(frames.iter().take(n)) {
        *k = *f as usize;
    }
    with(|c| {
        if let Some(&s) = c.site_of.get(&key) {
            return s;
        }
        if c.frames.len() >= SITES_MOST {
            return 0;
        }
        let s = c.frames.len() as u32;
        c.frames.push(key);
        c.site_of.insert(key, s);
        s
    })
}

/// An object of ours the made one holds; when it goes, so does its count.
#[repr(C)]
struct Gone {
    methods: &'static [*const (); 3],
    references: AtomicU32,
    kind: Kind,
    site: u32,
    bytes: u64,
    target: Option<TargetKey>,
}

struct Methods([*const (); 3]);
// SAFETY: function addresses only.
unsafe impl Sync for Methods {}

static GONE: Methods = Methods([query as *const (), add_ref as *const (), release as *const ()]);

unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    // SAFETY: COM's arguments.
    unsafe {
        if out.is_null() {
            return HRESULT(0x8000_4003_u32 as i32);
        }
        if iid.as_ref().is_some_and(|iid| *iid == IUnknown::IID) {
            add_ref(this);
            *out = this;
            return HRESULT(0);
        }
        *out = std::ptr::null_mut();
    }
    HRESULT(0x8000_4002_u32 as i32)
}

unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
    // SAFETY: one of ours, alive while a reference to it is.
    unsafe { (*this.cast::<Gone>()).references.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1 }
}

unsafe extern "system" fn release(this: *mut c_void) -> u32 {
    // SAFETY: as above; the last reference frees the box it was made as.
    unsafe {
        let left = (*this.cast::<Gone>()).references.fetch_sub(1, std::sync::atomic::Ordering::AcqRel) - 1;
        if left == 0 {
            let gone = Box::from_raw(this.cast::<Gone>());
            with(|c| {
                c.kinds[gone.kind as usize].sub(gone.bytes);
                let side = usize::from(!gone.kind.card());
                if gone.kind.card() || gone.kind.pc() {
                    if let Some(s) = c.sites.get_mut(&gone.site) {
                        s[side].sub(gone.bytes);
                    }
                }
                if let Some(t) = gone.target.and_then(|t| c.targets.get_mut(&t)) {
                    t.sub(gone.bytes);
                }
            });
        }
        left
    }
}

const KEY: GUID = GUID::from_u128(0x6f1d_93a2_4c7b_4e05_8a3f_2d91_b6e4_c058);

/// Counts what `out` holds, made as `kind` of `bytes`, until it goes.
#[inline(never)]
unsafe fn noted(out: *mut *mut c_void, kind: Kind, bytes: u64, target: Option<TargetKey>) {
    // SAFETY: the out pointer of a call that succeeded.
    let made = unsafe { if out.is_null() { std::ptr::null_mut() } else { *out } };
    if made.is_null() {
        return;
    }
    let site = site();
    with(|c| {
        c.kinds[kind as usize].add(bytes);
        if kind.card() || kind.pc() {
            c.sites.entry(site).or_default()[usize::from(!kind.card())].add(bytes);
        }
        if let Some(t) = target {
            c.targets.entry(t).or_default().add(bytes);
        }
    });
    let gone = Box::into_raw(Box::new(Gone { methods: &GONE.0, references: AtomicU32::new(1), kind, site, bytes, target }));
    // SAFETY: a COM object of ours with one reference, which this takes and
    // drops at the end (the made object takes its own); `made` is a live
    // interface pointer of the kind the caller asked for.
    unsafe {
        let ours = IUnknown::from_raw(gone.cast());
        let set = IUnknown::from_raw_borrowed(&made)
            .and_then(|u| u.cast::<ID3D12Object>().ok())
            .is_some_and(|o| o.SetPrivateDataInterface(&KEY, &ours).is_ok());
        if !set {
            // Dropping ours takes the count off again.
            UNTAGGED.fetch_add(1, Relaxed);
        }
    }
}

type CommittedFn = unsafe extern "system" fn(
    *mut c_void,
    *const D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_FLAGS,
    *const D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_STATES,
    *const D3D12_CLEAR_VALUE,
    *const GUID,
    *mut *mut c_void,
) -> HRESULT;

unsafe extern "system" fn committed(
    this: *mut c_void,
    props: *const D3D12_HEAP_PROPERTIES,
    flags: D3D12_HEAP_FLAGS,
    desc: *const D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
    clear: *const D3D12_CLEAR_VALUE,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: the original method with the caller's arguments; then what it made.
    unsafe {
        let original: CommittedFn = std::mem::transmute(CREATE_COMMITTED.load(Relaxed));
        let hr = original(this, props, flags, desc, state, clear, riid, out);
        if hr.is_ok() && !props.is_null() && !desc.is_null() {
            let d = &*desc;
            let kind = resource_kind(on_card(&*props), d, state.0);
            noted(out, kind, weigh(this, d), target_key(d, false));
        }
        hr
    }
}

type Committed1Fn = unsafe extern "system" fn(
    *mut c_void,
    *const D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_FLAGS,
    *const D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_STATES,
    *const D3D12_CLEAR_VALUE,
    *mut c_void,
    *const GUID,
    *mut *mut c_void,
) -> HRESULT;

unsafe extern "system" fn committed1(
    this: *mut c_void,
    props: *const D3D12_HEAP_PROPERTIES,
    flags: D3D12_HEAP_FLAGS,
    desc: *const D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
    clear: *const D3D12_CLEAR_VALUE,
    session: *mut c_void,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: as in `committed`.
    unsafe {
        let original: Committed1Fn = std::mem::transmute(CREATE_COMMITTED1.load(Relaxed));
        let hr = original(this, props, flags, desc, state, clear, session, riid, out);
        if hr.is_ok() && !props.is_null() && !desc.is_null() {
            let d = &*desc;
            noted(out, resource_kind(on_card(&*props), d, state.0), weigh(this, d), target_key(d, false));
        }
        hr
    }
}

type Committed2Fn = unsafe extern "system" fn(
    *mut c_void,
    *const D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_FLAGS,
    *const D3D12_RESOURCE_DESC1,
    D3D12_RESOURCE_STATES,
    *const D3D12_CLEAR_VALUE,
    *mut c_void,
    *const GUID,
    *mut *mut c_void,
) -> HRESULT;

unsafe extern "system" fn committed2(
    this: *mut c_void,
    props: *const D3D12_HEAP_PROPERTIES,
    flags: D3D12_HEAP_FLAGS,
    desc: *const D3D12_RESOURCE_DESC1,
    state: D3D12_RESOURCE_STATES,
    clear: *const D3D12_CLEAR_VALUE,
    session: *mut c_void,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: as in `committed`.
    unsafe {
        let original: Committed2Fn = std::mem::transmute(CREATE_COMMITTED2.load(Relaxed));
        let hr = original(this, props, flags, desc, state, clear, session, riid, out);
        if hr.is_ok() && !props.is_null() && !desc.is_null() {
            let d = plain(&*desc);
            noted(out, resource_kind(on_card(&*props), &d, state.0), weigh(this, &d), target_key(&d, false));
        }
        hr
    }
}

type Committed3Fn = unsafe extern "system" fn(
    *mut c_void,
    *const D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_FLAGS,
    *const D3D12_RESOURCE_DESC1,
    D3D12_BARRIER_LAYOUT,
    *const D3D12_CLEAR_VALUE,
    *mut c_void,
    u32,
    *const DXGI_FORMAT,
    *const GUID,
    *mut *mut c_void,
) -> HRESULT;

unsafe extern "system" fn committed3(
    this: *mut c_void,
    props: *const D3D12_HEAP_PROPERTIES,
    flags: D3D12_HEAP_FLAGS,
    desc: *const D3D12_RESOURCE_DESC1,
    layout: D3D12_BARRIER_LAYOUT,
    clear: *const D3D12_CLEAR_VALUE,
    session: *mut c_void,
    formats: u32,
    castable: *const DXGI_FORMAT,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: as in `committed`.
    unsafe {
        let original: Committed3Fn = std::mem::transmute(CREATE_COMMITTED3.load(Relaxed));
        let hr = original(this, props, flags, desc, layout, clear, session, formats, castable, riid, out);
        if hr.is_ok() && !props.is_null() && !desc.is_null() {
            let d = plain(&*desc);
            noted(out, resource_kind(on_card(&*props), &d, 0), weigh(this, &d), target_key(&d, false));
        }
        hr
    }
}

type HeapFn = unsafe extern "system" fn(*mut c_void, *const D3D12_HEAP_DESC, *const GUID, *mut *mut c_void) -> HRESULT;

unsafe extern "system" fn heap(this: *mut c_void, desc: *const D3D12_HEAP_DESC, riid: *const GUID, out: *mut *mut c_void) -> HRESULT {
    // SAFETY: as in `committed`.
    unsafe {
        let original: HeapFn = std::mem::transmute(CREATE_HEAP.load(Relaxed));
        let hr = original(this, desc, riid, out);
        if hr.is_ok() && !desc.is_null() {
            let d = &*desc;
            noted(out, if on_card(&d.Properties) { Kind::CardHeap } else { Kind::PcHeap }, d.SizeInBytes, None);
        }
        hr
    }
}

type Heap1Fn = unsafe extern "system" fn(*mut c_void, *const D3D12_HEAP_DESC, *mut c_void, *const GUID, *mut *mut c_void) -> HRESULT;

unsafe extern "system" fn heap1(
    this: *mut c_void,
    desc: *const D3D12_HEAP_DESC,
    session: *mut c_void,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: as in `committed`.
    unsafe {
        let original: Heap1Fn = std::mem::transmute(CREATE_HEAP1.load(Relaxed));
        let hr = original(this, desc, session, riid, out);
        if hr.is_ok() && !desc.is_null() {
            let d = &*desc;
            noted(out, if on_card(&d.Properties) { Kind::CardHeap } else { Kind::PcHeap }, d.SizeInBytes, None);
        }
        hr
    }
}

fn placed_kind(desc: &D3D12_RESOURCE_DESC) -> Kind {
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_BUFFER && desc.Flags.0 & TARGET_FLAGS != 0 {
        Kind::PlacedTarget
    } else {
        Kind::Placed
    }
}

type PlacedFn = unsafe extern "system" fn(
    *mut c_void,
    *mut c_void,
    u64,
    *const D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_STATES,
    *const D3D12_CLEAR_VALUE,
    *const GUID,
    *mut *mut c_void,
) -> HRESULT;

unsafe extern "system" fn placed(
    this: *mut c_void,
    heap: *mut c_void,
    offset: u64,
    desc: *const D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
    clear: *const D3D12_CLEAR_VALUE,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: as in `committed`.
    unsafe {
        let original: PlacedFn = std::mem::transmute(CREATE_PLACED.load(Relaxed));
        let hr = original(this, heap, offset, desc, state, clear, riid, out);
        if hr.is_ok() && !desc.is_null() {
            let d = &*desc;
            noted(out, placed_kind(d), weigh(this, d), target_key(d, true));
        }
        hr
    }
}

type Placed1Fn = unsafe extern "system" fn(
    *mut c_void,
    *mut c_void,
    u64,
    *const D3D12_RESOURCE_DESC1,
    D3D12_RESOURCE_STATES,
    *const D3D12_CLEAR_VALUE,
    *const GUID,
    *mut *mut c_void,
) -> HRESULT;

unsafe extern "system" fn placed1(
    this: *mut c_void,
    heap: *mut c_void,
    offset: u64,
    desc: *const D3D12_RESOURCE_DESC1,
    state: D3D12_RESOURCE_STATES,
    clear: *const D3D12_CLEAR_VALUE,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: as in `committed`.
    unsafe {
        let original: Placed1Fn = std::mem::transmute(CREATE_PLACED1.load(Relaxed));
        let hr = original(this, heap, offset, desc, state, clear, riid, out);
        if hr.is_ok() && !desc.is_null() {
            let d = plain(&*desc);
            noted(out, placed_kind(&d), weigh(this, &d), target_key(&d, true));
        }
        hr
    }
}

type Placed2Fn = unsafe extern "system" fn(
    *mut c_void,
    *mut c_void,
    u64,
    *const D3D12_RESOURCE_DESC1,
    D3D12_BARRIER_LAYOUT,
    *const D3D12_CLEAR_VALUE,
    u32,
    *const DXGI_FORMAT,
    *const GUID,
    *mut *mut c_void,
) -> HRESULT;

unsafe extern "system" fn placed2(
    this: *mut c_void,
    heap: *mut c_void,
    offset: u64,
    desc: *const D3D12_RESOURCE_DESC1,
    layout: D3D12_BARRIER_LAYOUT,
    clear: *const D3D12_CLEAR_VALUE,
    formats: u32,
    castable: *const DXGI_FORMAT,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: as in `committed`.
    unsafe {
        let original: Placed2Fn = std::mem::transmute(CREATE_PLACED2.load(Relaxed));
        let hr = original(this, heap, offset, desc, layout, clear, formats, castable, riid, out);
        if hr.is_ok() && !desc.is_null() {
            let d = plain(&*desc);
            noted(out, placed_kind(&d), weigh(this, &d), target_key(&d, true));
        }
        hr
    }
}

type ReservedFn = unsafe extern "system" fn(
    *mut c_void,
    *const D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_STATES,
    *const D3D12_CLEAR_VALUE,
    *const GUID,
    *mut *mut c_void,
) -> HRESULT;

unsafe extern "system" fn reserved(
    this: *mut c_void,
    desc: *const D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
    clear: *const D3D12_CLEAR_VALUE,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: as in `committed`.
    unsafe {
        let original: ReservedFn = std::mem::transmute(CREATE_RESERVED.load(Relaxed));
        let hr = original(this, desc, state, clear, riid, out);
        if hr.is_ok() {
            noted(out, Kind::Reserved, 0, None);
        }
        hr
    }
}

type ViewHeapFn = unsafe extern "system" fn(*mut c_void, *const D3D12_DESCRIPTOR_HEAP_DESC, *const GUID, *mut *mut c_void) -> HRESULT;

unsafe extern "system" fn view_heap(
    this: *mut c_void,
    desc: *const D3D12_DESCRIPTOR_HEAP_DESC,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    // SAFETY: as in `committed`; the slot size is the device's own answer.
    unsafe {
        let original: ViewHeapFn = std::mem::transmute(CREATE_VIEW_HEAP.load(Relaxed));
        let hr = original(this, desc, riid, out);
        if hr.is_ok() && !desc.is_null() {
            let d = &*desc;
            let slot = u64::from((device_vtable(this).GetDescriptorHandleIncrementSize)(this, d.Type));
            let visible = d.Flags.0 & D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE.0 != 0;
            noted(out, if visible { Kind::ViewHeap } else { Kind::CpuViewHeap }, u64::from(d.NumDescriptors) * slot, None);
        }
        hr
    }
}

/// The card's use now, in bytes (0 unknown).
fn card_use() -> u64 {
    let Some(adapter) = ADAPTER.get() else {
        return 0;
    };
    let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
    // SAFETY: a plain query into our structure.
    unsafe { adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) }.map_or(0, |()| info.CurrentUsage)
}

fn pipeline_made(before: u64, hr: HRESULT) {
    if hr.is_ok() {
        PIPELINES.fetch_add(1, Relaxed);
        let after = card_use();
        if before != 0 && after != 0 {
            PIPELINE_DELTA.fetch_add(after as i64 - before as i64, Relaxed);
        }
    }
}

type PipelineFn<D> = unsafe extern "system" fn(*mut c_void, *const D, *const GUID, *mut *mut c_void) -> HRESULT;

unsafe extern "system" fn graphics(
    this: *mut c_void,
    desc: *const D3D12_GRAPHICS_PIPELINE_STATE_DESC,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    let before = card_use();
    // SAFETY: the original method with the caller's arguments.
    let hr = unsafe {
        let original: PipelineFn<D3D12_GRAPHICS_PIPELINE_STATE_DESC> = std::mem::transmute(CREATE_GRAPHICS.load(Relaxed));
        original(this, desc, riid, out)
    };
    pipeline_made(before, hr);
    hr
}

unsafe extern "system" fn compute(
    this: *mut c_void,
    desc: *const D3D12_COMPUTE_PIPELINE_STATE_DESC,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    let before = card_use();
    // SAFETY: as in `graphics`.
    let hr = unsafe {
        let original: PipelineFn<D3D12_COMPUTE_PIPELINE_STATE_DESC> = std::mem::transmute(CREATE_COMPUTE.load(Relaxed));
        original(this, desc, riid, out)
    };
    pipeline_made(before, hr);
    hr
}

unsafe extern "system" fn stream(
    this: *mut c_void,
    desc: *const D3D12_PIPELINE_STATE_STREAM_DESC,
    riid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    let before = card_use();
    // SAFETY: as in `graphics`.
    let hr = unsafe {
        let original: PipelineFn<D3D12_PIPELINE_STATE_STREAM_DESC> = std::mem::transmute(CREATE_STREAM.load(Relaxed));
        original(this, desc, riid, out)
    };
    pipeline_made(before, hr);
    hr
}

/// Whether a code name is the `windows` crate's call wrapper (the frame above
/// it is the caller that counts).
fn wrapper(name: &str) -> bool {
    let symbol = name.split_once('!').map_or(name, |(_, s)| s);
    symbol.starts_with("windows::")
        || symbol.starts_with("windows_core::")
        || symbol.starts_with("<windows")
        || symbol.starts_with("core::")
        || symbol.contains("D3D12Core")
        || name.to_ascii_lowercase().starts_with("d3d12")
}

/// A site's name: its first frame that is not a wrapper, with the one above.
fn site_name(frames: &[usize; FRAMES]) -> String {
    let addresses: Vec<u64> = frames.iter().take_while(|&&f| f != 0).map(|&f| f as u64).collect();
    if addresses.is_empty() {
        return "(other sites)".to_owned();
    }
    let names = crate::lockmeter::code_names(&addresses);
    let first = names.iter().position(|n| !wrapper(n)).unwrap_or(0);
    match names.get(first + 1) {
        Some(up) if !wrapper(up) => format!("{} < {}", names[first], up),
        _ => names[first].clone(),
    }
}

fn module_of(name: &str) -> &str {
    name.split(['!', '+', ' ']).next().unwrap_or(name)
}

fn mb(b: u64) -> f64 {
    b as f64 / (1u64 << 20) as f64
}

/// The census line, every 30 s (from the memory line; with [`on`] only).
pub(crate) fn line() {
    static LAST: AtomicU64 = AtomicU64::new(0);
    if !on() {
        return;
    }
    let now = crate::host::now_ms();
    let last = LAST.load(Relaxed);
    if last != 0 && now < last + 30_000 {
        return;
    }
    LAST.store(now, Relaxed);
    let memory = crate::host::host().and_then(|h| h.video_memory());
    let [budget, used] = memory.map_or([0, 0], |m| [m[0], m[1]]);
    // A copy of the counts and the sites to name, out of the lock (naming
    // takes the symbol library's time).
    let (kinds, mut sites, mut targets, unnamed) = with(|c| {
        let kinds = c.kinds;
        let mut sites: Vec<(u32, [Tally; 2])> = c.sites.iter().filter(|(_, t)| t[0].bytes + t[1].bytes > 0).map(|(&s, &t)| (s, t)).collect();
        sites.sort_by_key(|(_, t)| std::cmp::Reverse(t[0].bytes * 4 + t[1].bytes));
        let unnamed: Vec<(u32, [usize; FRAMES])> =
            sites.iter().take(40).filter(|(s, _)| !c.names.contains_key(s)).map(|&(s, _)| (s, c.frames[s as usize])).collect();
        let targets: Vec<(TargetKey, Tally)> = c.targets.iter().filter(|(_, t)| t.bytes > 0).map(|(&k, &t)| (k, t)).collect();
        (kinds, sites, targets, unnamed)
    });
    let named: Vec<(u32, String)> = unnamed.into_iter().map(|(s, f)| (s, if s == 0 { "(other sites)".to_owned() } else { site_name(&f) })).collect();
    let names: HashMap<u32, String> = with(|c| {
        c.names.extend(named);
        sites.iter().take(40).filter_map(|(s, _)| c.names.get(s).map(|n| (*s, n.clone()))).collect()
    });
    // Sites of the same name (other frames further up) as one.
    let mut by_name: Vec<(String, [Tally; 2])> = Vec::new();
    for (s, t) in sites.drain(..).take(40) {
        let name = names.get(&s).cloned().unwrap_or_else(|| format!("site {s}"));
        match by_name.iter_mut().find(|(n, _)| *n == name) {
            Some((_, e)) => {
                for i in 0..2 {
                    e[i].n += t[i].n;
                    e[i].bytes += t[i].bytes;
                }
            }
            None => by_name.push((name, t)),
        }
    }
    by_name.sort_by_key(|(_, t)| std::cmp::Reverse(t[0].bytes * 4 + t[1].bytes));
    let mut by_module: Vec<(String, [u64; 2])> = Vec::new();
    for (n, t) in &by_name {
        let m = module_of(n).to_owned();
        match by_module.iter_mut().find(|(k, _)| *k == m) {
            Some((_, e)) => {
                e[0] += t[0].bytes;
                e[1] += t[1].bytes;
            }
            None => by_module.push((m, [t[0].bytes, t[1].bytes])),
        }
    }
    targets.sort_by_key(|(_, t)| std::cmp::Reverse(t.bytes));
    let card_seen: u64 = [Kind::CardBuffer, Kind::CardBvh, Kind::CardTarget, Kind::CardUav, Kind::CardTexture, Kind::CardHeap, Kind::ViewHeap]
        .iter()
        .map(|&k| kinds[k as usize].bytes)
        .sum();
    let kinds_text: Vec<String> =
        (0..KINDS).filter(|&k| kinds[k].n > 0).map(|k| format!("{} {} {:.0} MB", KIND_NAMES[k], kinds[k].n, mb(kinds[k].bytes))).collect();
    let sites_text: Vec<String> = by_name
        .iter()
        .take(12)
        .map(|(n, t)| format!("{n}: card {} {:.0} MB, PC {} {:.0} MB", t[0].n, mb(t[0].bytes), t[1].n, mb(t[1].bytes)))
        .collect();
    let modules_text: Vec<String> = by_module.iter().map(|(m, b)| format!("{m} card {:.0} MB PC {:.0} MB", mb(b[0]), mb(b[1]))).collect();
    let targets_text: Vec<String> = targets
        .iter()
        .take(10)
        .map(|((f, w, h, d, l, fl, s, p), t)| {
            let what = match (fl & 1 != 0, fl & 2 != 0, fl & 4 != 0) {
                (_, true, _) => "depth",
                (true, _, true) => "target+uav",
                (true, _, _) => "target",
                _ => "uav",
            };
            format!(
                "{} x{} format {f} {w}x{h}x{d} levels {l} samples {s} {what}: {:.1} MB",
                if *p == 1 { "placed" } else { "committed" },
                t.n,
                mb(t.bytes)
            )
        })
        .collect();
    let blocks = crate::pool::memory()[0];
    let free = crate::pool::texture_room();
    let rest = used as i64 - card_seen as i64;
    tracing::info!(
        "VRAM census (VICTORY_VRAM_CENSUS): the card {:.0} MB in use of {:.0} MB; made through the device and alive on the card \
         {:.0} MB, not seen by the device's methods {:.0} MB (the swap chain, the driver's own memory, pipelines' code, command \
         memory; {} pipelines made, the card's use moved {:.0} MB over their making, an estimate); texture blocks (the pool's own \
         meter) {} MB held, {:.0} MB free inside them; {} objects not followed; by kind: {}",
        mb(used),
        mb(budget),
        mb(card_seen),
        rest as f64 / (1u64 << 20) as f64,
        PIPELINES.load(Relaxed),
        PIPELINE_DELTA.load(Relaxed) as f64 / (1u64 << 20) as f64,
        blocks,
        mb(free),
        UNTAGGED.load(Relaxed),
        kinds_text.join("; ")
    );
    tracing::info!("VRAM census by code site (card first): {}", sites_text.join("; "));
    tracing::info!("VRAM census by module: {}", modules_text.join("; "));
    tracing::info!("VRAM census, render targets, depth and unordered-access textures by format and size (largest 10): {}", targets_text.join("; "));
}
