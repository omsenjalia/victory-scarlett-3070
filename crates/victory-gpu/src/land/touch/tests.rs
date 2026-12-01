use super::*;
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_WRITE, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, PAGE_READWRITE as RW, UnmapViewOfFile,
};

static ONE: Mutex<()> = Mutex::new(());

/// A section of `bytes`, seen at two addresses: the title's and ours.
fn two_views(bytes: usize) -> (isize, usize, usize) {
    // SAFETY: a fresh pagefile-backed section and two views of it.
    unsafe {
        let section = CreateFileMappingW(INVALID_HANDLE_VALUE, std::ptr::null(), RW, 0, bytes as u32, std::ptr::null());
        assert!(!section.is_null());
        let title = MapViewOfFile(section, FILE_MAP_WRITE, 0, 0, bytes).Value as usize;
        let ours = MapViewOfFile(section, FILE_MAP_WRITE, 0, 0, bytes).Value as usize;
        assert!(title != 0 && ours != 0);
        (section as isize, title, ours)
    }
}

fn drop_views(section: isize, title: usize, ours: usize) {
    // SAFETY: the views and section made above.
    unsafe {
        UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: title as *mut _ });
        UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: ours as *mut _ });
        CloseHandle(section as _);
    }
}

fn counts() -> Vec<u64> {
    COUNTS.iter().map(|c| c.load(Ordering::Relaxed)).collect()
}

/// Lands `now` over `held` into page `k` of the title view through ours,
/// as `land::piece_at` does with the switch on (`copy`: the copy's key).
fn land_from(title: usize, ours: usize, k: usize, from: usize, now: &[u8], held: &mut [u8], copy: usize) {
    let at = title + k * PAGE;
    let mut piece = begin(at, PAGE, Some(ours + k * PAGE), copy, &[(from, from + now.len())]).expect("kept");
    // SAFETY: buffers of ours of the right length.
    let done = unsafe { piece.part(at + from, ours + k * PAGE + from, now.as_ptr(), held.as_mut_ptr(), now.len()) };
    if mode() == ON {
        assert!(done.is_some());
    } else {
        // SAFETY: as above: the merge verify lets run.
        unsafe { crate::safecopy::merge((ours + k * PAGE + from) as *mut u8, now.as_ptr(), held.as_mut_ptr(), now.len(), true) };
    }
    piece.finish();
}

fn land(title: usize, ours: usize, k: usize, from: usize, now: &[u8], held: &mut [u8]) {
    land_from(title, ours, k, from, now, held, 0);
}

/// Everything of a test's books goes, the switches off.
fn reset(title: usize, len: usize) {
    release(title, len, Why::Mapping);
    declared().clear();
    *regions() = None;
    TEST_LAZY.store(OFF, Ordering::Relaxed);
    TEST_MODE.store(OFF, Ordering::Relaxed);
}

