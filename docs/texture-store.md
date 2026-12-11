# Texture store v2 (opt-in)

Enables reuse of larger mip levels when the smaller mip data of a real first view matches a known texture. This is a **best-effort cache**: skipping a job never blocks regular title streaming. Nothing changes if `VICTORY_TEXTURE_STORE` is absent or set to `0`.

| Environment setting | Default | Meaning |
|---|---:|---|
| `VICTORY_TEXTURE_STORE` | off | Existing or new base folder for the optional store |
| `VICTORY_TEXTURE_QUEUE_MIB` | 256 | Sum of queued/in-flight tiled source copies + detiled payloads, including cold disk reads. Background jobs use at most 75%; 256 reservations maximum. |
| `VICTORY_TEXTURE_RAM_MIB` | 512 | Maximum retained host mip bytes; least recently used records evicted first |
| `VICTORY_TEXTURE_DISK_MIB` | 8192 | Budget in MiB for records under the dedicated managed namespace, counting headers and foreign regular files there |

Budgets use integer MiB, not decimal MB. Set RAM to zero for disk-only retained records; set the store to `0` to disable all cache I/O. A zero disk budget requests eviction of all **verified managed** records. The RAM limit is cache-owned retention, not total process memory: callers already using an evicted `Arc`, ordinary GPU staging, and small index/job metadata are separate. One very large texture may exceed admission; it then streams normally.

**Pressure and priorities.** Before cloning a full texture, the store reserves bytes for both the in-flight input and its detiled output. A matching recent first-view miss (shape, level and digest of the same smaller mip prefix, 15-second window / last 64 misses) has priority over ordinary writes. After three priority jobs the worker services one waiting background job. Disk reads on demand can use the reserved headroom. Queued duplicates, over-budget jobs and concurrent reads of the same blob fall back instead of waiting for a writer. This does not invent future camera visibility.

**Disk safety and upgrade.** V2 creates `victory-xcl-mips-v2` under the selected folder. It checks its owner marker, uses an exclusive process lease on Windows, and never adopts an unmarked directory. It never deletes the legacy `index.txt` / `*.lv` files in the parent; the first v2 run is cold. New records have checksummed metadata, size, shape/mip identity and a BLAKE3-derived payload checksum validated on read. Only regular recognized records with a matching header may be evicted. Unknown, malformed and link-like files are not deleted. If unrelated regular files fill the managed namespace, the cache skips writes; it does not prune those files. After a partial write/I/O error it stops new writes for that session, retaining readable valid records. Restart after checking free disk space. Initial scan uses write/last disk-read timestamps as an approximate prior-session order; recency within a session follows actual lookups, including RAM hits. The legacy heuristic still applies: identical shape and low-mip prefix cannot distinguish two different high-resolution source assets.

**Verification.** The normal diagnostic line reports first-view hits, reads, used/peak queue bytes (rounded to MiB), RAM/disk use, demand jobs, skips, evictions and cache read/write errors. Enable the store explicitly, compare the same view with it off and on (first run cold, second run warm), and compare p95/p99 frametime, delays until textures sharpen, disk growth and peak queue use. No frame-rate or visual-quality improvement is guaranteed by synthetic tests.

From the workspace root: `cargo test -p victory-gpu --test texture_store_policy`. The same isolated policy fixture can also run with `rustc --edition=2024 --test crates/victory-gpu/tests/texture_store_policy.rs -o texture-policy-tests` and the generated test executable.
