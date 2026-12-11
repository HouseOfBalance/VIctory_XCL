//! Pure preparation of recorded GpuWrite *metadata*. Nothing in this module can
//! dereference an address, look at a descriptor, submit D3D work, or set a fence.
use std::collections::{HashMap, HashSet};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
    mpsc::{SyncSender, sync_channel},
};

/// Scalar input: original index in the sealed step list, identity (not a
/// dereferenceable reference), start address, byte length.
pub(super) type Input = (usize, usize, usize, usize);
pub(super) struct Group {
    pub(super) step: usize,
    pub(super) copy: usize,
    pub(super) ranges: Vec<(usize, usize)>,
}
pub(super) type Plan = Vec<Group>;

fn prepare(input: &[Input]) -> Option<Plan> {
    let mut groups: Plan = Vec::new();
    let mut slots = HashMap::new();
    let mut seen = HashSet::new();
    for &(step, copy, start, len) in input {
        if !seen.insert((copy, start, len)) {
            continue;
        }
        let end = start.checked_add(len)?;
        let index = *slots.entry(copy).or_insert_with(|| {
            let i = groups.len();
            groups.push(Group {
                step,
                copy,
                ranges: Vec::new(),
            });
            i
        });
        groups[index].ranges.push((start, end));
    }
    Some(groups)
}

// The reservation is acquired BEFORE scanning metadata. Remains alive while
// the computation or any attached hint still exists: even if submission has
// outrun the helper, a second speculative batch cannot accumulate behind it.
pub(super) struct Reservation(&'static AtomicBool);
impl Drop for Reservation {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
pub(super) fn reserve(slot: &'static AtomicBool) -> Option<Reservation> {
    slot.compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
        .ok()
        .map(|_| Reservation(slot))
}

pub(super) struct Batch {
    ready: OnceLock<Vec<Option<Plan>>>,
    _reservation: Reservation,
}
pub(super) type Ticket = Arc<Batch>;
type Request = (Vec<Vec<Input>>, Ticket);

pub(super) fn ready(ticket: &Ticket, index: usize) -> Option<&Plan> {
    ticket.ready.get()?.get(index)?.as_ref()
}

pub(super) fn dispatch(reservation: Reservation, input: Vec<Vec<Input>>) -> Option<Ticket> {
    static WORKER: OnceLock<Option<SyncSender<Request>>> = OnceLock::new();
    let worker = WORKER
        .get_or_init(|| {
            let (tx, rx) = sync_channel::<Request>(1);
            std::thread::Builder::new()
                .name("victory-declaration-plan".into())
                .spawn(move || {
                    while let Ok((input, ticket)) = rx.recv() {
                        let output = input.iter().map(|list| prepare(list)).collect();
                        let _ = ticket.ready.set(output);
                    }
                })
                .ok()?;
            Some(tx)
        })
        .as_ref()?;
    let ticket = Arc::new(Batch {
        ready: OnceLock::new(),
        _reservation: reservation,
    });
    worker.try_send((input, Arc::clone(&ticket))).ok()?;
    Some(ticket)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_reference_order_and_only_exact_duplicates_are_removed() {
        let rows = [
            (1, 9, 100, 8),
            (2, 1, 8, 4),
            (4, 9, 104, 8),
            (6, 9, 100, 8),
            (7, 1, 8, 0),
        ];
        let v = prepare(&rows).unwrap();
        assert_eq!(
            (v[0].step, v[0].copy, &v[0].ranges[..]),
            (1, 9, &[(100, 108), (104, 112)][..])
        );
        assert_eq!(
            (v[1].step, v[1].copy, &v[1].ranges[..]),
            (2, 1, &[(8, 12), (8, 8)][..])
        );
        assert_eq!(v.len(), 2);
        assert!(prepare(&[(0, 1, usize::MAX, 8)]).is_none());
    }
    #[test]
    fn one_unconsumed_batch_no_cross_list_mixing() {
        static SLOT: AtomicBool = AtomicBool::new(false);
        let a = reserve(&SLOT).unwrap();
        assert!(reserve(&SLOT).is_none());
        let t = dispatch(a, vec![vec![(4, 22, 8, 2)], vec![], vec![(0, 11, 4, 4)]]).unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while ready(&t, 0).is_none() {
            assert!(std::time::Instant::now() < until);
            std::thread::yield_now();
        }
        assert_eq!(ready(&t, 0).unwrap()[0].copy, 22);
        assert!(ready(&t, 1).unwrap().is_empty());
        assert_eq!(ready(&t, 2).unwrap()[0].ranges, [(4, 8)]);
        assert!(ready(&t, 3).is_none());
        let last = Arc::clone(&t);
        drop(t);
        assert!(reserve(&SLOT).is_none());
        drop(last);
        while SLOT.load(Ordering::Acquire) {
            assert!(std::time::Instant::now() < until);
            std::thread::yield_now();
        }
        assert!(reserve(&SLOT).is_some());
    }
    #[test]
    fn prepared_lists_compose_like_direct_scan_including_repeated_lists() {
        // A deterministic trace with aliases across lists, overlapping ranges
        // and repeated lists (including one empty list). No live GPU objects.
        let lists: Vec<Vec<Input>> = (0..11)
            .map(|k| {
                (0..k * 16)
                    .map(|i| (i, (i + k) % 7, (i * 13 + k * 4) % 57, i % 5))
                    .collect()
            })
            .collect();
        let runs = [0, 6, 7, 6, 4, 8, 0, 2, 5, 9, 10, 2, 1];
        let direct: Vec<_> = runs
            .iter()
            .flat_map(|&i| lists[i].iter().copied())
            .collect();
        let expected: Vec<_> = prepare(&direct)
            .unwrap()
            .into_iter()
            .map(|g| (g.copy, g.ranges))
            .collect();
        let mut grouped = Vec::new();
        for &i in &runs {
            for g in prepare(&lists[i]).unwrap() {
                for (a, b) in g.ranges {
                    grouped.push((0, g.copy, a, b - a));
                }
            }
        }
        let got: Vec<_> = prepare(&grouped)
            .unwrap()
            .into_iter()
            .map(|g| (g.copy, g.ranges))
            .collect();
        assert_eq!(got, expected);
    }
    #[test]
    fn no_read_or_barrier_data_in_the_plan() {
        enum Event {
            Write(Input),
            Read(u64),
            Fence,
            Present,
        }
        let events = [
            Event::Read(1),
            Event::Write((1, 8, 1, 3)),
            Event::Fence,
            Event::Read(2),
            Event::Write((4, 8, 1, 3)),
            Event::Present,
        ];
        let snapshot: Vec<_> = events
            .iter()
            .filter_map(|e| {
                if let Event::Write(x) = e {
                    Some(*x)
                } else {
                    None
                }
            })
            .collect();
        let expected = prepare(&snapshot).unwrap();
        assert_eq!(expected[0].ranges, [(1, 4)]);
        let obs: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                Event::Read(n) => Some(*n),
                Event::Fence => Some(90),
                Event::Present => Some(99),
                _ => None,
            })
            .collect();
        assert_eq!(obs, [1, 90, 2, 99]);
    }
}
