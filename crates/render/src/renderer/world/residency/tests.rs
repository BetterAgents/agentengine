use super::*;

fn request(id: u64, bytes: u64) -> Request {
    Request { key: Key { kind: Kind::Mesh, id, part: 0 }, cell: id, door: false, distance: id, bytes }
}

fn prepared(queue: &mut Queue, request: Request) -> Job {
    let job = queue.request(request).unwrap();
    assert_eq!(queue.ready(job, request.bytes), Ok(true));
    job
}

fn drain(queue: &mut Queue, exact: bool) -> Result<(Progress, Vec<Action>), Fault> {
    let mut actions = Vec::new();
    let progress = queue.drain(exact, |action| {
        actions.push(action);
        Ok(())
    })?;
    Ok((progress, actions))
}

fn uploads(queue: &mut Queue) -> Vec<Key> {
    drain(queue, false)
        .unwrap()
        .1
        .into_iter()
        .map(|action| match action {
            Action::Upload { job, .. } => job.key,
            Action::Evict(_) => panic!("unexpected eviction"),
        })
        .collect()
}

#[test]
fn doors_then_distance_then_key_regardless_of_view_and_worker_order() {
    let door = Request { door: true, distance: 90, ..request(4, 1) };
    let far = request(8, 1);
    let near = Request { distance: 1, ..far };
    let tie = Request { distance: 2, ..request(3, 1) };
    let other = request(2, 1);
    let asks = [far, tie, door, near, other];
    for (reverse_views, reverse_workers) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut queue = Queue::new(4, 0);
        queue.begin_picture(4);
        let mut asks = asks;
        if reverse_views {
            asks.reverse();
        }
        let mut jobs: Vec<_> = asks.into_iter().filter_map(|r| queue.request(r)).collect();
        assert_eq!(jobs.len(), 4);
        if reverse_workers {
            jobs.reverse();
        }
        for job in jobs {
            assert!(queue.ready(job, 1).unwrap());
        }
        assert_eq!(uploads(&mut queue), [door.key, near.key, other.key, tie.key]);
    }
}

#[test]
fn exact_requires_room_for_the_whole_picture_and_live_can_skip_a_blocked_job() {
    let mut queue = Queue::new(10, 0);
    queue.begin_picture(10);
    let first = prepared(&mut queue, request(1, 7));
    let blocked = prepared(&mut queue, request(2, 4));
    let last = prepared(&mut queue, request(3, 3));
    let fault = Fault::Pinned { key: blocked.key, bytes: 4, available: 3 };
    assert_eq!(queue.drain::<Fault>(true, |_| panic!("over limit")).unwrap_err(), fault);
    let (progress, actions) = drain(&mut queue, false).unwrap();
    assert_eq!(progress.blocked, Some(fault));
    assert_eq!((progress.uploaded, progress.pending), (10, 1));
    assert_eq!(
        actions,
        [Action::Upload { job: first, range: 0..7, bytes: 7 }, Action::Upload { job: last, range: 0..3, bytes: 3 }]
    );
}

#[test]
fn another_view_uses_the_same_budget_and_a_late_door_does_not_block_ready_work() {
    let mut queue = Queue::new(20, 0);
    queue.begin_picture(5);
    let door = Request { door: true, ..request(2, 4) };
    let late = queue.request(door).unwrap();
    let other = prepared(&mut queue, request(1, 3));
    assert_eq!(uploads(&mut queue), [other.key]);
    assert!(queue.request(door).is_none());
    assert!(queue.ready(late, 4).unwrap());
    let (progress, actions) = drain(&mut queue, false).unwrap();
    assert_eq!((progress.uploaded, progress.pending), (2, 1));
    assert_eq!(actions, [Action::Upload { job: late, range: 0..2, bytes: 4 }]);
    assert!(uploads(&mut queue).is_empty());
    assert_eq!(queue.totals().all, Bytes { uploaded: 5, resident: 3, staging: 4, queued: 2 });
}

#[test]
fn large_upload_keeps_its_allocation_and_never_publishes_a_prefix() {
    let mut queue = Queue::new(12, 0);
    let big = prepared(&mut queue, request(1, 11));
    let small = prepared(&mut queue, request(2, 1));
    for start in [0, 4] {
        queue.begin_picture(4);
        let (progress, actions) = drain(&mut queue, false).unwrap();
        assert_eq!(actions, [Action::Upload { job: big, range: start..start + 4, bytes: 11 }]);
        assert_eq!((progress.uploaded, progress.pending), (4, 2));
        assert!(!queue.pin(big.key));
        assert_eq!(queue.totals().all.staging, 11);
    }
    queue.begin_picture(4);
    let (progress, actions) = drain(&mut queue, false).unwrap();
    assert_eq!(progress.pending, 0);
    assert_eq!(
        actions,
        [Action::Upload { job: big, range: 8..11, bytes: 11 }, Action::Upload { job: small, range: 0..1, bytes: 1 }]
    );
    assert!(queue.pin(big.key));
    assert_eq!(queue.totals().all, Bytes { resident: 12, uploaded: 4, ..Bytes::default() });
}