#[test]
fn a_kept_page_is_put_in_at_the_first_touch_and_when_told() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    assert!(crate::safecopy::on());
    crate::watch::install();
    TEST_MODE.store(ON, Ordering::Relaxed);
    let (section, title, ours) = two_views(4 * BLOCK);
    *TEST_RANGE.lock().unwrap() = (title, title + 4 * BLOCK);
    // SAFETY: the title's view, read-write.
    unsafe { std::ptr::write_bytes(title as *mut u8, 7, 4 * BLOCK) };
    let before = counts();
    // Page 1: shaders wrote 9s over 64 bytes at offset 100 (held: 7s).
    let now = [9u8; 64];
    let mut held = [7u8; 64];
    land(title, ours, 1, 100, &now, &mut held);
    assert_eq!(held, now, "the copy takes the card's bytes");
    assert_eq!(query(title + PAGE).unwrap().0, PAGE_NOACCESS);
    // SAFETY: our view, which is never no-access: nothing was stored.
    assert_eq!(unsafe { ((ours + PAGE + 100) as *const u8).read_volatile() }, 7);
    // The title's read faults, the patch goes in, the read goes on.
    // SAFETY: the title's page, given back by the handler.
    assert_eq!(unsafe { ((title + PAGE + 120) as *const u8).read_volatile() }, 9);
    // SAFETY: as above.
    assert_eq!(unsafe { ((title + PAGE + 99) as *const u8).read_volatile() }, 7);
    // SAFETY: as above.
    assert_eq!(unsafe { ((title + PAGE + 164) as *const u8).read_volatile() }, 7);
    assert_eq!(query(title + PAGE).unwrap().0, RW);
    // Page 2 landed twice untouched, then a write: both patches, then the write.
    land(title, ours, 2, 0, &[1u8; 8], &mut [7u8; 8]);
    land(title, ours, 2, 4, &[2u8; 8], &mut [1u8; 8]);
    // SAFETY: the title's page, given back by the handler.
    unsafe { ((title + 2 * PAGE + 6) as *mut u8).write_volatile(5) };
    // SAFETY: our view.
    let got: Vec<u8> = (0..14).map(|i| unsafe { ((ours + 2 * PAGE + i) as *const u8).read_volatile() }).collect();
    assert_eq!(got, [1, 1, 1, 1, 2, 2, 5, 2, 2, 2, 2, 2, 7, 7]);
    // Page 3 kept, then the guards change the block's protection (pages
    // 2-4): the kept page stays kept and no-access, the others change,
    // and the page gets the guards' protection when it is put in.
    land(title, ours, 3, 0, &[4u8; 4], &mut [7u8; 4]);
    let mut old = 0;
    // SAFETY: the title's view; through the guards' way.
    assert_ne!(unsafe { protect((title + 3 * PAGE) as *const _, PAGE, PAGE_READONLY, &mut old) }, 0);
    assert_eq!(old, RW, "the old protection is the page's own, not no-access");
    assert_eq!(query(title + 3 * PAGE).unwrap().0, PAGE_NOACCESS, "left kept");
    // SAFETY: our view: nothing put in yet.
    assert_eq!(unsafe { ((ours + 3 * PAGE) as *const u8).read_volatile() }, 7);
    // SAFETY: the title's view; through the guards' way, kept page first.
    assert_ne!(unsafe { protect((title + 2 * PAGE) as *const _, 3 * PAGE, PAGE_READONLY, &mut old) }, 0);
    assert_eq!(old, RW, "page 2's own");
    assert_eq!(query(title + 2 * PAGE).unwrap().0, PAGE_READONLY);
    assert_eq!(query(title + 3 * PAGE).unwrap().0, PAGE_NOACCESS);
    assert_eq!(query(title + 4 * PAGE).unwrap().0, PAGE_READONLY);
    // SAFETY: the title's page, put in by the handler: read-only now.
    assert_eq!(unsafe { ((title + 3 * PAGE) as *const u8).read_volatile() }, 4);
    assert_eq!(query(title + 3 * PAGE).unwrap().0, PAGE_READONLY, "the guards' protection");
    let mut back = 0;
    // SAFETY: as above, back to read-write for the rest of the test.
    assert_ne!(unsafe { protect((title + 2 * PAGE) as *const _, 3 * PAGE, RW, &mut back) }, 0);
    assert_eq!(back, PAGE_READONLY);
    // Page 5 (another block) kept, then the kernel reads it: put in first.
    land(title, ours, BLOCK / PAGE + 1, 0, &[6u8; 4], &mut [7u8; 4]);
    kernel_reading(title + BLOCK + PAGE, 4);
    assert_eq!(query(title + BLOCK + PAGE).unwrap().0, RW);
    // SAFETY: the title's page, readable without a fault.
    assert_eq!(unsafe { ((title + BLOCK + PAGE) as *const u8).read_volatile() }, 6);
    // A page kept and a view of it mapped anew: put in.
    land(title, ours, 2 * BLOCK / PAGE, 0, &[3u8; 4], &mut [7u8; 4]);
    release_beside(ours + 2 * BLOCK, BLOCK);
    assert_eq!(query(title + 2 * BLOCK).unwrap().0, RW);
    let after = counts();
    let d = |i: usize| after[i] - before[i];
    assert_eq!(d(n::FAULT_OURS) + d(n::FAULT_TITLE), 3);
    assert_eq!(d(n::AGAIN), 1);
    assert_eq!(d(n::BY_GUARDS), 0);
    assert_eq!(d(n::GUARDS_LEFT), 2);
    assert_eq!(d(n::BY_KERNEL), 1);
    assert_eq!(d(n::BY_ALIAS), 1);
    assert_eq!(d(n::LOST), 0);
    reset(title, 4 * BLOCK);
    drop_views(section, title, ours);
}

