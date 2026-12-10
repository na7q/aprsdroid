//! Per-level facts the link layer needs, per bandwidth mode: the level's S/N threshold (dB,
//! single precision as the level record holds it), whether it is a QAM level, whether it
//! carries the flag that makes a drop onto it skip one more level, and the frame size before
//! the CRC (`k / 8 - 2`).
//!
//! The values come from the level records ([`vara_tables::level_records`]): a QAM level is a
//! phase-modulated level of 4 bits per symbol or more.

use std::sync::OnceLock;
use vara_dsp::vara_tables::{self, Family, LevelRecord};

#[derive(Clone, Copy, Debug)]
pub struct LevelInfo {
    /// S/N threshold (dB), single precision.
    pub thr: f32,
    /// the threshold's bit pattern
    pub thr_bits: u32,
    pub qam: bool,
    pub skip: bool,
    /// frame bytes before the CRC (`k / 8 - 2`)
    pub size: usize,
}

impl LevelInfo {
    pub fn thr_f32(&self) -> f32 {
        self.thr
    }
    pub fn thr(&self) -> f64 {
        self.thr_f32() as f64
    }
}

impl LevelInfo {
    fn of(r: &LevelRecord) -> LevelInfo {
        LevelInfo {
            thr: r.threshold_db,
            thr_bits: r.threshold_db.to_bits(),
            qam: r.bits >= 4 && r.family != Family::Fsk,
            skip: r.skip_down,
            size: r.info_bits / 8 - 2,
        }
    }
}

/// The index of mode `bw` among [`vara_tables::MODES`]: 500 and 2750 Hz by name, any other
/// value as 2300 Hz.
pub fn mode_index(bw: u32) -> usize {
    match bw {
        500 => 0,
        2750 => 2,
        _ => 1,
    }
}

/// The level records of mode `bw` (500, 2300 or 2750), index 0 = L1. Any other value is
/// taken as 2300.
pub fn records(bw: u32) -> &'static [LevelInfo] {
    static R: OnceLock<[Vec<LevelInfo>; 3]> = OnceLock::new();
    let r = R.get_or_init(|| [0, 1, 2].map(|m| vara_tables::level_records(m).iter().map(LevelInfo::of).collect()));
    &r[mode_index(bw)]
}

/// Level `level`'s record (1-based); None outside the table.
pub fn level(bw: u32, level: i32) -> Option<&'static LevelInfo> {
    if level < 1 {
        return None;
    }
    records(bw).get(level as usize - 1)
}

/// S/N thresholds indexed by level (index 0 unused), as `snr_level` takes them.
pub fn thresholds(bw: u32) -> Vec<f64> {
    let mut v = vec![0.0];
    v.extend(records(bw).iter().map(|r| r.thr()));
    v
}

/// Frame sizes before the CRC for levels 1..=top (the caller's `sizes`).
pub fn sizes(bw: u32, top: i32) -> std::collections::BTreeMap<i32, usize> {
    (1..=top).filter_map(|l| level(bw, l).map(|r| (l, r.size))).collect()
}

