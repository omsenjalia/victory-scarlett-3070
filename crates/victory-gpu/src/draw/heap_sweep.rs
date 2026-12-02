//! Bounding spans of the buffer views of one descriptor heap, kept as slots change
//! (`VICTORY_INDEX_HEAP_SPANS=1`; off: `heap_buffer_pass` builds them from every slot's range at
//! every pass).
//!
//! Ported from ProjectLeonida/mandy d367675c (`LEONIDA_INDEX_HEAP_SPANS`, `draw/heap_sweep.rs`),
//! there frame -1.6 +-0.4 ms on an RTX 4060 Ti, -4.8 ms walking on an RX 6800. The spans given
//! are those the full rebuild gives (one per copy: the lowest start and highest end of its
//! slots' ranges); only their order differs, which was a hash map's before.

use std::sync::Arc;

use crate::host::ByCopy;

/// A copy and the span of title memory its slots' views cover.
pub(super) type Span<T> = (Arc<T>, u64, u64);

const NONE: u32 = u32::MAX;
/// A slot holds 0 (vacant) or a member index plus one. The top bit marks a slot seen anew in
/// the part being looked at again.
const SEEN: u32 = 1 << 31;

fn copy_key<T>(copy: &Arc<T>) -> usize {
    Arc::as_ptr(copy) as *const () as usize
}

#[derive(Default)]
struct Part {
    slots: Vec<u32>,
    revisiting: bool,
}

#[derive(Clone, Copy)]
struct Member {
    copy: u32,
    previous: u32,
    next: u32,
    from: u64,
    to: u64,
}

struct CopySpan<T> {
    span: Span<T>,
    head: u32,
    /// Members whose start is the span's start, and whose end is its end.
    low_count: u32,
    high_count: u32,
    /// An end was lost: made again from the members at [`IndexedSweep::finish`].
    dirty: bool,
}

impl<T> CopySpan<T> {
    fn include(&mut self, from: u64, to: u64) {
        if self.dirty {
            return;
        }
        if from < self.span.1 {
            self.span.1 = from;
            self.low_count = 0;
        }
        if self.span.2 < to {
            self.span.2 = to;
            self.high_count = 0;
        }
        self.low_count += u32::from(from == self.span.1);
        self.high_count += u32::from(to == self.span.2);
    }

    fn exclude(&mut self, from: u64, to: u64) {
        if self.dirty {
            return;
        }
        self.low_count -= u32::from(from == self.span.1);
        self.high_count -= u32::from(to == self.span.2);
        self.dirty = self.low_count == 0 || self.high_count == 0;
    }
}

/// Slots hold compact member indices; each live copy's members form a list, so losing an end
/// only walks the members of that copy.
pub(super) struct IndexedSweep<T> {
    /// Slot `s` lives in part `s % parts`, at `s / parts` (the parts of `HostHeap::buffer_slots_of`).
    parts: Vec<Part>,
    members: Vec<Member>,
    vacant_members: Vec<u32>,
    copies: Vec<Option<CopySpan<T>>>,
    vacant_copies: Vec<u32>,
    by_copy: ByCopy<u32>,
    views: u32,
}

impl<T> IndexedSweep<T> {
    pub(super) fn new(parts: usize) -> Self {
        Self {
            parts: (0..parts.max(1)).map(|_| Part::default()).collect(),
            members: Vec::new(),
            vacant_members: Vec::new(),
            copies: Vec::new(),
            vacant_copies: Vec::new(),
            by_copy: ByCopy::default(),
            views: 0,
        }
    }

    pub(super) fn clear(&mut self) {
        for part in &mut self.parts {
            part.slots.clear();
            part.revisiting = false;
        }
        self.members.clear();
        self.vacant_members.clear();
        self.copies.clear();
        self.vacant_copies.clear();
        self.by_copy.clear();
        self.views = 0;
    }

    /// The slots of `part` are looked at again: those not set anew by [`IndexedSweep::finish`]
    /// are gone then (as `HeapRanges::forget_part` forgets them at once).
    pub(super) fn forget_part(&mut self, part: u32) {
        let n = self.parts.len();
        let part = &mut self.parts[part as usize % n];
        if part.revisiting {
            for slot in &mut part.slots {
                *slot &= !SEEN;
            }
        }
        part.revisiting = true;
    }

