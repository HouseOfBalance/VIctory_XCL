//! Disk preflight only; NVIDIA's signed Streamline runtime decides actual support.
use std::path::Path;
const COMMON: &[&str] = &["sl.interposer.dll", "sl.common.dll"];
const SR: &[&str] = &["sl.dlss.dll", "nvngx_dlss.dll"];
const FG: &[&str] = &[
    "sl.dlss_g.dll",
    "sl.reflex.dll",
    "sl.pcl.dll",
    "nvngx_dlssg.dll",
];

/// Settings which must not override a named preset behind the capability policy.
pub(super) fn owns(key: &str) -> bool {
    matches!(
        key,
        "VICTORY_DLSS"
            | "VICTORY_DLSS_MODE"
            | "VICTORY_DLSS_PRESET"
            | "VICTORY_TARGET_FPS"
            | "VICTORY_FRAME_INTERVAL_MS"
            | "VICTORY_OUTPUT"
            | "VICTORY_OUTPUT_RES"
            | "VICTORY_HOST_UPSCALER"
            | "VICTORY_NATIVE_1440P"
            | "VICTORY_RENDER_1080P"
            | "VICTORY_FRAMEGEN"
            | "VICTORY_FRAMEGEN_X"
            | "VICTORY_FSR_FRAMEGEN"
            | "VICTORY_STREAMLINE_DIR"
            | "VICTORY_FRAMEGEN_CYCLE"
            | "VICTORY_PROFILE_SR_REQUEST"
            | "VICTORY_PROFILE_FG_REQUEST"
    )
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Plugins {
    pub sr: bool,
    pub fg: bool,
}

impl Plugins {
    pub fn inspect(dir: &Path) -> Self {
        let all = |names: &[&str]| names.iter().all(|f| dir.join(f).is_file());
        if all(COMMON) {
            Self {
                sr: all(SR),
                fg: all(FG),
            }
        } else {
            Self::default()
        }
    }
    pub fn any(self) -> bool {
        self.sr || self.fg
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Intent {
    Off(&'static str),
    Probe,
}
impl Intent {
    pub fn reason(self) -> &'static str {
        match self {
            Self::Off(why) => why,
            Self::Probe => "requested; waiting for signed SDK, selected adapter and driver",
        }
    }
}

pub(super) fn plan(rtx: bool, plugins: Plugins, sr: bool, fg: bool) -> (Intent, Intent) {
    fn gate(rtx: bool, files: bool, wanted: bool) -> Intent {
        if !wanted {
            Intent::Off("disabled by launch policy")
        } else if !rtx {
            Intent::Off("no RTX adapter identified by launcher")
        } else if !files {
            Intent::Off("required files for this feature not found")
        } else {
            Intent::Probe
        }
    }
    (gate(rtx, plugins.sr, sr), gate(rtx, plugins.fg, fg))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_independent_capability_combinations() {
        for i in 0..32u8 {
            let bit = |n| i & (1u8 << n) != 0u8;
            let (s, f) = plan(
                bit(0),
                Plugins {
                    sr: bit(1),
                    fg: bit(2),
                },
                bit(3),
                bit(4),
            );
            assert_eq!(s == Intent::Probe, bit(0) && bit(1) && bit(3));
            assert_eq!(f == Intent::Probe, bit(0) && bit(2) && bit(4));
        }
    }
    #[test]
    fn a_missing_fg_plugin_does_not_disable_sr_and_vice_versa() {
        let dir =
            std::env::temp_dir().join(format!("victory-goal120-fixture-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        for name in COMMON.iter().chain(SR).chain(FG) {
            std::fs::write(dir.join(name), []).unwrap();
        }
        assert_eq!(Plugins::inspect(&dir), Plugins { sr: true, fg: true });
        let sr = dir.join(SR[0]);
        std::fs::remove_file(&sr).unwrap();
        assert_eq!(
            Plugins::inspect(&dir),
            Plugins {
                sr: false,
                fg: true
            }
        );
        std::fs::write(sr, []).unwrap();
        std::fs::remove_file(dir.join(FG[0])).unwrap();
        assert_eq!(
            Plugins::inspect(&dir),
            Plugins {
                sr: true,
                fg: false
            }
        );
        std::fs::remove_file(dir.join(COMMON[0])).unwrap();
        assert!(!Plugins::inspect(&dir).any());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
