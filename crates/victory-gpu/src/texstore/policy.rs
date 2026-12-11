//! Platform-independent budgets and on-disk codec for the optional texture store.
//! Deliberately independent of D3D and of guest code.
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::SystemTime;

pub(super) type Shape = [u32; 4];
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct Key {
    pub shape: Shape,
    pub level: u32,
    pub digest: u128,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Record {
    pub id: u128,
    pub keys: Vec<Key>,
    pub len: u64,
    pub sum: u128,
}
pub(super) type Digest = fn(&[u8]) -> u128;
const MAGIC: &[u8; 8] = b"XCLMIP2\0";
const MARK: &[u8] = b"VIctory XCL owned texture records v2\n";
const MAX_KEYS: usize = 32;
const MAX_FILE: u64 = 1024 << 20;
const MAX_ENTRIES: usize = 65_536;
const HEADER: usize = 8 + 16 + 8 + 16 + 1;
const KEY_SIZE: usize = 16 + 4 + 16;
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid texture record")
}
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Record {
    fn header(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(HEADER + KEY_SIZE * self.keys.len());
        v.extend_from_slice(MAGIC);
        v.extend_from_slice(&self.id.to_le_bytes());
        v.extend_from_slice(&self.len.to_le_bytes());
        v.extend_from_slice(&self.sum.to_le_bytes());
        v.push(self.keys.len() as u8);
        for k in &self.keys {
            for x in k.shape {
                v.extend_from_slice(&x.to_le_bytes());
            }
            v.extend_from_slice(&k.level.to_le_bytes());
            v.extend_from_slice(&k.digest.to_le_bytes());
        }
        v
    }
    pub fn size(&self) -> u64 {
        (HEADER + KEY_SIZE * self.keys.len() + 16) as u64 + self.len
    }
    fn read_header(f: &mut File, hash: Digest) -> io::Result<Self> {
        let mut h = [0u8; HEADER];
        f.read_exact(&mut h)?;
        let id = u128::from_le_bytes(h[8..24].try_into().unwrap());
        let len = u64::from_le_bytes(h[24..32].try_into().unwrap());
        let sum = u128::from_le_bytes(h[32..48].try_into().unwrap());
        let n = h[48] as usize;
        if &h[..8] != MAGIC || n == 0 || n > MAX_KEYS || len == 0 || len > MAX_FILE {
            return Err(invalid());
        }
        let mut bytes = vec![0u8; KEY_SIZE * n];
        f.read_exact(&mut bytes)?;
        let mut check = [0u8; 16];
        f.read_exact(&mut check)?;
        if hash(&[&h[..], &bytes].concat()) != u128::from_le_bytes(check) {
            return Err(invalid());
        }
        let mut keys: Vec<Key> = Vec::with_capacity(n);
        for b in bytes.chunks_exact(KEY_SIZE) {
            let mut shape = [0u32; 4];
            for (i, w) in b[..16].chunks_exact(4).enumerate() {
                shape[i] = u32::from_le_bytes(w.try_into().unwrap());
            }
            let level = u32::from_le_bytes(b[16..20].try_into().unwrap());
            let digest = u128::from_le_bytes(b[20..].try_into().unwrap());
            if shape[0] == 0
                || shape[1] == 0
                || shape[3] > 32
                || level == 0
                || level >= shape[3]
                || keys.first().is_some_and(|k| k.shape != shape)
                || keys.iter().any(|k| k.level == level)
            {
                return Err(invalid());
            }
            keys.push(Key {
                shape,
                level,
                digest,
            });
        }
        let r = Self { id, len, sum, keys };
        if f.metadata()?.len() != r.size() {
            return Err(invalid());
        }
        Ok(r)
    }
}
fn reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}
fn plain(path: &Path, dir: bool) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|m| !reparse(&m) && if dir { m.is_dir() } else { m.is_file() })
}
fn file_name(id: u128) -> String {
    format!("{id:032x}.vtx")
}
/// Only new managed records are subject to quota. Legacy .lv/index.txt files in the parent are never opened or removed.
pub(super) struct Disk {
    root: PathBuf,
    hash: Digest,
    _lease: File,
}
impl Disk {
    pub fn open(parent: &Path, hash: Digest) -> io::Result<Self> {
        fs::create_dir_all(parent)?;
        let root = fs::canonicalize(parent)?.join("victory-xcl-mips-v2");
        let fresh = match fs::create_dir(&root) {
            Ok(()) => true,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
            Err(e) => return Err(e),
        };
        if !plain(&root, true) {
            return Err(invalid());
        }
        let mark = root.join("OWNER");
        if fresh {
            let mut f = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&mark)?;
            f.write_all(MARK)?;
        }
        if !plain(&mark, false)
            || fs::metadata(&mark)?.len() != MARK.len() as u64
            || fs::read(&mark)? != MARK
        {
            return Err(invalid());
        }
        // A live Windows cache process owns its namespace exclusively; OS releases
        // this handle on exit/crash. No stale PID files or mandatory cleanup.
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(0);
        }
        let lease = options.open(&mark)?;
        Ok(Self {
            root,
            hash,
            _lease: lease,
        })
    }
    fn path(&self, id: u128) -> PathBuf {
        self.root.join(file_name(id))
    }
    fn current(&self, r: &Record) -> io::Result<File> {
        let p = self.path(r.id);
        if !plain(&self.root, true) || !plain(&p, false) {
            return Err(invalid());
        }
        let mut opts = OpenOptions::new();
        opts.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            opts.access_mode(0x8000_0100); /* GENERIC_READ | FILE_WRITE_ATTRIBUTES */
        }
        let mut f = opts.open(&p).or_else(|_| File::open(&p))?;
        if Record::read_header(&mut f, self.hash)? != *r {
            return Err(invalid());
        }
        Ok(f)
    }
    pub fn read(&self, r: &Record) -> io::Result<Arc<Vec<u8>>> {
        let mut f = self.current(r)?;
        let mut data = Vec::new();
        data.try_reserve_exact(r.len as usize)
            .map_err(|_| invalid())?;
        data.resize(r.len as usize, 0);
        f.read_exact(&mut data)?;
        if data.len() as u64 != r.len || (self.hash)(&data) != r.sum {
            return Err(invalid());
        }
        let now = SystemTime::now();
        if f.metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age.as_secs() >= 60)
        {
            let _ = f.set_modified(now);
        }
        Ok(Arc::new(data))
    }
    pub fn remove(&self, r: &Record) -> io::Result<()> {
        let f = self.current(r)?;
        drop(f);
        fs::remove_file(self.path(r.id))
    }
    pub fn write(&self, r: &Record, data: &[u8]) -> io::Result<()> {
        if !plain(&self.root, true)
            || r.keys.is_empty()
            || r.keys.len() > MAX_KEYS
            || r.len == 0
            || r.len > MAX_FILE
            || data.len() as u64 != r.len
        {
            return Err(invalid());
        }
        let p = self.path(r.id);
        // create_new never follows or overwrites a pre-existing leaf (including links).
        let mut f = OpenOptions::new().write(true).create_new(true).open(&p)?;
        let h = r.header();
        let sum = (self.hash)(&h).to_le_bytes();
        let result = f
            .write_all(&h)
            .and_then(|_| f.write_all(&sum))
            .and_then(|_| f.write_all(data))
            .and_then(|_| f.flush());
        // An incomplete cache file cannot validate on startup. Do not delete an
        // unvalidated path here; incomplete/foreign bytes count against the quota.
        result
    }
    pub fn scan(&self) -> io::Result<(Catalog, u64)> {
        let mut rows: Vec<(SystemTime, Record)> = Vec::new();
        let mut other = 0u64;
        for e in fs::read_dir(&self.root)? {
            let e = e?;
            let p = e.path();
            let m = fs::symlink_metadata(&p)?;
            if reparse(&m) || !m.is_file() || e.file_name() == "OWNER" {
                continue;
            }
            let r = (|| {
                let n = e.file_name();
                let s = n.to_str()?.strip_suffix(".vtx")?;
                if s.len() != 32 {
                    return None;
                }
                let id = u128::from_str_radix(s, 16).ok()?;
                if n != file_name(id).as_str() {
                    return None;
                }
                let mut f = File::open(&p).ok()?;
                let r = Record::read_header(&mut f, self.hash).ok()?;
                (r.id == id).then_some(r)
            })();
            if let Some(r) = r.filter(|_| rows.len() < MAX_ENTRIES) {
                rows.push((m.modified().unwrap_or(SystemTime::UNIX_EPOCH), r));
            } else {
                other = other.saturating_add(m.len());
            }
        }
        rows.sort_by_key(|(t, r)| (*t, r.id));
        let mut c = Catalog::default();
        for (_, r) in rows {
            c.add(r);
        }
        Ok((c, other))
    }
}