#[test]
fn verify_counts_what_the_touch_path_would_miss() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    crate::watch::install();
    TEST_MODE.store(VERIFY, Ordering::Relaxed);
    let (section, title, ours) = two_views(BLOCK);
    *TEST_RANGE.lock().unwrap() = (title, title + BLOCK);
    // SAFETY: the title's view, read-write.
    unsafe { std::ptr::write_bytes(title as *mut u8, 7, BLOCK) };
    let before = counts();
    // Landed as before (through ours), and kept in the books.
    land(title, ours, 1, 8, &[9u8; 16], &mut [7u8; 16]);
    assert_eq!(query(title + PAGE).unwrap().0, PAGE_NOACCESS);
    // SAFETY: the title's page, given back by the handler: the bytes
    // the landing put in.
    assert_eq!(unsafe { ((title + PAGE + 8) as *const u8).read_volatile() }, 9);
    // A page whose protection is changed behind the books' back: lost.
    land(title, ours, 2, 0, &[9u8; 4], &mut [7u8; 4]);
    let mut old = 0;
    // SAFETY: the title's view; not the guards' way.
    assert_ne!(unsafe { VirtualProtect((title + 2 * PAGE) as *const _, PAGE, RW, &mut old) }, 0);
    // A page written beside the books after its landing: differ.
    land(title, ours, 3, 0, &[9u8; 4], &mut [7u8; 4]);
    // SAFETY: our view.
    unsafe { ((ours + 3 * PAGE) as *mut u8).write_volatile(1) };
    release(title, BLOCK, Why::Landing);
    let after = counts();
    let d = |i: usize| after[i] - before[i];
    assert_eq!(d(n::FAULT_OURS) + d(n::FAULT_TITLE), 1);
    assert_eq!(d(n::LOST), 1);
    assert_eq!(d(n::DIFFER), 1);
    reset(title, BLOCK);
    drop_views(section, title, ours);
}

/// A copy in the card's memory for tests: its CPU side, and the card's
/// bytes (what shaders wrote), fetched by copying.
struct TestCard {
    held: usize,
    len: usize,
    card: Mutex<Vec<u8>>,
    fetches: AtomicU64,
}

impl TestCard {
    fn new(len: usize, fill: u8) -> Arc<TestCard> {
        let held = Box::leak(vec![fill; len].into_boxed_slice()).as_mut_ptr() as usize;
        Arc::new(TestCard { held, len, card: Mutex::new(vec![fill; len]), fetches: AtomicU64::new(0) })
    }

    fn key(self: &Arc<Self>) -> usize {
        Arc::as_ptr(self) as *const () as usize
    }

    /// Shaders write `bytes` at offset `at` on the card.
    fn shaders(&self, at: usize, bytes: &[u8]) {
        self.card.lock().unwrap()[at..at + bytes.len()].copy_from_slice(bytes);
    }

    fn held_at(&self, at: usize) -> u8 {
        assert!(at < self.len);
        // SAFETY: the CPU side, ours.
        unsafe { ((self.held + at) as *const u8).read_volatile() }
    }
}

struct VecAside(Vec<u8>);

impl Aside for VecAside {
    fn read(&self, out: &mut [u8]) -> bool {
        out.copy_from_slice(&self.0);
        true
    }
}

impl Card for TestCard {
    fn held(&self) -> *mut u8 {
        self.held as *mut u8
    }

    fn fetch(&self, lo: usize, out: &mut [u8]) -> bool {
        self.fetches.fetch_add(1, Ordering::Relaxed);
        out.copy_from_slice(&self.card.lock().unwrap()[lo..lo + out.len()]);
        true
    }

    fn buffer(&self) -> Option<&windows::Win32::Graphics::Direct3D12::ID3D12Resource> {
        None
    }

    fn aside_now(&self, lo: usize, len: usize) -> Option<Box<dyn Aside>> {
        Some(Box::new(VecAside(self.card.lock().unwrap()[lo..lo + len].to_vec())))
    }
}

