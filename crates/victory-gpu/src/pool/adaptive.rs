//! Admission of *optional* GPU-local D3D12 texture-pool blocks. No D3D,
//! handles or texture ownership live here; demand allocation never calls
//! `admit`. Allocation and sampling are serialized by the texture-pool lock.
pub(super) const BLOCK_BYTES: u64 = 64 << 20;
const MIB: u64 = 1 << 20;
const STALE_MS: u64 = 2_500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Policy {
    pressed: bool,
    cool_readings: u8,
    sample_at: Option<u64>,
    keep: usize,
    credit: usize,
}

impl Policy {
    // Leave up to two already-empty heaps in place, but no pre-growth until
    // two fresh, comfortable readings. Avoid guessing on startup/UMA.
    pub(super) const COLD: Self = Self {
        pressed: true,
        cool_readings: 0,
        sample_at: None,
        keep: 2,
        credit: 0,
    };

    pub(super) fn sample(
        &mut self,
        local: Option<(u64, u64)>,
        keep_freed: bool,
        system_pressure: bool,
        now: u64,
    ) {
        let Some((budget, used)) = local.filter(|&(b, _)| b != 0) else {
            *self = Self::COLD;
            return;
        };
        if self.sample_at.is_none_or(|t| now < t || now - t > STALE_MS) {
            *self = Self::COLD;
        }
        self.sample_at = Some(now);
        // Leave a reserve for allocations outside this pool (including the
        // swapchain and reconstruction/interpolation resources).
        let reserve = (budget / 12).clamp(256 * MIB, 1024 * MIB);
        let room = budget.saturating_sub(used).saturating_sub(reserve);
        let pct = u128::from(used) * 100;
        if !keep_freed || system_pressure || room < BLOCK_BYTES || pct >= u128::from(budget) * 90 {
            self.pressed = true;
            self.cool_readings = 0;
        } else if self.pressed {
            if pct <= u128::from(budget) * 80 {
                self.cool_readings = self.cool_readings.saturating_add(1);
                if self.cool_readings >= 2 {
                    self.pressed = false;
                }
            } else {
                self.cool_readings = 0;
            }
        }
        if self.pressed {
            self.keep = 2;
            self.credit = 0;
        } else {
            let idle_bytes = (budget / 24).clamp(128 * MIB, 512 * MIB);
            self.keep = (idle_bytes.min(room) / BLOCK_BYTES) as usize;
            // Bounded by keep (<= 8); no huge-budget cast on 32-bit targets.
            self.credit = self.keep;
        }
    }

    pub(super) fn keep(&self) -> usize {
        self.keep
    }

    pub(super) fn admit(&self, now: u64, empty: usize) -> bool {
        self.credit > 0
            && empty < self.keep
            && self
                .sample_at
                .is_some_and(|t| now >= t && now - t <= STALE_MS)
    }

    /// Charge every successful new block, even one created on demand. A
    /// burst cannot reuse the same DXGI headroom over and over between polls.
    pub(super) fn allocated(&mut self) {
        self.credit = self.credit.saturating_sub(1);
    }
}

/// A piece must have been returned by its owner, rested, *and* passed the
/// host completion watermark before it rejoins free ranges. Time alone is
/// not a GPU fence. Zero watermark is the unmodified legacy/staging path.
pub(super) fn reusable(now: u64, ready: u64, finished: u64, after: u64) -> bool {
    ready <= now && after <= finished
}