    pub(super) fn set(&mut self, slot: u32, range: Option<Span<T>>) {
        let n = self.parts.len();
        let p = slot as usize % n;
        let at = slot as usize / n;
        let mark = if self.parts[p].revisiting { SEEN } else { 0 };
        let old = self.parts[p].slots.get(at).copied().unwrap_or(0) & !SEEN;
        let Some((owner, from, to)) = range else {
            if old != 0 {
                self.parts[p].slots[at] = 0;
                self.unlink(old - 1);
            }
            return;
        };
        if old != 0 {
            let member = &mut self.members[(old - 1) as usize];
            let copy = self.copies[member.copy as usize].as_mut().expect("a live member has a copy");
            if Arc::ptr_eq(&copy.span.0, &owner) {
                if (member.from, member.to) != (from, to) {
                    copy.exclude(member.from, member.to);
                    (member.from, member.to) = (from, to);
                    copy.include(from, to);
                }
                self.parts[p].slots[at] = old | mark;
                return;
            }
            self.unlink(old - 1);
        }
        let member = self.link(owner, from, to);
        let slots = &mut self.parts[p].slots;
        if slots.len() <= at {
            slots.resize(at + 1, 0);
        }
        slots[at] = (member + 1) | mark;
    }

    fn link(&mut self, owner: Arc<T>, from: u64, to: u64) -> u32 {
        let copies = &mut self.copies;
        let vacant = &mut self.vacant_copies;
        let copy = *self.by_copy.entry(copy_key(&owner)).or_insert_with(|| {
            let new = CopySpan { span: (owner, u64::MAX, 0), head: NONE, low_count: 0, high_count: 0, dirty: false };
            if let Some(id) = vacant.pop() {
                copies[id as usize] = Some(new);
                id
            } else {
                let id = u32::try_from(copies.len()).expect("too many heap buffer copies");
                copies.push(Some(new));
                id
            }
        });
        let span = copies[copy as usize].as_mut().expect("a copy just found");
        let node = Member { copy, previous: NONE, next: span.head, from, to };
        let index = if let Some(index) = self.vacant_members.pop() {
            self.members[index as usize] = node;
            index
        } else {
            let index = u32::try_from(self.members.len()).expect("too many heap views");
            assert!(index < SEEN - 1, "too many addressable heap views");
            self.members.push(node);
            index
        };
        if span.head != NONE {
            self.members[span.head as usize].previous = index;
        }
        span.head = index;
        span.include(from, to);
        self.views += 1;
        index
    }

    fn unlink(&mut self, index: u32) {
        let member = self.members[index as usize];
        let slot = &mut self.copies[member.copy as usize];
        let copy = slot.as_mut().expect("a live member has a copy");
        if member.previous == NONE {
            copy.head = member.next;
        } else {
            self.members[member.previous as usize].next = member.next;
        }
        if member.next != NONE {
            self.members[member.next as usize].previous = member.previous;
        }
        if copy.head == NONE {
            self.by_copy.remove(&copy_key(&copy.span.0));
            *slot = None;
            self.vacant_copies.push(member.copy);
        } else {
            copy.exclude(member.from, member.to);
        }
        self.vacant_members.push(index);
        self.views -= 1;
    }

    /// Ends a pass: the slots of parts looked at again and not seen anew are let go, and the
    /// spans that lost an end are made again from their members.
    pub(super) fn finish(&mut self) {
        for p in 0..self.parts.len() {
            if !std::mem::take(&mut self.parts[p].revisiting) {
                continue;
            }
            for at in 0..self.parts[p].slots.len() {
                let slot = &mut self.parts[p].slots[at];
                if *slot & SEEN != 0 {
                    *slot &= !SEEN;
                } else if *slot != 0 {
                    let member = std::mem::take(slot) - 1;
                    self.unlink(member);
                }
            }
        }
        for copy in self.copies.iter_mut().flatten() {
            if !copy.dirty {
                continue;
            }
            (copy.span.1, copy.span.2) = (u64::MAX, 0);
            (copy.low_count, copy.high_count, copy.dirty) = (0, 0, false);
            let mut index = copy.head;
            while index != NONE {
                let member = self.members[index as usize];
                copy.include(member.from, member.to);
                index = member.next;
            }
        }
    }

    /// Views (slots with a range) kept.
    pub(super) fn views(&self) -> u32 {
        self.views
    }

    /// The spans, one per copy (after [`IndexedSweep::finish`]).
    pub(super) fn values(&self) -> impl Iterator<Item = &Span<T>> {
        self.copies.iter().flatten().map(|copy| &copy.span)
    }
}

#[cfg(test)]
mod tests {
    use super::{IndexedSweep, Span};
    use std::sync::Arc;