/// A section seen twice (title, ours), the switches on, a card copy of all
/// of it (offset 0 at the title's first byte), everything 7.
struct Lazy {
    section: isize,
    title: usize,
    ours: usize,
    len: usize,
    card: Arc<TestCard>,
}

impl Lazy {
    fn new(blocks: usize, lazy: u8) -> Lazy {
        crate::watch::install();
        TEST_MODE.store(ON, Ordering::Relaxed);
        TEST_LAZY.store(lazy, Ordering::Relaxed);
        let len = blocks * BLOCK;
        let (section, title, ours) = two_views(len);
        *TEST_RANGE.lock().unwrap() = (title, title + len);
        TEST_BESIDE.store(ours.wrapping_sub(title), Ordering::Relaxed);
        // SAFETY: the title's view, read-write.
        unsafe { std::ptr::write_bytes(title as *mut u8, 7, len) };
        Lazy { section, title, ours, len, card: TestCard::new(len, 7) }
    }

    fn owe(&self, lo: usize, len: usize, number: u64) -> Result<(), Refused> {
        owe(self.card.clone(), self.card.key(), lo, self.title + lo, len, number, None)
    }

    fn read(&self, at: usize) -> u8 {
        // SAFETY: the title's view; a kept page faults into the handler.
        unsafe { ((self.title + at) as *const u8).read_volatile() }
    }

    fn ours_at(&self, at: usize) -> u8 {
        // SAFETY: our view.
        unsafe { ((self.ours + at) as *const u8).read_volatile() }
    }
}

impl Drop for Lazy {
    fn drop(&mut self) {
        reset(self.title, self.len);
        drop_views(self.section, self.title, self.ours);
    }
}

#[test]
fn an_owed_piece_is_fetched_at_the_first_touch_and_its_cpu_side_brought_in() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let t = Lazy::new(2, ON);
    let before = counts();
    // Shaders wrote 9s over [100, 6000) of block 0; the landing owes it.
    t.card.shaders(100, &[9u8; 5900]);
    assert_eq!(t.owe(100, 5900, 1), Ok(()));
    assert!(owes_any());
    assert_eq!(query(t.title).unwrap().0, PAGE_NOACCESS);
    assert_eq!(query(t.title + PAGE).unwrap().0, PAGE_NOACCESS);
    assert_eq!(query(t.title + 2 * PAGE).unwrap().0, RW, "not of the piece");
    assert_eq!(t.card.fetches.load(Ordering::Relaxed), 0, "nothing fetched at the landing");
    assert_eq!(t.card.held_at(200), 7, "the CPU side keeps its older bytes");
    // The first touch, of the second page: the piece is fetched once,
    // both pages' patches made, the CPU side brought in.
    assert_eq!(t.read(PAGE + 10), 9);
    assert_eq!(t.card.fetches.load(Ordering::Relaxed), 1);
    assert_eq!(t.card.held_at(200), 9);
    assert_eq!(t.card.held_at(99), 7);
    assert_eq!(t.card.held_at(5999), 9);
    assert_eq!(t.ours_at(200), 7, "the first page is still kept, its patch made");
    assert_eq!(query(t.title).unwrap().0, PAGE_NOACCESS);
    assert_eq!(t.read(99), 7);
    assert_eq!(t.read(100), 9);
    assert_eq!(t.card.fetches.load(Ordering::Relaxed), 1);
    assert!(!owes_any());
    let after = counts();
    let d = |i: usize| after[i] - before[i];
    assert_eq!(d(n::OWED), 1);
    assert_eq!(d(n::IN_TOUCH), 1);
    assert_eq!(d(n::IN_BYTES), 5900);
    assert_eq!(d(n::LOST), 0);
}

