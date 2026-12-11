//! On-disk structural checks; the length-prefixed manifest itself is unchanged.
//! The optional `blobs` sidecar uses LarpCity's four-byte little-endian
//! count convention. No blob contents are read or checksummed here.

use std::fs;
use std::io::{self, Read as _};
use std::path::Path;

pub(super) const COUNT_FILE: &str = "blobs";

/// A short record, extra bytes or a different declared count is corruption.
/// Absence is normal for the old XCL format. Other I/O errors must propagate:
/// an inaccessible directory isn't proof that a version is incomplete.
fn count_matches(dir: &Path, expected: usize) -> io::Result<bool> {
    let file = match fs::File::open(dir.join(COUNT_FILE)) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(e) => return Err(e),
    };
    // Bound the read to one byte beyond the record, even for a damaged file.
    let mut bytes = Vec::with_capacity(5);
    file.take(5).read_to_end(&mut bytes)?;
    let Ok(record) = <[u8; 4]>::try_from(bytes.as_slice()) else {
        return Ok(false);
    };
    Ok(u32::from_le_bytes(record) as usize == expected)
}

/// A committed directory contains regular files with indices 0..expected
/// (exclusive). File names are unique within a directory, so a count and
/// bounds check suffice, without copying or opening any blob data.
pub(super) fn matches(dir: &Path, expected: usize) -> io::Result<bool> {
    if !count_matches(dir, expected)? {
        return Ok(false);
    }
    let mut found = 0;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(s) = name.to_str() else { continue };
        if s.is_empty()
            || !s.bytes().all(|c| c.is_ascii_digit())
            || (s.len() > 1 && s.starts_with('0'))
        {
            continue;
        }
        if !s.parse::<usize>().is_ok_and(|i| i < expected) || !entry.file_type()?.is_file() {
            return Ok(false);
        }
        found += 1;
    }
    Ok(found == expected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            loop {
                let id = NEXT.fetch_add(1, Ordering::Relaxed);
                let dir = std::env::temp_dir()
                    .join(format!("xcl-save-check-{}-{id}", std::process::id()));
                match fs::create_dir(&dir) {
                    Ok(()) => return Self(dir),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("creating fixture: {e}"),
                }
            }
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn exact_and_legacy_counts_work_including_zero() {
        let t = Fixture::new();
        for i in 0..4 {
            assert!(matches(&t.0, i).unwrap());
            fs::write(t.0.join(COUNT_FILE), (i as u32).to_le_bytes()).unwrap();
            assert!(matches(&t.0, i).unwrap());
            fs::remove_file(t.0.join(COUNT_FILE)).unwrap();
            fs::write(t.0.join(i.to_string()), [0; 5]).unwrap();
        }
    }

    #[test]
    fn reject_cut_wrong_and_oversized_counts() {
        let t = Fixture::new();
        fs::write(t.0.join("0"), b"blob").unwrap();
        let good = 1u32.to_le_bytes();
        for n in 0..4 {
            fs::write(t.0.join(COUNT_FILE), &good[..n]).unwrap();
            assert!(!matches(&t.0, 1).unwrap());
        }
        fs::write(t.0.join(COUNT_FILE), 2u32.to_le_bytes()).unwrap();
        assert!(!matches(&t.0, 1).unwrap());
        fs::write(t.0.join(COUNT_FILE), [1, 0, 0, 0, 0]).unwrap();
        assert!(!matches(&t.0, 1).unwrap());
    }

    #[test]
    fn damaged_legacy_inventory_is_not_advertised_as_complete() {
        let t = Fixture::new();
        fs::write(t.0.join("0"), b"a").unwrap();
        fs::write(t.0.join("2"), b"c").unwrap();
        assert!(!matches(&t.0, 3).unwrap()); // hole
        assert!(!matches(&t.0, 1).unwrap()); // extra canonical index
        fs::create_dir(t.0.join("1")).unwrap();
        assert!(!matches(&t.0, 3).unwrap()); // directory, not a blob
    }

    #[test]
    fn unrelated_metadata_is_not_blob_data_or_removed() {
        let t = Fixture::new();
        fs::write(t.0.join("notes"), b"keep").unwrap();
        fs::write(t.0.join("01"), b"keep").unwrap();
        assert!(matches(&t.0, 0).unwrap());
        assert!(t.0.join("notes").exists());
        assert!(t.0.join("01").exists());
    }
}