#[derive(Default)]
pub(super) struct Catalog {
    rows: HashMap<u128, (Record, u64)>,
    lru: BTreeSet<(u64, u128)>,
    by_key: HashMap<Key, u128>,
    clock: u64,
    pub bytes: u64,
}
impl Catalog {
    pub fn add(&mut self, r: Record) {
        self.remove(r.id);
        self.clock += 1;
        for k in &r.keys {
            self.by_key.insert(*k, r.id);
        }
        self.bytes += r.size();
        self.lru.insert((self.clock, r.id));
        self.rows.insert(r.id, (r, self.clock));
    }
    pub fn get(&mut self, k: &Key) -> Option<Record> {
        let id = self.by_key.get(k)?;
        let (r, t) = self.rows.get_mut(id)?;
        self.lru.remove(&(*t, *id));
        self.clock += 1;
        *t = self.clock;
        self.lru.insert((*t, *id));
        Some(r.clone())
    }
    pub fn known(&self, id: u128) -> bool {
        self.rows.contains_key(&id)
    }
    pub fn keys(&self) -> usize {
        self.by_key.len()
    }
    pub fn full(&self) -> bool {
        self.rows.len() >= MAX_ENTRIES
    }
    pub fn oldest(&self) -> Option<Record> {
        self.lru
            .first()
            .and_then(|(_, id)| self.rows.get(id))
            .map(|(r, _)| r.clone())
    }
    pub fn invalidate(&mut self, id: u128) {
        if let Some((r, t)) = self.rows.get_mut(&id) {
            self.lru.remove(&(*t, id));
            *t = 0;
            self.lru.insert((0, id));
            for k in &r.keys {
                if self.by_key.get(k) == Some(&id) {
                    self.by_key.remove(k);
                }
            }
        }
    }
    pub fn remove(&mut self, id: u128) {
        if let Some((r, t)) = self.rows.remove(&id) {
            self.lru.remove(&(t, id));
            self.bytes -= r.size();
            for k in &r.keys {
                if self.by_key.get(k) == Some(&id) {
                    self.by_key.remove(k);
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Memory {
    entries: HashMap<u128, (Arc<Vec<u8>>, u64)>,
    lru: BTreeSet<(u64, u128)>,
    clock: u64,
    pub bytes: u64,
}
impl Memory {
    pub fn get(&mut self, id: u128) -> Option<Arc<Vec<u8>>> {
        let (v, stamp) = self.entries.get_mut(&id)?;
        self.lru.remove(&(*stamp, id));
        self.clock += 1;
        *stamp = self.clock;
        self.lru.insert((*stamp, id));
        Some(Arc::clone(v))
    }
    pub fn remove(&mut self, id: u128) {
        if let Some((v, t)) = self.entries.remove(&id) {
            self.lru.remove(&(t, id));
            self.bytes -= v.len() as u64;
        }
    }
    pub fn put(&mut self, id: u128, v: Arc<Vec<u8>>, limit: u64) {
        let len = v.len() as u64;
        if len > limit || self.entries.contains_key(&id) {
            return;
        }
        while self.bytes > limit - len {
            let Some(id) = self.lru.first().map(|(_, id)| *id) else {
                return;
            };
            self.remove(id);
        }
        self.clock += 1;
        self.bytes += len;
        self.lru.insert((self.clock, id));
        self.entries.insert(id, (v, self.clock));
    }
}

#[derive(Default)]
struct Reservations {
    ids: HashMap<u128, u64>,
    bytes: u64,
    peak: u64,
}
pub(super) struct Budget {
    limit: u64,
    slots: Mutex<Reservations>,
}
pub(super) struct Permit {
    budget: Arc<Budget>,
    id: u128,
}
impl Budget {
    pub fn new(limit: u64) -> Arc<Self> {
        Arc::new(Self {
            limit,
            slots: Mutex::default(),
        })
    }
    pub fn reserve(self: &Arc<Self>, id: u128, bytes: u64, demand: bool) -> Option<Permit> {
        let mut s = lock(&self.slots);
        let max = if demand {
            self.limit
        } else {
            self.limit - self.limit / 4
        };
        if s.ids.len() >= 256
            || bytes == 0
            || s.bytes.checked_add(bytes)? > max
            || s.ids.contains_key(&id)
        {
            return None;
        }
        s.bytes += bytes;
        s.peak = s.peak.max(s.bytes);
        s.ids.insert(id, bytes);
        Some(Permit {
            budget: Arc::clone(self),
            id,
        })
    }
    pub fn usage(&self) -> (u64, u64) {
        let s = lock(&self.slots);
        (s.bytes, s.peak)
    }
}
impl Drop for Permit {
    fn drop(&mut self) {
        let mut s = lock(&self.budget.slots);
        if let Some(n) = s.ids.remove(&self.id) {
            s.bytes -= n;
        }
    }
}
pub(super) struct Jobs<T> {
    inner: Mutex<(VecDeque<T>, VecDeque<T>, u8)>,
    ready: Condvar,
}
impl<T> Default for Jobs<T> {
    fn default() -> Self {
        Self {
            inner: Mutex::default(),
            ready: Condvar::new(),
        }
    }
}
impl<T> Jobs<T> {
    pub fn push(&self, job: T, urgent: bool) {
        let mut q = lock(&self.inner);
        if urgent {
            q.0.push_back(job);
        } else {
            q.1.push_back(job);
        }
        self.ready.notify_one();
    }
    pub fn pop(&self) -> T {
        let mut q = lock(&self.inner);
        loop {
            if !q.0.is_empty() && (q.2 < 3 || q.1.is_empty()) {
                q.2 = q.2.saturating_add(1);
                return q.0.pop_front().unwrap();
            }
            if let Some(v) = q.1.pop_front() {
                q.2 = 0;
                return v;
            }
            q = self.ready.wait(q).unwrap_or_else(|e| e.into_inner());
        }
    }
}