#[test]
fn a_submission_that_may_write_an_owed_piece_copies_it_aside_first() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let t = Lazy::new(2, ON);
    let before = counts();
    t.card.shaders(BLOCK, &[9u8; 64]);
    assert_eq!(t.owe(BLOCK, 64, 1), Ok(()));
    // Submission 2 may write [BLOCK, BLOCK + 32): copied aside; then its
    // shaders write the card's copy.
    declares(2, &[(t.card.key(), t.title + BLOCK, t.title + BLOCK + 32)]);
    t.card.shaders(BLOCK, &[5u8; 64]);
    // A touch sees what the landing would have put in, not the newer bytes.
    assert_eq!(t.read(BLOCK + 3), 9);
    assert_eq!(t.read(BLOCK + 63), 9);
    assert_eq!(t.card.fetches.load(Ordering::Relaxed), 0, "taken from aside");
    assert_eq!(t.card.held_at(BLOCK + 3), 9);
    // A piece the landing of flights up to 3 flags, while 2 is landed and
    // 4 may write it: not owed. Up to 4: owed.
    declares(4, &[(t.card.key(), t.title + 100, t.title + 200)]);
    landing(3);
    assert_eq!(t.owe(0, 300, 3), Err(Refused::Air));
    assert_eq!(query(t.title).unwrap().0, RW, "given back");
    landing(4);
    assert_eq!(t.owe(0, 300, 4), Ok(()));
    let after = counts();
    let d = |i: usize| after[i] - before[i];
    assert_eq!(d(n::ASIDE), 1);
    assert_eq!(d(n::IN_ASIDE), 1);
}

#[test]
fn later_landings_take_an_owe_over_or_fetch_it_first() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let t = Lazy::new(2, ON);
    let before = counts();
    // Owed, then landed again by the same copy over all of it: taken over,
    // nothing fetched; the merge compares with the older CPU side.
    t.card.shaders(0, &[9u8; 64]);
    assert_eq!(t.owe(0, 64, 1), Ok(()));
    t.card.shaders(0, &[8u8; 32]);
    let now = t.card.card.lock().unwrap()[0..64].to_vec();
    // SAFETY: the test card's CPU side, 64 bytes from 0.
    let held = unsafe { std::slice::from_raw_parts_mut(t.card.held as *mut u8, 64) };
    land_from(t.title, t.ours, 0, 0, &now, held, t.card.key());
    assert_eq!(t.card.fetches.load(Ordering::Relaxed), 0);
    assert_eq!(t.read(10), 8);
    assert_eq!(t.read(40), 9);
    // Owed, then another copy lands in the block: fetched first.
    t.card.shaders(BLOCK + 8, &[9u8; 8]);
    assert_eq!(t.owe(BLOCK + 8, 8, 1), Ok(()));
    land_from(t.title, t.ours, BLOCK / PAGE, 100, &[3u8; 4], &mut [7u8; 4], 12345);
    assert_eq!(t.card.fetches.load(Ordering::Relaxed), 1);
    assert_eq!(t.read(BLOCK + 8), 9);
    assert_eq!(t.read(BLOCK + 101), 3);
    // Owed, then the CPU side changes there (to go up): fetched first.
    t.card.shaders(BLOCK + 2 * PAGE, &[4u8; 16]);
    assert_eq!(t.owe(BLOCK + 2 * PAGE, 16, 1), Ok(()));
    side_changing(t.card.key(), &[(t.title + BLOCK + 2 * PAGE + 8, t.title + BLOCK + 2 * PAGE + 9)]);
    assert_eq!(t.card.held_at(BLOCK + 2 * PAGE + 15), 4);
    assert_eq!(t.read(BLOCK + 2 * PAGE + 15), 4);
    let after = counts();
    let d = |i: usize| after[i] - before[i];
    assert_eq!(d(n::TAKEN_OVER), 1);
    assert_eq!(d(n::IN_LANDING), 1);
    assert_eq!(d(n::IN_SIDE), 1);
}

#[test]
fn the_guards_leave_an_owed_page_no_access_and_it_gets_their_protection() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let t = Lazy::new(1, ON);
    t.card.shaders(PAGE, &[9u8; 4]);
    assert_eq!(t.owe(PAGE, 4, 1), Ok(()));
    let mut old = 0;
    // SAFETY: the title's view; the guards' way.
    assert_ne!(unsafe { protect(t.title as *const _, BLOCK, PAGE_READONLY, &mut old) }, 0);
    assert_eq!(old, RW);
    assert_eq!(query(t.title + PAGE).unwrap().0, PAGE_NOACCESS);
    assert_eq!(t.card.fetches.load(Ordering::Relaxed), 0, "the guards fetch nothing");
    assert_eq!(t.read(PAGE + 2), 9);
    assert_eq!(query(t.title + PAGE).unwrap().0, PAGE_READONLY);
    let mut back = 0;
    // SAFETY: as above.
    assert_ne!(unsafe { protect(t.title as *const _, BLOCK, RW, &mut back) }, 0);
}

