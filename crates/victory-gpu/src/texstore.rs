//! Optional cache for larger mip levels; configured by VICTORY_TEXTURE_STORE.
//! Soft failure always falls back to the title's normal streaming path. See
//! docs/texture-store.md for limits, persistence and legacy compatibility.
mod policy;
use policy::{Budget, Catalog, Disk, Jobs, Key, Memory, Permit, Record};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
pub(crate) type Shape = [u32; 4];
pub(crate) const MIN_PREFIX: u64 = 32 << 10;
pub(crate) static PREFILLED: AtomicU64 = AtomicU64::new(0);
const MIB: u64 = 1 << 20;
const DEMAND_TTL: Duration = Duration::from_secs(15);
struct State {
    catalog: Catalog,
    ram: Memory,
    // Exact low-mip keys recently requested by the first-view path.
    demand: VecDeque<(Key, Instant)>,
    foreign_bytes: u64,
}
struct Store {
    disk: Disk,
    state: Mutex<State>,
    jobs: Arc<Jobs<Job>>,
    budget: Arc<Budget>,
    disk_limit: u64,
    ram_limit: u64,
    writes: AtomicBool,
    startup: u64,
    asked: AtomicU64,
    hit: AtomicU64,
    from_disk: AtomicU64,
    deferred: AtomicU64,
    urgent: AtomicU64,
    evicted: AtomicU64,
    bad: AtomicU64,
    written: AtomicU64,
}
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}
fn mib(name: &str, default: u64, max: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(default)
        .min(max)
        * MIB
}
fn hash(data: &[u8]) -> u128 {
    u128::from_le_bytes(blake3::hash(data).as_bytes()[..16].try_into().unwrap())
}
fn store() -> Option<&'static Arc<Store>> {
    static STORE: OnceLock<Option<Arc<Store>>> = OnceLock::new();
    STORE
        .get_or_init(|| {
            let parent = PathBuf::from(
                std::env::var_os("VICTORY_TEXTURE_STORE").filter(|v| !v.is_empty() && v != "0")?,
            );
            let disk = Disk::open(&parent, hash).ok()?;
            let (catalog, foreign_bytes) = disk.scan().ok()?;
            let startup = catalog.keys() as u64;
            let s = Arc::new(Store {
                disk,
                state: Mutex::new(State {
                    catalog,
                    ram: Memory::default(),
                    demand: VecDeque::new(),
                    foreign_bytes,
                }),
                budget: Budget::new(mib("VICTORY_TEXTURE_QUEUE_MIB", 256, 4096)),
                jobs: Arc::default(),
                disk_limit: mib("VICTORY_TEXTURE_DISK_MIB", 8192, 1048576),
                ram_limit: mib("VICTORY_TEXTURE_RAM_MIB", 512, 16384),
                writes: AtomicBool::new(true),
                startup,
                asked: 0.into(),
                hit: 0.into(),
                from_disk: 0.into(),
                deferred: 0.into(),
                urgent: 0.into(),
                evicted: 0.into(),
                bad: 0.into(),
                written: 0.into(),
            });
            let worker = s.clone();
            std::thread::Builder::new()
                .name("texture store".into())
                .spawn(move || {
                    // The sole disk mutator; no render thread holds the state lock over disk I/O.
                    let _ = trim(&worker, 0);
                    loop {
                        let job = worker.jobs.pop();
                        if worker.writes.load(Relaxed) {
                            process(&worker, job);
                        }
                    }
                })
                .ok()?;
            Some(s)
        })
        .as_ref()
}
pub(crate) fn on() -> bool {
    store().is_some()
}
pub(crate) fn key_levels(layout: &victory_formats::texture::Layout, mips: u32) -> Vec<(u32, u64)> {
    if layout.slices != 1 || mips > 32 || layout.mips.len() < mips as usize {
        return Vec::new();
    }
    (1..mips)
        .filter(|&k| crate::resource::read_from(layout, k) == k)
        .map(|k| (k, layout.bytes_from(k)))
        .filter(|&(_, n)| n >= MIN_PREFIX && n < layout.size)
        .collect()
}
struct Job {
    id: u128,
    keys: Vec<(u32, u64)>,
    shape: Shape,
    layout: victory_formats::texture::Layout,
    tiled: Vec<u8>,
    parts: Vec<(u64, u32, u32)>,
    end: usize,
    _permit: Permit,
}
pub(crate) fn keep(
    shape: Shape,
    layout: &victory_formats::texture::Layout,
    tiled: &[u8],
    parts: Vec<(u64, u32, u32)>,
) {
    let Some(s) = store() else {
        return;
    };
    if !s.writes.load(Relaxed) || s.disk_limit == 0 {
        return;
    }
    let keys = key_levels(layout, shape[3]);
    let Some(&(top, _)) = keys.last() else {
        return;
    };
    let Some(end) = parts
        .get(top as usize)
        .and_then(|p| usize::try_from(p.0).ok())
    else {
        return;
    };
    if end == 0
        || end as u64 > s.disk_limit
        || end as u64 > 1024 * MIB
        || tiled.len() as u64 != layout.size
    {
        return;
    }
    let mut tag = [0u8; 32];
    tag[..16].copy_from_slice(&crate::texture::digest(tiled).0.to_le_bytes());
    for (i, x) in shape.iter().enumerate() {
        tag[16 + i * 4..20 + i * 4].copy_from_slice(&x.to_le_bytes());
    }
    let id = hash(&tag);
    let candidates: Vec<Key> = {
        let mut st = lock(&s.state);
        if st.catalog.known(id) {
            return;
        }
        let now = Instant::now();
        st.demand
            .retain(|(_, t)| now.duration_since(*t) <= DEMAND_TTL);
        st.demand
            .iter()
            .filter(|(k, _)| k.shape == shape)
            .map(|(k, _)| *k)
            .collect()
    };
    // Demand only if an actual first-view miss has the same shape, level AND
    // prefix bytes. A similar-looking texture is not evidence of demand.
    let demand = !candidates.is_empty()
        && keys.iter().any(|&(level, n)| {
            let mut same = candidates.iter().filter(|k| k.level == level).peekable();
            if same.peek().is_none() {
                return false;
            }
            tiled.get(..n as usize).is_some_and(|prefix| {
                let digest = crate::texture::digest(prefix).0;
                same.any(|k| k.digest == digest)
            })
        });
    let Some(cost) = (tiled.len() as u64).checked_add(end as u64) else {
        return;
    };
    // Keep this permit through copying, queuing, detiling AND disk write.
    let Some(permit) = s.budget.reserve(id, cost, demand) else {
        s.deferred.fetch_add(1, Relaxed);
        return;
    };
    let mut copy = Vec::new();
    if copy.try_reserve_exact(tiled.len()).is_err() {
        s.deferred.fetch_add(1, Relaxed);
        return;
    }
    copy.extend_from_slice(tiled);
    if demand {
        s.urgent.fetch_add(1, Relaxed);
    }
    s.jobs.push(
        Job {
            id,
            keys,
            shape,
            layout: layout.clone(),
            tiled: copy,
            parts,
            end,
            _permit: permit,
        },
        demand,
    )
}
fn trim(s: &Store, needed: u64) -> bool {
    loop {
        let victim = {
            let st = lock(&s.state);
            let room = s.disk_limit.saturating_sub(st.foreign_bytes);
            if needed > room {
                return false;
            }
            if st.catalog.bytes <= room - needed && (needed == 0 || !st.catalog.full()) {
                return true;
            }
            st.catalog.oldest()
        };
        let Some(victim) = victim else {
            return false;
        };
        if s.disk.remove(&victim).is_err() {
            return false;
        }
        let mut st = lock(&s.state);
        st.catalog.remove(victim.id);
        st.ram.remove(victim.id);
        s.evicted.fetch_add(1, Relaxed);
    }
}
fn make_record(job: &Job) -> Option<(Record, Arc<Vec<u8>>)> {
    let keys: Vec<Key> = job
        .keys
        .iter()
        .map(|&(level, n)| {
            Some(Key {
                shape: job.shape,
                level,
                digest: crate::texture::digest(job.tiled.get(..usize::try_from(n).ok()?)?).0,
            })
        })
        .collect::<Option<_>>()?;
    let top = keys.last()?.level as usize;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(job.end).ok()?;
    bytes.resize(job.end, 0);
    for (i, &(at, pitch, rows)) in job.parts.iter().take(top).enumerate() {
        let at = usize::try_from(at).ok()?;
        let pitch = pitch as usize;
        let len = pitch
            .checked_mul(rows as usize)?
            .min(bytes.len().checked_sub(at)?);
        job.layout
            .detile(
                &job.tiled,
                i as u32,
                0,
                bytes.get_mut(at..at.checked_add(len)?)?,
                pitch,
                len,
            )
            .ok()?;
    }
    Some((
        Record {
            id: job.id,
            keys,
            len: bytes.len() as u64,
            sum: hash(&bytes),
        },
        Arc::new(bytes),
    ))
}
fn process(s: &Store, job: Job) {
    if lock(&s.state).catalog.known(job.id) {
        return;
    }
    let Some((r, data)) = make_record(&job) else {
        return;
    };
    if !trim(s, r.size()) {
        s.deferred.fetch_add(1, Relaxed);
        return;
    }
    if let Err(e) = s.disk.write(&r, &data) {
        // Do not accumulate partial files or attempt to replace anything
        // unrecognized. Existing verified records remain readable.
        s.bad.fetch_add(1, Relaxed);
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            s.writes.store(false, Relaxed);
        }
        return;
    }
    let mut st = lock(&s.state);
    st.demand.retain(|(k, _)| !r.keys.contains(k));
    st.ram.put(r.id, data, s.ram_limit);
    s.written.fetch_add(r.len, Relaxed);
    st.catalog.add(r);
}
pub(crate) fn find(shape: Shape, level: u32, smaller: &[u8]) -> Option<Arc<Vec<u8>>> {
    let s = store()?;
    s.asked.fetch_add(1, Relaxed);
    let key = Key {
        shape,
        level,
        digest: crate::texture::digest(smaller).0,
    };
    let record = {
        let mut st = lock(&s.state);
        let Some(r) = st.catalog.get(&key) else {
            st.demand.retain(|(k, _)| k != &key);
            if st.demand.len() >= 64 {
                st.demand.pop_front();
            }
            st.demand.push_back((key, Instant::now()));
            return None;
        };
        if let Some(v) = st.ram.get(r.id) {
            s.hit.fetch_add(1, Relaxed);
            return Some(v);
        }
        r
    };
    let Some(_read_permit) = s.budget.reserve(record.id, record.len, true) else {
        s.deferred.fetch_add(1, Relaxed);
        return None;
    };
    let data = match s.disk.read(&record) {
        Ok(data) => data,
        Err(_) => {
            s.bad.fetch_add(1, Relaxed);
            lock(&s.state).catalog.invalidate(record.id);
            return None;
        }
    };
    let mut st = lock(&s.state);
    if st.catalog.known(record.id) {
        st.ram.put(record.id, data.clone(), s.ram_limit);
    }
    s.from_disk.fetch_add(1, Relaxed);
    s.hit.fetch_add(1, Relaxed);
    Some(data)
}
pub(crate) fn line() -> Option<String> {
    let s = store()?;
    let st = lock(&s.state);
    let (q, peak) = s.budget.usage();
    Some(format!(
        "texture store v2: {} startup keys; {}/{} first views hit ({} from disk), {} prefilled; queued/in-flight {} MiB (peak {}); RAM {} MiB; managed disk {} MiB plus {} MiB foreign; written {} MiB; demand jobs {}, skipped/duplicate {}, evictions {}, I/O or integrity misses {}; writes {}",
        s.startup,
        s.hit.load(Relaxed),
        s.asked.load(Relaxed),
        s.from_disk.load(Relaxed),
        PREFILLED.load(Relaxed),
        q / MIB,
        peak / MIB,
        st.ram.bytes / MIB,
        st.catalog.bytes / MIB,
        st.foreign_bytes / MIB,
        s.written.load(Relaxed) / MIB,
        s.urgent.load(Relaxed),
        s.deferred.load(Relaxed),
        s.evicted.load(Relaxed),
        s.bad.load(Relaxed),
        s.writes.load(Relaxed)
    ))
}
