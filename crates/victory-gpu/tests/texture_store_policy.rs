//! Synthetic tests of the actual disk codec, LRU, and byte admission.
//! Also runs with rustc --edition=2024 --test, without D3D, a game, or third-party DLLs.
#[path = "../src/texstore/policy.rs"]
mod policy;
use policy::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, sync::Arc, thread};
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let p = std::env::temp_dir().join(format!(
                "victory-mips-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            if fs::create_dir(&p).is_ok() {
                return Self(p);
            }
        }
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn hash(data: &[u8]) -> u128 {
    data.iter()
        .fold(17u128, |a, b| a.wrapping_mul(257).wrapping_add(*b as u128))
}
fn record(id: u128, data: &[u8]) -> Record {
    Record {
        id,
        keys: vec![Key {
            shape: [32, 32, 1, 3],
            level: 1,
            digest: id,
        }],
        len: data.len() as u64,
        sum: hash(data),
    }
}
#[test]
fn admission_reserves_before_copy_and_releases() {
    let b = Budget::new(100);
    let x = b.reserve(1, 75, false).unwrap();
    assert!(b.reserve(2, 1, false).is_none());
    assert!(b.reserve(1, 2, true).is_none());
    let y = b.reserve(2, 25, true).unwrap();
    assert!(b.reserve(3, 1, true).is_none());
    drop(x);
    drop(y);
    assert_eq!(b.usage(), (0, 100));
    assert!(b.reserve(3, u64::MAX, true).is_none());
}
#[test]
fn concurrent_backpressure_never_exceeds_limit() {
    let b = Budget::new(96);
    let mut threads = vec![];
    for t in 0..12u128 {
        let b = b.clone();
        threads.push(thread::spawn(move || {
            for i in 0..2000 {
                if let Some(_permit) = b.reserve(1 + t, 12, i % 4 == 0) {
                    assert!(b.usage().0 <= 96);
                    thread::yield_now();
                }
            }
        }));
    }
    for t in threads {
        t.join().unwrap();
    }
    let (now, peak) = b.usage();
    assert_eq!(now, 0);
    assert!(peak <= 96 && peak >= 12);
}
#[test]
fn first_view_gets_priority_but_background_progresses() {
    let j = Jobs::default();
    j.push(99, false);
    for i in 0..6 {
        j.push(i, true);
    }
    assert_eq!(
        [j.pop(), j.pop(), j.pop(), j.pop(), j.pop()],
        [0, 1, 2, 99, 3]
    );
}
#[test]
fn ram_evicts_cold_and_duplicate_inserts_do_not_double_count() {
    let mut ram = Memory::default();
    let a = Arc::new(vec![1; 8]);
    for id in [1, 2, 2] {
        ram.put(id, a.clone(), 16);
    }
    assert_eq!(ram.bytes, 16);
    ram.get(1).unwrap();
    ram.put(3, a.clone(), 16);
    assert!(ram.get(2).is_none());
    assert_eq!(ram.bytes, 16);
    ram.put(4, Arc::new(vec![3; 17]), 16);
    assert!(ram.get(4).is_none());
    ram.remove(3);
    assert_eq!(ram.bytes, 8);
}
#[test]
fn validated_managed_files_only_and_legacy_untouched() {
    let temp = Temp::new();
    let legacy = temp.0.join("index.txt");
    fs::write(&legacy, b"legacy data").unwrap();
    let disk = Disk::open(&temp.0, hash).unwrap();
    let data = b"some pixels";
    let a = record(1, data);
    let b = record(2, data);
    disk.write(&a, data).unwrap();
    disk.write(&b, data).unwrap();
    assert!(disk.write(&a, data).is_err());
    let root = temp.0.join("victory-xcl-mips-v2");
    let foreign = root.join(format!("{:032x}.vtx", 7));
    fs::write(&foreign, b"not a record").unwrap();
    let (mut cat, other) = disk.scan().unwrap();
    assert_eq!(other, 12);
    assert_eq!(cat.keys(), 2);
    assert_eq!(cat.bytes, a.size() + b.size());
    assert_eq!(cat.get(&a.keys[0]).unwrap(), a);
    assert_eq!(cat.oldest().unwrap(), b);
    disk.remove(&b).unwrap();
    cat.remove(b.id);
    assert_eq!(disk.read(&a).unwrap().as_ref(), data);
    assert!(cat.get(&b.keys[0]).is_none());
    assert_eq!(cat.bytes, a.size());
    cat.invalidate(a.id);
    assert!(cat.get(&a.keys[0]).is_none());
    assert_eq!(cat.bytes, a.size()); // still on disk until verified eviction
    assert_eq!(cat.oldest().unwrap(), a);
    assert!(!cat.full() && cat.known(1));
    assert_eq!(fs::read(legacy).unwrap(), b"legacy data");
    assert_eq!(fs::read(foreign).unwrap(), b"not a record");
}
#[test]
fn corruption_and_truncation_are_misses() {
    let temp = Temp::new();
    let disk = Disk::open(&temp.0, hash).unwrap();
    let r = record(19, b"abc");
    disk.write(&r, b"abc").unwrap();
    let p = temp
        .0
        .join(format!("victory-xcl-mips-v2/{:032x}.vtx", r.id));
    let mut raw = fs::read(&p).unwrap();
    *raw.last_mut().unwrap() ^= 3;
    fs::write(&p, &raw).unwrap();
    assert!(disk.read(&r).is_err());
    raw.truncate(11);
    fs::write(&p, &raw).unwrap();
    assert!(disk.remove(&r).is_err());
    let (c, other) = disk.scan().unwrap();
    assert_eq!(c.keys(), 0);
    assert_eq!(other, 11);
}
#[test]
fn foreign_namespace_not_adopted() {
    let temp = Temp::new();
    let sub = temp.0.join("victory-xcl-mips-v2");
    fs::create_dir(&sub).unwrap();
    fs::write(sub.join("OWNER"), b"other app").unwrap();
    assert!(Disk::open(&temp.0, hash).is_err());
}
#[cfg(unix)]
#[test]
fn symlinks_into_foreign_files_never_followed_or_removed() {
    use std::os::unix::fs::symlink;
    let temp = Temp::new();
    let disk = Disk::open(&temp.0, hash).unwrap();
    let target = temp.0.join("untouched");
    fs::write(&target, b"untouched").unwrap();
    let r = record(4, b"data");
    let p = temp
        .0
        .join(format!("victory-xcl-mips-v2/{:032x}.vtx", r.id));
    symlink(&target, &p).unwrap();
    assert!(disk.read(&r).is_err());
    assert!(disk.write(&r, b"data").is_err());
    assert!(disk.remove(&r).is_err());
    assert_eq!(fs::read(&target).unwrap(), b"untouched");
}