#[test]
fn verify_compares_the_lazy_fetch_with_what_the_landing_fetched() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let t = Lazy::new(1, VERIFY);
    let before = counts();
    // Landed as before (title memory has the bytes), owed besides.
    t.card.shaders(0, &[9u8; 16]);
    // SAFETY: our view: the landing's store.
    unsafe { std::ptr::write_bytes(t.ours as *mut u8, 9, 16) };
    let fetched = [9u8; 16];
    assert_eq!(owe(t.card.clone(), t.card.key(), 0, t.title, 16, 1, Some(&fetched)), Ok(()));
    assert_eq!(t.read(3), 9);
    // A piece whose card bytes change behind the books' back: differ.
    t.card.shaders(PAGE, &[9u8; 16]);
    // SAFETY: as above.
    unsafe { std::ptr::write_bytes((t.ours + PAGE) as *mut u8, 9, 16) };
    assert_eq!(owe(t.card.clone(), t.card.key(), PAGE, t.title + PAGE, 16, 1, Some(&fetched)), Ok(()));
    t.card.shaders(PAGE, &[1u8; 4]);
    assert_eq!(t.read(PAGE), 9, "verify lands as before");
    assert_eq!(t.card.held_at(PAGE), 7, "verify keeps the CPU side as the landing left it");
    let after = counts();
    let d = |i: usize| after[i] - before[i];
    assert_eq!(d(n::V_SAME), 1);
    assert_eq!(d(n::V_DIFFER), 1);
    assert_eq!(d(n::LOST), 0);
}

#[test]
fn a_mib_is_gpu_only_after_quiet_landings_and_eager_after_a_touch() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let t = Lazy::new(1, ON);
    *regions() = None;
    let after = lazy_after() as usize;
    for i in 0..after {
        landing(i as u64);
        assert_eq!(wants(t.title), i + 1 >= after, "landing {i}");
    }
    landing(100);
    assert!(wants(t.title + 4096), "the same MiB");
    t.card.shaders(0, &[9u8; 4]);
    assert_eq!(t.owe(0, 4, 100), Ok(()));
    assert_eq!(t.read(0), 9);
    for i in 0..lazy_eager() as u64 + lazy_after() as u64 {
        landing(200 + i);
        assert!(!wants(t.title) || i + 1 >= lazy_eager() as u64, "eager after the touch: {i}");
    }
}

