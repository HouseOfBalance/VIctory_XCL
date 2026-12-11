//! Fixed-cost hot path; one small sort per reporting window. The clock supplied
//! by the presenter timestamps the *return* of the application's Present call.
//! These samples are not hardware frame-completion or photon timestamps.
use std::time::Duration;

const CAP: usize = 512;

/// Information for this single base present. A backend switch or an extra
/// DLSS state query breaks a counting interval; never guess across either.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Output {
    Native,
    Dlss(u32),
    FsrEstimate,
    Unknown,
}

impl Output {
    fn kind(self) -> u8 {
        match self {
            Self::Native => 0,
            Self::Dlss(_) => 1,
            Self::FsrEstimate => 2,
            Self::Unknown => 3,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Sample {
    pub elapsed: Duration,
    pub attempts: u64,
    pub accepted: u64,
    pub timings: usize,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub max_ms: f64,
    pub output_label: &'static str,
    pub output_fps: Option<f64>,
}

impl Sample {
    pub fn base(&self) -> f64 {
        self.attempts as f64 / self.elapsed.as_secs_f64()
    }
    pub fn present(&self) -> f64 {
        self.accepted as f64 / self.elapsed.as_secs_f64()
    }
    pub fn output_text(&self) -> String {
        self.output_fps.map_or_else(
            || "OUTPUT N/A".into(),
            |v| format!("{} {:.1} FPS", self.output_label, v),
        )
    }
    pub fn short_output(&self) -> String {
        self.output_fps.map_or_else(
            || "OUT N/A".into(),
            |v| format!("{} {:.1}", self.output_label, v),
        )
    }
    pub fn csv(&self) -> String {
        let output = self
            .output_fps
            .map_or_else(String::new, |v| format!("{v:.4}"));
        format!(
            "{:.6},{},{},{:.4},{:.4},{},{},{},{:.4},{:.4},{:.4}",
            self.elapsed.as_secs_f64(),
            self.attempts,
            self.accepted,
            self.base(),
            self.present(),
            self.output_label,
            output,
            self.timings,
            self.p95_ms,
            self.p99_ms,
            self.max_ms
        )
    }
}

/// Adjacent DXGI frame statistics only. A disjoint, missing or regressing
/// observation must re-arm, not turn an old present ID into a giant rate.
#[derive(Default)]
pub(crate) struct DxgiSpan(Option<(Duration, u32)>);
impl DxgiSpan {
    pub fn push(&mut self, now: Duration, count: Option<u32>) -> Option<f64> {
        let prev = self.0.take();
        self.0 = count.map(|v| (now, v));
        let (when, before) = prev?;
        let dt = now.checked_sub(when)?.as_secs_f64();
        (dt > 0.0).then_some(f64::from(count?.checked_sub(before)?) / dt)
    }
}

pub(crate) struct Cadence {
    start: Option<Duration>,
    last: Duration,
    previous_kind: u8,
    attempts: u64,
    accepted: u64,
    reported: u64,
    consistent: bool,
    samples: [f64; CAP],
    max_ms: f64,
    pub latest: Option<Sample>,
    dxgi: DxgiSpan,
}
impl Default for Cadence {
    fn default() -> Self {
        Self {
            start: None,
            last: Duration::ZERO,
            previous_kind: Output::Unknown.kind(),
            attempts: 0,
            accepted: 0,
            reported: 0,
            consistent: true,
            samples: [0.0; CAP],
            max_ms: 0.0,
            latest: None,
            dxgi: DxgiSpan::default(),
        }
    }
}
impl Cadence {
    /// Counts all base submits and separately those accepted with S_OK. The
    /// first returning Present establishes a baseline, not a startup frame.
    /// A long frame is counted; a failed or occluded present is not success.
    pub fn record(
        &mut self,
        now: Duration,
        ok: bool,
        output: Output,
        native_stats: impl FnOnce() -> Option<u32>,
    ) -> Option<Sample> {
        let kind = output.kind();
        let Some(start) = self.start else {
            self.start = Some(now);
            self.last = now;
            self.previous_kind = kind;
            return None;
        };
        let interval = now.saturating_sub(self.last).as_secs_f64() * 1000.0;
        self.last = now;
        self.samples[(self.attempts % CAP as u64) as usize] = interval;
        self.attempts += 1;
        self.accepted += u64::from(ok);
        self.max_ms = self.max_ms.max(interval);
        self.consistent &= ok && self.previous_kind == kind && output != Output::Unknown;
        self.previous_kind = kind;
        self.reported += match output {
            Output::Dlss(n) => u64::from(n),
            _ => 0,
        };
        let elapsed = now.saturating_sub(start);
        if elapsed < Duration::from_secs(1) {
            return None;
        }
        let n = self.attempts.min(CAP as u64) as usize;
        let samples = &mut self.samples[..n];
        samples.sort_unstable_by(f64::total_cmp);
        let pct = |p: usize| samples[(n * p).div_ceil(100usize) - 1];
        let seconds = elapsed.as_secs_f64();
        let native = self.consistent && output == Output::Native;
        let native_rate = self
            .dxgi
            .push(now, if native { native_stats() } else { None });
        let (label, value) = match (self.consistent, output) {
            (true, Output::Native) if native_rate.is_some() => ("DXGI ID RATE", native_rate),
            (true, Output::Dlss(_)) => ("DLSS REPORTED", Some(self.reported as f64 / seconds)),
            (true, Output::FsrEstimate) => ("FSR EST", Some(2.0 * self.accepted as f64 / seconds)),
            _ => ("N/A", None),
        };
        let snap = Sample {
            elapsed,
            attempts: self.attempts,
            accepted: self.accepted,
            timings: n,
            p95_ms: pct(95),
            p99_ms: pct(99),
            max_ms: self.max_ms,
            output_label: label,
            output_fps: value,
        };
        self.latest = Some(snap);
        self.start = Some(now);
        self.attempts = 0;
        self.accepted = 0;
        self.reported = 0;
        self.consistent = true;
        self.max_ms = 0.0;
        Some(snap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }
    #[test]
    fn variable_reported_counts_not_last_multiplier() {
        let mut c = Cadence::default();
        assert!(
            c.record(ms(9000), true, Output::Dlss(12), || None)
                .is_none()
        );
        c.record(ms(9500), true, Output::Dlss(0), || None);
        let s = c.record(ms(10000), true, Output::Dlss(3), || None).unwrap();
        assert_eq!(
            (s.base(), s.present(), s.output_label, s.output_fps),
            (2.0, 2.0, "DLSS REPORTED", Some(3.0))
        );
        assert_eq!(s.output_text(), "DLSS REPORTED 3.0 FPS");
        assert_eq!(s.short_output(), "DLSS REPORTED 3.0");
    }
    #[test]
    fn unavailable_across_failures_or_changes_and_recovers() {
        let mut c = Cadence::default();
        c.record(ms(0), true, Output::FsrEstimate, || None);
        assert_eq!(
            c.record(ms(1000), true, Output::FsrEstimate, || None)
                .unwrap()
                .output_fps,
            Some(2.)
        );
        let s = c
            .record(ms(2000), false, Output::FsrEstimate, || None)
            .unwrap();
        assert_eq!((s.base(), s.present(), s.output_fps), (1., 0., None));
        assert_eq!(
            c.record(ms(3000), true, Output::Unknown, || None)
                .unwrap()
                .output_fps,
            None
        );
        assert_eq!(
            c.record(ms(4000), true, Output::Dlss(20), || None)
                .unwrap()
                .output_fps,
            None
        );
        assert_eq!(
            c.record(ms(5000), true, Output::Dlss(0), || None)
                .unwrap()
                .output_fps,
            Some(0.)
        );
    }
    #[test]
    fn nearest_rank_hitch_and_bounded_samples() {
        let mut c = Cadence::default();
        c.record(ms(0), true, Output::Native, || None);
        for t in 1..=97 {
            c.record(ms(t * 5), true, Output::Native, || None);
        }
        c.record(ms(500), true, Output::Native, || None);
        c.record(ms(520), true, Output::Native, || None);
        let s = c.record(ms(1000), true, Output::Native, || None).unwrap();
        assert_eq!(
            (s.timings, s.p95_ms, s.p99_ms, s.max_ms),
            (100, 5., 20., 480.)
        );
        assert_eq!(s.csv().split(',').count(), 11);
        let mut c = Cadence::default();
        c.record(ms(0), true, Output::Native, || None);
        c.record(ms(401), true, Output::Native, || None);
        for t in 402..1000 {
            c.record(ms(t), true, Output::Native, || None);
        }
        let s = c.record(ms(1000), true, Output::Native, || None).unwrap();
        assert_eq!(
            (s.timings, s.attempts, s.p99_ms, s.max_ms),
            (512, 600, 1., 401.)
        );
    }
    #[test]
    fn dxgi_requires_adjacent_valid_counts_and_rearms() {
        let mut d = DxgiSpan::default();
        assert_eq!(d.push(ms(1000), Some(1000)), None);
        assert_eq!(d.push(ms(2000), Some(1045)), Some(45.));
        assert_eq!(d.push(ms(3000), None), None);
        assert_eq!(d.push(ms(4000), Some(2000)), None);
        assert_eq!(d.push(ms(5000), Some(100)), None);
        assert_eq!(d.push(ms(6000), Some(120)), Some(20.));
    }
}