    /// What the full rebuild gives: per copy, the lowest start and the highest end of the
    /// ranges of the slots that show it.
    fn naive(slots: &[Option<(usize, u64, u64)>]) -> Vec<(usize, u64, u64)> {
        let mut by: std::collections::BTreeMap<usize, (u64, u64)> = Default::default();
        for &(copy, from, to) in slots.iter().flatten() {
            let e = by.entry(copy).or_insert((from, to));
            *e = (e.0.min(from), e.1.max(to));
        }
        by.into_iter().map(|(c, (f, t))| (c, f, t)).collect()
    }

    fn spans(sweep: &mut IndexedSweep<usize>) -> Vec<(usize, u64, u64)> {
        sweep.finish();
        let mut out: Vec<(usize, u64, u64)> = sweep.values().map(|s: &Span<usize>| (*s.0, s.1, s.2)).collect();
        out.sort_unstable();
        out
    }

    /// Random passes as `heap_buffer_pass` makes them (all slots, a part and the written ones,
    /// or the written ones alone): the spans are always the full rebuild's, and the views the
    /// slots with a range.
    #[test]
    fn spans_kept_as_slots_change_are_the_rebuilt_ones() {
        const SLOTS: usize = 700;
        const PARTS: u32 = 16;
        const COPIES: usize = 9;
        let copies: Vec<Arc<usize>> = (0..COPIES).map(Arc::new).collect();
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut sweep = IndexedSweep::<usize>::new(PARTS as usize);
        // What the title's heap shows now, and what the kept state was told.
        let mut shown: Vec<Option<(usize, u64, u64)>> = vec![None; SLOTS];
        let mut kept: Vec<Option<(usize, u64, u64)>> = vec![None; SLOTS];
        for pass in 0..400u32 {
            // The title writes some slots.
            let mut written = Vec::new();
            for _ in 0..(next() % 40) {
                let slot = (next() % SLOTS as u64) as usize;
                shown[slot] = if next() % 5 == 0 {
                    None
                } else {
                    let from = next() % 1000 * 16;
                    Some(((next() % COPIES as u64) as usize, from, from + 16 + next() % 4096))
                };
                written.push(slot);
            }
            let tell = |sweep: &mut IndexedSweep<usize>, kept: &mut Vec<Option<(usize, u64, u64)>>, slot: usize| {
                kept[slot] = shown[slot];
                sweep.set(slot as u32, shown[slot].map(|(c, f, t)| (copies[c].clone(), f, t)));
            };
            match pass % 3 {
                0 if pass % 48 == 0 => {
                    sweep.clear();
                    kept.iter_mut().for_each(|k| *k = None);
                    for slot in 0..SLOTS {
                        tell(&mut sweep, &mut kept, slot);
                    }
                }
                1 => {
                    let part = pass % PARTS;
                    sweep.forget_part(part);
                    for slot in (part as usize..SLOTS).step_by(PARTS as usize) {
                        kept[slot] = None;
                    }
                    for slot in (part as usize..SLOTS).step_by(PARTS as usize) {
                        tell(&mut sweep, &mut kept, slot);
                    }
                    for &slot in &written {
                        tell(&mut sweep, &mut kept, slot);
                    }
                }
                _ => {
                    for &slot in &written {
                        tell(&mut sweep, &mut kept, slot);
                    }
                }
            }
            assert_eq!(spans(&mut sweep), naive(&kept), "pass {pass}");
            assert_eq!(sweep.views() as usize, kept.iter().flatten().count(), "pass {pass}");
        }
    }

    /// A part looked at again whose slots are not set anew loses them, and a slot moved to
    /// another copy leaves the first one's span.
    #[test]
    fn a_part_not_seen_again_is_let_go() {
        let (a, b) = (Arc::new(1usize), Arc::new(2usize));
        let mut sweep = IndexedSweep::<usize>::new(4);
        sweep.set(1, Some((a.clone(), 0, 10)));
        sweep.set(5, Some((a.clone(), 20, 30)));
        sweep.set(2, Some((b.clone(), 5, 6)));
        assert_eq!(spans(&mut sweep), [(1, 0, 30), (2, 5, 6)]);
        // Part 1 (slots 1, 5) looked at again: only slot 1 is still there.
        sweep.forget_part(1);
        sweep.set(1, Some((a.clone(), 0, 10)));
        assert_eq!(spans(&mut sweep), [(1, 0, 10), (2, 5, 6)]);
        // Slot 1 now shows b.
        sweep.set(1, Some((b.clone(), 100, 200)));
        assert_eq!(spans(&mut sweep), [(2, 5, 200)]);
        assert_eq!(sweep.views(), 2);
    }
}