#[test]
fn a_later_door_cannot_take_the_space_reserved_for_a_partial_copy() {
    let mut queue = Queue::new(10, 0);
    queue.begin_picture(2);
    let big = prepared(&mut queue, request(1, 8));
    assert_eq!(drain(&mut queue, false).unwrap().0.uploaded, 2);
    queue.begin_picture(6);
    let door = prepared(&mut queue, Request { door: true, ..request(2, 3) });
    let (progress, actions) = drain(&mut queue, false).unwrap();
    assert_eq!(progress.blocked, Some(Fault::Pinned { key: door.key, bytes: 3, available: 2 }));
    assert_eq!(actions, [Action::Upload { job: big, range: 2..8, bytes: 8 }]);
    queue.begin_picture(3);
    let (_, actions) = drain(&mut queue, false).unwrap();
    assert_eq!(actions, [Action::Evict(big.key), Action::Upload { job: door, range: 0..3, bytes: 3 }]);
}

#[test]
fn exact_preflights_late_workers_then_copies_the_remaining_ranges_without_a_frame_limit() {
    let mut queue = Queue::new(13, 0);
    queue.begin_picture(2);
    let first = prepared(&mut queue, request(1, 7));
    let late = queue.request(request(2, 6)).unwrap();
    assert_eq!(drain(&mut queue, false).unwrap().0.uploaded, 2);
    let fault = queue.drain::<Fault>(true, |_| panic!("late worker")).unwrap_err();
    assert_eq!(fault, Fault::Late(late));
    assert!(fault.to_string().contains("exact picture"));
    assert!(!fault.fix().is_empty());
    assert!(queue.ready(late, 6).unwrap());
    let (progress, actions) = drain(&mut queue, true).unwrap();
    assert_eq!((progress.uploaded, progress.pending), (11, 0));
    assert_eq!(
        actions,
        [Action::Upload { job: first, range: 2..7, bytes: 7 }, Action::Upload { job: late, range: 0..6, bytes: 6 }]
    );
    assert_eq!(queue.totals().all.uploaded, 13);
    assert!(drain(&mut queue, true).unwrap().1.is_empty());
}

#[test]
fn cancel_releases_staging_and_rejects_stale_completions_even_after_reentry() {
    let mut queue = Queue::new(8, 0);
    queue.begin_picture(3);
    let r = request(1, 8);
    let stale = queue.request(r).unwrap();
    assert!(queue.cancel(stale));
    let current = queue.request(r).unwrap();
    assert!(!queue.ready(stale, 8).unwrap());
    assert!(!queue.cancel(stale));
    assert!(queue.ready(current, 8).unwrap());
    assert!(!queue.ready(current, 6).unwrap());
    drain(&mut queue, false).unwrap();
    assert_eq!(queue.release(r.cell), [current]);
    assert_eq!(queue.totals().all, Bytes { uploaded: 3, ..Bytes::default() });
    let next = prepared(&mut queue, r);
    assert_eq!(drain(&mut queue, true).unwrap().0.uploaded, 8);
    assert!(!queue.cancel(next));
}

#[test]
fn changing_views_and_released_cells_leave_no_old_priority() {
    let mut queue = Queue::new(8, 0);
    queue.begin_picture(0);
    let far = request(6, 1);
    let other = prepared(&mut queue, request(3, 1));
    prepared(&mut queue, Request { distance: 0, ..far });
    queue.request(Request { door: true, cell: 9, ..far });
    assert!(uploads(&mut queue).is_empty());
    queue.begin_picture(2);
    queue.request(far);
    assert!(queue.release(9).is_empty());
    assert_eq!(uploads(&mut queue), [other.key, far.key]);
}

#[test]
fn shared_bytes_follow_the_lowest_owner_and_pages_are_independent() {
    let mut queue = Queue::new(20, 0);
    queue.begin_picture(20);
    for kind in [Kind::Mesh, Kind::Assembly, Kind::MultiMesh, Kind::Texture, Kind::Page] {
        let r = Request { key: Key { kind, id: 1, part: 0 }, ..request(8, 10) };
        let job = queue.request(r).unwrap();
        assert!(queue.request(Request { cell: 3, ..r }).is_none());
        assert!(queue.ready(job, 3).unwrap());
    }
    prepared(&mut queue, Request { key: Key { kind: Kind::Page, id: 1, part: 1 }, ..request(8, 5) });
    assert_eq!(queue.totals().all.queued, 20);
    assert_eq!(uploads(&mut queue).len(), 6);
    let totals = queue.totals();
    assert_eq!(totals.by_kind[&Kind::Page].resident, 8);
    assert_eq!(totals.by_kind[&Kind::Texture].uploaded, 3);
    assert_eq!(totals.by_cell[&Some(3)].resident, 15);
    assert_eq!(totals.by_cell[&Some(8)].resident, 5);
    queue.release(3);
    let totals = queue.totals();
    assert_eq!(totals.by_cell[&Some(8)].resident, 20);
    assert_eq!(totals.by_cell[&Some(3)].uploaded, 15);
    queue.release(8);
    queue.begin_picture(20);
    let totals = queue.totals();
    assert_eq!(totals.by_cell.len(), 1);
    assert_eq!(totals.by_cell[&None].resident, 20);
}