/// Lands random pieces of random blocks, owed or merged, while readers
/// read title memory and the guards change protections: every read sees
/// what the last landing of its block put there, and at the end title
/// memory and the CPU side hold all of it.
#[test]
fn owes_landings_readers_and_guards_together() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    const BLOCKS: usize = 6;
    let t = Lazy::new(BLOCKS, ON);
    let before = counts();
    let landed: Arc<Vec<std::sync::RwLock<Vec<u8>>>> =
        Arc::new((0..BLOCKS).map(|_| std::sync::RwLock::new(vec![7u8; BLOCK])).collect());
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let reads = Arc::new(AtomicU64::new(0));
    let mut threads = Vec::new();
    for r in 0..3u64 {
        let (landed, stop, reads) = (landed.clone(), stop.clone(), reads.clone());
        let title = t.title;
        threads.push(std::thread::spawn(move || {
            let mut seed = 0x9e37_79b9_7f4a_7c15u64 ^ r;
            while !stop.load(Ordering::Relaxed) {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                // (The last two blocks are read by no one: their owes stay.)
                let at = (seed as usize) % ((BLOCKS - 2) * BLOCK);
                let model = landed[at / BLOCK].read().unwrap();
                // SAFETY: the title's view; kept pages fault into the handler.
                let got = unsafe { ((title + at) as *const u8).read_volatile() };
                assert_eq!(got, model[at % BLOCK], "read at {at:#x}");
                drop(model);
                reads.fetch_add(1, Ordering::Relaxed);
            }
        }));
    }
    {
        let stop = stop.clone();
        let title = t.title;
        threads.push(std::thread::spawn(move || {
            let mut k = 0usize;
            while !stop.load(Ordering::Relaxed) {
                let block = k % BLOCKS;
                let protection = if k % 2 == 0 { PAGE_READONLY } else { RW };
                let mut old = 0;
                // SAFETY: the title's view; the guards' way.
                unsafe { protect((title + block * BLOCK) as *const _, BLOCK, protection, &mut old) };
                k += 1;
                std::thread::yield_now();
            }
        }));
    }
    let mut seed = 12345u64;
    let mut rand = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    for flight in 1..=600u64 {
        let block = rand() % BLOCKS;
        let whole = rand() % 4 == 0;
        let from = if whole { block * BLOCK } else { block * BLOCK + (rand() % BLOCK) / 4 * 4 };
        let len = if whole { BLOCK } else { (1 + rand() % (BLOCK / 4)).min(block * BLOCK + BLOCK - from) };
        // The flight is made (it may write the range), then its shaders
        // write; readers meanwhile see the last landing's bytes.
        declares(flight, &[(t.card.key(), t.title + from, t.title + from + len)]);
        let value = (flight % 250) as u8 + 1;
        let bytes: Vec<u8> = (0..len).map(|i| if (rand() + i) % 3 == 0 { value } else { 0 }).collect();
        {
            let mut card = t.card.card.lock().unwrap();
            for (i, &b) in bytes.iter().enumerate() {
                if b != 0 {
                    card[from + i] = b;
                }
            }
        }
        let mut model = landed[block].write().unwrap();
        landing(flight);
        let lazy = rand() % 3 != 0;
        let owed = lazy && t.owe(from, len, flight).is_ok();
        if !owed {
            // Landed as `land::piece_at` does: one piece, page by page
            // (sometimes another copy's).
            let now = t.card.card.lock().unwrap()[from..from + len].to_vec();
            let copy = if rand() % 8 == 0 { 1 } else { t.card.key() };
            let mut piece = begin(t.title + from, len, Some(t.ours + from), copy, &[(0, len)]).expect("kept");
            let mut at = from;
            while at < from + len {
                let end = ((at / PAGE + 1) * PAGE).min(from + len);
                // SAFETY: `now` and the CPU side, `end - at` bytes each.
                let done = unsafe {
                    piece.part(t.title + at, t.ours + at, now.as_ptr().add(at - from), (t.card.held + at) as *mut u8, end - at)
                };
                assert!(done.is_some());
                at = end;
            }
            piece.finish();
        }
        let card = t.card.card.lock().unwrap();
        model.copy_from_slice(&card[block * BLOCK..(block + 1) * BLOCK]);
        drop(card);
        drop(model);
        if flight % 50 == 0 {
            kernel_reading(t.title + (rand() % BLOCKS) * BLOCK, BLOCK);
        }
    }
    stop.store(true, Ordering::Relaxed);
    for thread in threads {
        thread.join().expect("a thread of the test");
    }
    assert!(reads.load(Ordering::Relaxed) > 1000);
    release(t.title, t.len, Why::Kernel);
    let card = t.card.card.lock().unwrap().clone();
    for at in 0..t.len {
        assert_eq!(t.ours_at(at), card[at], "title memory at {at:#x}");
        assert_eq!(t.card.held_at(at), card[at], "the CPU side at {at:#x}");
    }
    let after = counts();
    let d = |i: usize| after[i] - before[i];
    assert_eq!(d(n::LOST), 0);
    assert_eq!(d(n::UNFETCHED), 0);
    // Every way in was taken.
    for (what, i) in [("owed", n::OWED), ("aside", n::ASIDE), ("touch", n::IN_TOUCH), ("taken over", n::TAKEN_OVER)] {
        assert!(d(i) > 0, "{what}: {}", d(i));
    }
    eprintln!(
        "owed {} aside {} in on a touch {} (aside {}) taken over {} for a landing {} reads {}",
        d(n::OWED),
        d(n::ASIDE),
        d(n::IN_TOUCH),
        d(n::IN_ASIDE),
        d(n::TAKEN_OVER),
        d(n::IN_LANDING),
        reads.load(Ordering::Relaxed)
    );
}
