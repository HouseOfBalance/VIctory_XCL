//! Uses the same allocation-admission and retirement predicates as the real
//! texture pool; can run on Linux without a Windows SDK or adapter.
#[path = "../src/pool/adaptive.rs"]
mod adaptive;
use adaptive::{BLOCK_BYTES as B, Policy as P, reusable};

fn ample() -> P {
    let mut p = P::COLD;
    for i in 0..2 {
        p.sample(Some((8 << 30, 3 << 30)), true, false, i * 1000);
    }
    p
}

#[test]
fn two_fresh_cool_readings_restore_speculation_and_hot_reading_stops_it_immediately() {
    let mut p = ample();
    assert_eq!(p.keep(), 5); // 8 GiB / 24, rounded down to 64 MiB heaps
    assert!(p.admit(1000, 0));
    p.sample(Some((100 * B, 90 * B)), true, false, 2000);
    assert_eq!(p.keep(), 2);
    assert!(!p.admit(2000, 0));
    p.sample(Some((100 * B, 80 * B)), true, false, 3000);
    p.sample(Some((100 * B, 81 * B)), true, false, 4000);
    p.sample(Some((100 * B, 80 * B)), true, false, 5000);
    assert!(!p.admit(5000, 0));
    p.sample(Some((100 * B, 80 * B)), true, false, 6000);
    assert!(p.admit(6000, 0));
}

#[test]
fn absent_zero_over_budget_and_missing_reserve_fail_closed() {
    for s in [
        None,
        Some((0, 1)),
        Some((u64::MAX - 1, u64::MAX)),
        Some((B * 3, B)),
    ] {
        let mut p = ample();
        p.sample(s, true, false, 2000);
        assert!(!p.admit(2000, 0));
    }
}

#[test]
fn stale_clock_gaps_disable_growth_until_recovery() {
    let mut p = ample();
    assert!(!p.admit(999, 0));
    assert!(p.admit(3500, 0));
    assert!(!p.admit(3501, 0));
    p.sample(Some((8 << 30, 0)), true, false, 3600);
    assert!(!p.admit(3600, 0));
    p.sample(Some((8 << 30, 0)), true, false, 4600);
    assert!(p.admit(4600, 0));
}

#[test]
fn idle_budget_and_per_sample_credit_both_cap_speculative_growth() {
    let mut p = ample();
    assert!(!p.admit(1000, p.keep()));
    let k = p.keep();
    for _ in 0..k {
        assert!(p.admit(1000, 0));
        p.allocated(); // any new heap, including a demanded one
    }
    assert!(!p.admit(1000, 0));
    let mut p = P::COLD;
    p.sample(Some((u64::MAX, 0)), true, false, 0);
    p.sample(Some((u64::MAX, 0)), true, false, 1000);
    assert_eq!(p.keep(), 8);
}

#[test]
fn keep_override_and_host_pressure_cannot_be_overridden_by_a_large_gpu() {
    for (keep, pressure) in [(false, false), (true, true)] {
        let mut p = ample();
        p.sample(Some((64 << 30, 0)), keep, pressure, 2000);
        assert_eq!(p.keep(), 2);
        assert!(!p.admit(2000, 0));
    }
}

#[test]
fn wall_time_and_gpu_completion_are_both_required_before_reuse_or_trim() {
    assert!(!reusable(1000, 1001, 10, 10));
    assert!(!reusable(100_000, 1001, 9, 10));
    assert!(reusable(1001, 1001, 10, 10));
    assert!(reusable(1001, 1001, 0, 0)); // legacy/staging
}

#[test]
fn headroom_not_physical_card_size_controls_allocation() {
    let mut p = ample();
    // 2 GiB - 1,702 MiB in use - 256 MiB reserve = 90 MiB: one optional heap.
    p.sample(Some((2048 << 20, 1702 << 20)), true, false, 2000);
    assert_eq!(p.keep(), 1);
    assert!(p.admit(2000, 0));
    assert!(!p.admit(2000, 1));
}