#[test]
fn visible_fallback_and_warmup_survive_pressure_even_after_release() {
    let mut queue = Queue::new(10, 2);
    queue.begin_picture(10);
    let old = prepared(&mut queue, request(1, 5)).key;
    let warm = prepared(&mut queue, request(2, 2)).key;
    drain(&mut queue, false).unwrap();
    queue.release(1);
    queue.begin_picture(10);
    let new = prepared(&mut queue, request(3, 4));
    assert_eq!(queue.visible(new.key, Some(old)), Some(old));
    assert!(queue.pin(warm));
    let blocked = Fault::Pinned { key: new.key, bytes: 4, available: 3 };
    assert_eq!(drain(&mut queue, true).unwrap_err(), blocked);
    let (progress, actions) = drain(&mut queue, false).unwrap();
    assert_eq!(progress.blocked, Some(blocked));
    assert!(actions.is_empty());
    queue.begin_picture(10);
    assert_eq!(queue.visible(new.key, Some(old)), Some(old));
    let (_, actions) = drain(&mut queue, false).unwrap();
    assert_eq!(actions, [Action::Evict(warm), Action::Upload { job: new, range: 0..4, bytes: 4 }]);
    assert_eq!(queue.visible(new.key, Some(old)), Some(new.key));
    assert_eq!(queue.totals().all.resident, 9);
}

#[test]
fn eviction_uses_last_picture_then_key_and_makes_room_for_the_margin() {
    let mut queue = Queue::new(12, 3);
    queue.begin_picture(12);
    let [a, b, c] = [3, 2, 1].map(|id| prepared(&mut queue, request(id, 4)).key);
    drain(&mut queue, false).unwrap();
    queue.begin_picture(0);
    assert!(queue.pin(c));
    queue.begin_picture(3);
    let next = prepared(&mut queue, request(4, 3));
    let (_, actions) = drain(&mut queue, false).unwrap();
    assert_eq!(actions, [Action::Evict(b), Action::Evict(a), Action::Upload { job: next, range: 0..3, bytes: 3 }]);
    assert!(queue.pin(c));
    assert_eq!(queue.totals().all.resident, 7);
}

#[test]
fn impossible_allocations_and_failed_copies_do_not_consume_budget() {
    let mut queue = Queue::new(6, 0);
    queue.begin_picture(4);
    let job = queue.request(request(1, 3)).unwrap();
    for bytes in [0, 7] {
        assert_eq!(queue.ready(job, bytes), Err(Fault::Size { key: job.key, bytes, limit: 6 }));
    }
    assert!(queue.ready(job, 6).unwrap());
    let failed = Fault::Late(job);
    assert_eq!(queue.drain(false, |_| Err(failed)).unwrap_err(), failed);
    assert_eq!(queue.totals().all, Bytes { queued: 6, ..Bytes::default() });
    assert_eq!(drain(&mut queue, false).unwrap().1, [Action::Upload { job, range: 0..4, bytes: 6 }]);
}

#[test]
fn repeated_crossings_bound_the_cache_and_leave_no_abandoned_workers() {
    let mut queue = Queue::new(12, 0);
    for cell in 1..=20 {
        queue.begin_picture(4);
        prepared(&mut queue, request(cell, 4));
        let worker = queue.request(Request { cell, ..request(100 + cell, 1) }).unwrap();
        drain(&mut queue, false).unwrap();
        assert_eq!(queue.release(cell), [worker]);
        assert!(!queue.ready(worker, 1).unwrap());
        let totals = queue.totals();
        assert_eq!(totals.all.resident, cell.min(3) * 4);
        assert_eq!(totals.all.queued, 0);
        assert!(totals.by_cell.len() <= 2);
        assert_eq!(queue.items.len(), cell.min(3) as usize);
        assert!(queue.pending.is_empty());
    }
}

#[test]
fn charge_actual_blocks_and_finish_a_partly_warmed_chain() {
    let mut queue = Queue::new(100, 0);
    queue.begin_picture(18);
    let a = prepared(&mut queue, request(1, 48));
    let b = prepared(&mut queue, request(2, 8));
    let got: Progress = queue
        .copy::<Fault>(false, |action| {
            let Action::Upload { job, range, .. } = action else { unreachable!() };
            if job == a {
                assert_eq!(range, 0..18);
                Ok(Some((16, true)))
            } else {
                assert_eq!(job, b);
                assert_eq!(range, 0..2);
                Ok(Some((0, false)))
            }
        })
        .unwrap();
    assert_eq!(got.uploaded, 16);
    assert_eq!(got.pending, 1);
    assert_eq!(queue.totals().all, Bytes { resident: 48, staging: 0, queued: 8, uploaded: 16 });
    queue.begin_picture(20);
    queue.request(request(1, 48));
    assert_eq!(queue.retire(), [b]);
    assert_eq!(queue.totals().all.queued, 0);
}
