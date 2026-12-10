//! The protocol's fixed tables, generated from their mathematics.
//!
//! * **Level records** ([`level_records`]): 17 [`LevelRecord`]s per bandwidth mode. Only a
//!   few fields are given per level; every other field (preamble length, pilot and data
//!   symbol counts, coded and info bits, the S/N threshold) is computed from them in double
//!   precision, rounded to single precision where a field is single precision or the rule
//!   says so.
//! * **Per-level tables** ([`level_tables`]): bit and turbo interleavers, FSK hop, pilot flags,
//!   positions and values, PSK/OFDM pilot marks — one LCG stream after seed 43
//!   ([`LEVEL_SEED`]), chained L1..L17.
//! * **Turbo trellis** ([`trellis`]): the recursive systematic codes (7,5), (13,15), (23,35).
//! * **Constellations** ([`constellations`]), the FSK inverse-Gray [`symbol_map`] and
//!   [`first_level_same_symbol_length`].

use crate::table_set::{y2027_level_data, TableSet};
use crate::lcg24::{int_below_at, lcg_states, lcg_step, seeded_state};
use crate::tables::INNER_RATE;
use num_complex::Complex32;
use std::f64::consts::PI;
use std::sync::OnceLock;

/// The three bandwidth modes.
pub const MODES: [&str; 3] = ["500", "2300", "2750"];
/// Levels per mode.
pub const LEVELS: usize = 17;
/// The seed of the per-level tables.
pub const LEVEL_SEED: i64 = 43;
/// FSK pilots per carrier.
pub const FSK_PILOTS: usize = 24;

const CENTRE_HZ: f64 = 1500.0;

/// Index of a mode name in [`MODES`].
pub fn mode_index(mode: &str) -> Option<usize> {
    MODES.iter().position(|m| *m == mode)
}

// --- level records --------------------------------------------------------------------------

/// The given fields of one level; every other field of its record is computed from them.
#[derive(Clone, Copy)]
struct Given {
    fsk: bool,
    bits: u8,
    puncturing: u8,
    width: i16,
    required_snr_db: f64,
    pilots: u8,
    first_row: u8,
    carriers: u8,
    snr_shift_db: f64,
    decode_allowance_ticks: u16,
    phase_snr_bias_db: f64,
    sps_3k: u8,
    fsk_lowest: u8,
    fsk_highest: u8,
    fsk_spacing: u8,
    skip_down: bool,
    carrier_spacing_hz: f64,
}

const FSK: bool = true;
const PHASE: bool = false;

#[allow(clippy::too_many_arguments)]
const fn p(
    fsk: bool, bits: u8, puncturing: u8, width: i16, required_snr_db: f64, pilots: u8, first_row: u8,
    carriers: u8, snr_shift_db: f64, decode_allowance_ticks: u16, phase_snr_bias_db: f64, sps_3k: u8,
    fsk_lowest: u8, fsk_highest: u8, fsk_spacing: u8, skip_down: bool, carrier_spacing_hz: f64,
) -> Given {
    Given {
        fsk, bits, puncturing, width, required_snr_db, pilots, first_row, carriers, snr_shift_db,
        decode_allowance_ticks, phase_snr_bias_db, sps_3k, fsk_lowest, fsk_highest, fsk_spacing, skip_down,
        carrier_spacing_hz,
    }
}

const N: bool = false;
const Y: bool = true;

/// The narrow 11-carrier 32QAM OFDM level of 51 columns: 500 Hz L16 and L17, and 2300 Hz L17.
const NARROW_32QAM: Given = p(PHASE, 5, 6, 51, 5.4, 4, 27, 11, 8.7, 391, -0.4, 64, 0, 0, 0, N, 0.0);

// Columns: family, bits, puncturing period, W, required S/N, pilots, first row, carriers,
// S/N shift, decode allowance (64-sample ticks at 48 kHz), phase S/N bias, samples per symbol
// at 3 kHz, FSK lowest tone, highest tone, tone spacing, skipped stepping down, carrier
// spacing (Hz).
#[rustfmt::skip]
const GIVEN_500: [Given; 17] = [
    p(FSK, 3, 2, 125, -13.6, 24, 0, 1, 3.0, 168, 0.0, 128, 54, 74, 2, N, 0.0),
    p(FSK, 3, 2, 229, -11.2, 24, 0, 1, 3.0, 135, 0.0, 64, 27, 37, 1, Y, 0.0),
    p(FSK, 3, 3, 227, -10.4, 24, 0, 1, 3.0, 154, 0.0, 64, 27, 37, 1, N, 0.0),
    p(PHASE, 1, 3, 394, -8.4, 18, 0, 2, 4.4, 142, 0.0, 32, 0, 0, 0, N, 300.0),
    p(PHASE, 2, 3, 395, -5.4, 18, 0, 2, 4.4, 150, 0.0, 32, 0, 0, 0, N, 300.0),
    p(PHASE, 2, 3, 376, -3.8, 12, 0, 3, 7.2, 150, 0.0, 32, 0, 0, 0, N, 180.0),
    p(PHASE, 2, 3, 150, -1.2, 4, 27, 11, 8.3, 199, 0.0, 64, 0, 0, 0, N, 0.0),
    p(PHASE, 2, 4, 150, 0.6, 4, 27, 11, 8.3, 204, 0.0, 64, 0, 0, 0, N, 0.0),
    p(PHASE, 2, 6, 150, 2.6, 4, 27, 11, 8.3, 204, 0.0, 64, 0, 0, 0, N, 0.0),
    p(PHASE, 3, 4, 150, 5.0, 4, 27, 11, 8.2, 212, 0.0, 64, 0, 0, 0, Y, 0.0),
    p(PHASE, 3, 6, 150, 6.4, 4, 27, 11, 8.2, 230, 0.0, 64, 0, 0, 0, N, 0.0),
    p(PHASE, 4, 7, 155, 8.0, 4, 27, 11, 8.2, 236, -1.59, 64, 0, 0, 0, N, 0.0),
    p(PHASE, 5, 6, 155, 10.6, 4, 27, 11, 8.2, 259, -0.4, 64, 0, 0, 0, N, 0.0),
    p(PHASE, 2, 3, 451, -5.4, 18, 0, 2, 4.4, 180, 0.0, 32, 0, 0, 0, N, 300.0),
    p(FSK, 3, 2, 93, -13.6, 24, 0, 1, 3.0, 192, 0.0, 128, 54, 74, 2, N, 0.0),
    NARROW_32QAM,
    NARROW_32QAM,
];

#[rustfmt::skip]
const GIVEN_2300: [Given; 17] = [
    p(FSK, 3, 2, 125, -13.6, 24, 0, 1, 3.0, 162, 0.0, 128, 33, 96, 2, N, 0.0),
    p(FSK, 3, 2, 229, -11.2, 24, 0, 1, 3.0, 140, 0.0, 64, 17, 48, 2, N, 0.0),
    p(FSK, 4, 3, 229, -9.4, 24, 0, 1, 3.0, 148, 0.0, 64, 17, 48, 2, N, 0.0),
    p(FSK, 4, 3, 396, -6.6, 24, 0, 1, 3.0, 148, 0.0, 32, 9, 24, 1, N, 0.0),
    p(PHASE, 2, 3, 376, -3.6, 12, 0, 3, 6.1, 150, 0.0, 32, 0, 0, 0, N, 600.0),
    p(PHASE, 2, 3, 365, -2.4, 9, 0, 4, 7.1, 164, 0.0, 32, 0, 0, 0, N, 500.0),
    p(PHASE, 2, 3, 355, -0.6, 6, 0, 6, 8.5, 172, 0.0, 32, 0, 0, 0, Y, 320.0),
    p(PHASE, 2, 3, 352, 0.4, 5, 0, 8, 8.6, 176, 0.0, 32, 0, 0, 0, Y, 228.0),
    p(PHASE, 2, 3, 349, 1.3, 4, 0, 10, 8.9, 190, 0.0, 32, 0, 0, 0, N, 210.0),
    p(PHASE, 2, 3, 150, 5.4, 1, 8, 49, 9.4, 263, 0.0, 64, 0, 0, 0, N, 0.0),
    p(PHASE, 2, 4, 150, 7.2, 1, 8, 49, 9.4, 303, 0.0, 64, 0, 0, 0, Y, 0.0),
    p(PHASE, 2, 6, 150, 8.5, 1, 8, 49, 9.4, 319, 0.0, 64, 0, 0, 0, N, 0.0),
    p(PHASE, 3, 4, 150, 11.2, 1, 8, 49, 9.4, 365, 0.0, 64, 0, 0, 0, N, 0.0),
    p(PHASE, 3, 6, 150, 13.2, 1, 8, 49, 9.4, 415, -1.7, 64, 0, 0, 0, Y, 0.0),
    p(PHASE, 4, 7, 155, 14.2, 1, 8, 49, 9.3, 480, -1.59, 64, 0, 0, 0, N, 0.0),
    p(PHASE, 5, 6, 155, 17.2, 1, 8, 49, 9.3, 556, -0.4, 64, 0, 0, 0, N, 0.0),
    NARROW_32QAM,
];

#[rustfmt::skip]
const GIVEN_2750: [Given; 17] = [
    p(FSK, 3, 2, 125, -13.6, 24, 0, 1, 3.0, 150, 0.0, 128, 24, 103, 2, N, 0.0),
    p(FSK, 3, 2, 229, -11.2, 24, 0, 1, 3.0, 118, 0.0, 64, 12, 51, 2, N, 0.0),
    p(FSK, 4, 3, 229, -9.4, 24, 0, 1, 3.0, 140, 0.0, 64, 12, 51, 2, N, 0.0),
    p(FSK, 4, 3, 396, -6.6, 24, 0, 1, 3.0, 136, 0.0, 32, 6, 25, 1, N, 0.0),
    p(PHASE, 2, 3, 376, -3.6, 12, 0, 3, 6.1, 136, 0.0, 32, 0, 0, 0, N, 900.0),
    p(PHASE, 2, 3, 365, -2.4, 9, 0, 4, 7.1, 144, 0.0, 32, 0, 0, 0, N, 660.0),
    p(PHASE, 2, 3, 355, -0.6, 6, 0, 6, 8.4, 152, 0.0, 32, 0, 0, 0, Y, 420.0),
    p(PHASE, 2, 3, 352, 0.4, 5, 0, 8, 8.7, 164, 0.0, 32, 0, 0, 0, Y, 320.0),
    p(PHASE, 2, 3, 349, 1.3, 4, 0, 10, 8.8, 172, 0.0, 32, 0, 0, 0, Y, 250.0),
    p(PHASE, 2, 3, 349, 2.3, 3, 0, 13, 8.8, 180, 0.0, 32, 0, 0, 0, N, 210.0),
    p(PHASE, 2, 3, 150, 6.0, 1, 3, 59, 9.3, 276, 0.0, 64, 0, 0, 0, N, 0.0),
    p(PHASE, 2, 4, 150, 8.0, 1, 3, 59, 9.3, 315, 0.0, 64, 0, 0, 0, Y, 0.0),
    p(PHASE, 2, 6, 150, 9.3, 1, 3, 59, 9.4, 340, 0.0, 64, 0, 0, 0, N, 0.0),
    p(PHASE, 3, 4, 150, 11.8, 1, 3, 59, 9.5, 415, 0.0, 64, 0, 0, 0, N, 0.0),
    p(PHASE, 3, 6, 150, 14.0, 1, 3, 59, 9.5, 450, -1.7, 64, 0, 0, 0, Y, 0.0),
    p(PHASE, 4, 7, 155, 15.0, 1, 3, 59, 9.3, 535, -1.59, 64, 0, 0, 0, N, 0.0),
    p(PHASE, 5, 6, 155, 18.0, 1, 3, 59, 9.3, 636, -0.4, 64, 0, 0, 0, N, 0.0),
];

fn given(mode: usize) -> &'static [Given; 17] {
    match mode {
        0 => &GIVEN_500,
        1 => &GIVEN_2300,
        _ => &GIVEN_2750,
    }
}

/// Info bits per group of coded bits, by puncturing period: (d, m).
fn info_per_group(puncturing: usize) -> (usize, usize) {
    match puncturing {
        2 => (3, 1),
        3 => (2, 1),
        4 => (3, 2),
        5 => (4, 3),
        6 => (5, 4),
        7 => (6, 5),
        8 => (7, 6),
        9 => (8, 7),
        10 => (16, 15),
        _ => panic!("no puncturing period {puncturing}"),
    }
}

#[inline]
fn single(x: f64) -> f64 {
    x as f32 as f64
}

#[inline]
fn rint(x: f64) -> i64 {
    x.round_ties_even() as i64
}

/// The turbo code selector of every level (8 states).
pub const CODE_SELECTOR: usize = 4;
/// The OFDM levels' samples per symbol at 3 kHz.
const OFDM_SPS: usize = 64;
/// The OFDM guard as a fraction of the symbol.
const OFDM_GUARD_FRACTION: f32 = 0.125;
/// One tick of a level's decode allowance, s: 64 samples at 48 kHz.
pub const DECODE_TICK_S: f64 = 64.0 / 48000.0;
/// The S/N reference the level correction is taken from, dB.
pub const SNR_REFERENCE_DB: f64 = 9.4;
/// The shortest preamble, ms, below 4 bits per symbol.
const PREAMBLE_MS: f64 = 80.0;
/// The shortest preamble, ms, at 4 bits per symbol and more.
const PREAMBLE_MS_QAM: f64 = 120.0;

/// Modulation family of a level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Family {
    /// M-ary FSK.
    Fsk,
    /// Single-carrier (few-carrier) PSK.
    Psk,
    /// OFDM (PSK or QAM per carrier).
    Ofdm,
}

impl Family {
    /// `"fsk"`, `"psk"` or `"ofdm"`.
    pub fn as_str(self) -> &'static str {
        match self {
            Family::Fsk => "fsk",
            Family::Psk => "psk",
            Family::Ofdm => "ofdm",
        }
    }

    /// The family of an FSK or phase-modulated level by its samples per symbol at 3 kHz:
    /// phase-modulated levels of [`OFDM_SPS`] are OFDM, the others single-carrier PSK.
    pub fn from_sps(fsk: bool, sps_3k: usize) -> Family {
        if fsk {
            Family::Fsk
        } else if sps_3k == OFDM_SPS {
            Family::Ofdm
        } else {
            Family::Psk
        }
    }
}

/// One level's parameters: the given fields and every field computed from them.
#[derive(Clone, Debug, PartialEq)]
pub struct LevelRecord {
    /// Level number, 1-based.
    pub level: usize,
    pub family: Family,
    /// Bits per symbol.
    pub bits: usize,
    /// Turbo code selector ([`CODE_SELECTOR`]).
    pub code_selector: usize,
    /// Puncturing period selector (0 = unpunctured).
    pub puncturing: usize,
    /// W: grid columns (PSK/OFDM) or data + pilots + 1 (FSK).
    pub width: usize,
    /// Data-carrying symbols per frame.
    pub data_symbols: usize,
    /// Coded bits per frame, n.
    pub coded_bits: usize,
    /// Info bits per frame, k.
    pub info_bits: usize,
    /// Pilots (FSK) or pilot marks (PSK/OFDM) per carrier.
    pub pilots: usize,
    /// Pilot-mask row step (1 for PSK/OFDM, 0 for FSK).
    pub row_step: usize,
    /// First and last pilot-mask row.
    pub first_row: usize,
    pub last_row: usize,
    pub carriers: usize,
    /// QAM pilot-comb cells (OFDM at 4 bits and more), else 0.
    pub comb_cells: usize,
    /// Pilot cells: carriers x pilots + comb cells.
    pub pilot_cells: usize,
    /// Samples per symbol at the 3 kHz symbol-generation rate.
    pub sps_3k: usize,
    /// Guard as a fraction of the symbol (OFDM 1/8, else 0).
    pub guard: f32,
    /// Preamble symbols.
    pub preamble_symbols: usize,
    /// FSK tone grid: lowest and highest tone, span (highest - lowest + 1) and spacing.
    pub fsk_lowest: usize,
    pub fsk_highest: usize,
    pub fsk_span: usize,
    pub fsk_spacing: usize,
    /// Single-carrier PSK: carrier spacing, Hz (0 for the other families).
    pub carrier_spacing_hz: f64,
    /// The S/N this level needs, dB, before the level correction.
    pub required_snr_db: f32,
    /// The level correction: a reading is `raw - (SNR_REFERENCE_DB - snr_shift_db)`.
    pub snr_shift_db: f32,
    /// Added to a PSK/OFDM raw reading, dB.
    pub phase_snr_bias_db: f32,
    /// The level's threshold: `required_snr_db - (SNR_REFERENCE_DB - snr_shift_db)` in single
    /// precision.
    pub threshold_db: f32,
    /// Skipped when stepping down onto it: the step goes one level further.
    pub skip_down: bool,
    /// The time a station allows the other for decoding a frame of this level before its
    /// answer, in [`DECODE_TICK_S`] ticks.
    pub decode_allowance_ticks: u16,
}

impl LevelRecord {
    /// Single-carrier PSK.
    pub fn single_carrier(&self) -> bool {
        self.family == Family::Psk
    }

    /// The carrier frequencies of a single-carrier PSK level, Hz, symmetric about 1500 Hz at
    /// the carrier spacing, in single precision; empty for the other families.
    pub fn carrier_freqs(&self) -> Vec<f64> {
        if self.carrier_spacing_hz == 0.0 {
            return Vec::new();
        }
        let n = self.carriers;
        (0..n).map(|i| single(CENTRE_HZ + self.carrier_spacing_hz * (i as f64 - (n as f64 - 1.0) / 2.0))).collect()
    }

    fn from_given(g: &Given, level: usize) -> LevelRecord {
        let bits = g.bits as usize;
        let sps = g.sps_3k as usize;
        let width = g.width as usize;
        let carriers = g.carriers as usize;
        let pilots = g.pilots as usize;
        let family = Family::from_sps(g.fsk, sps);
        let guard = if family == Family::Ofdm { OFDM_GUARD_FRACTION } else { 0.0 };
        let g1 = guard as f64 + 1.0;
        let symbol_ms = single(g1 * 1000.0 / (INNER_RATE / sps as f64));
        let preamble_ms = if bits >= 4 { PREAMBLE_MS_QAM } else { PREAMBLE_MS };
        let preamble_symbols = (preamble_ms / symbol_ms).ceil() as usize;
        assert!(preamble_symbols <= 255);
        let (required, shift) = (g.required_snr_db as f32, g.snr_shift_db as f32);
        let threshold_db = (required as f64 - (SNR_REFERENCE_DB - shift as f64)) as f32;
        let row_step = (!g.fsk) as usize;
        let first_row = g.first_row as usize;
        let last_row = (carriers - 1) * row_step + first_row;
        assert!(last_row <= 255);
        let mut comb_cells = 0;
        if bits >= 4 && !g.fsk {
            for row in first_row..=last_row {
                let start = 2 + row % 2;
                if start <= width {
                    comb_cells += (width - start) / 8 + 1;
                }
            }
        }
        let pilot_cells = carriers * pilots + comb_cells;
        let columns = if comb_cells != 0 || g.fsk { width - 1 } else { width - 2 };
        let data_symbols = columns * carriers - pilot_cells;
        assert!(data_symbols <= i16::MAX as usize);
        let coded_bits = data_symbols * bits;
        let info_bits = if g.puncturing == 0 {
            coded_bits
        } else {
            let t = coded_bits - (CODE_SELECTOR - 1) * 4;
            let (d, m) = info_per_group(g.puncturing as usize);
            (t - t % d) * m / d
        };
        LevelRecord {
            level,
            family,
            bits,
            code_selector: CODE_SELECTOR,
            puncturing: g.puncturing as usize,
            width,
            data_symbols,
            coded_bits,
            info_bits,
            pilots,
            row_step,
            first_row,
            last_row,
            carriers,
            comb_cells,
            pilot_cells,
            sps_3k: sps,
            guard,
            preamble_symbols,
            fsk_lowest: g.fsk_lowest as usize,
            fsk_highest: g.fsk_highest as usize,
            fsk_span: if g.fsk { (g.fsk_highest - g.fsk_lowest) as usize + 1 } else { 0 },
            fsk_spacing: g.fsk_spacing as usize,
            carrier_spacing_hz: g.carrier_spacing_hz,
            required_snr_db: required,
            snr_shift_db: shift,
            phase_snr_bias_db: g.phase_snr_bias_db as f32,
            threshold_db,
            skip_down: g.skip_down,
            decode_allowance_ticks: g.decode_allowance_ticks,
        }
    }
}

fn build(mode: usize) -> Vec<LevelRecord> {
    given(mode).iter().enumerate().map(|(i, g)| LevelRecord::from_given(g, i + 1)).collect()
}

/// The 17 level records of a mode (`"500"`, `"2300"` or `"2750"`, by [`mode_index`]).
pub fn level_records(mode: usize) -> &'static [LevelRecord] {
    static B: OnceLock<[Vec<LevelRecord>; 3]> = OnceLock::new();
    &B.get_or_init(|| [build(0), build(1), build(2)])[mode]
}

impl LevelRecord {
    /// The decode allowance, s.
    pub fn decode_allowance(&self) -> f64 {
        self.decode_allowance_ticks as f64 * DECODE_TICK_S
    }

    /// Net rate, bps: payload bits per frame time without the preamble.
    pub fn net_rate(&self) -> i64 {
        let g1 = self.guard as f64 + 1.0;
        let payload = (self.info_bits / 8) as f64;
        rint(INNER_RATE / self.sps_3k as f64 * payload * 8.0 / (g1 * (self.width - 1) as f64))
    }
}

// --- the seed-43 level stream --------------------------------------------------------------

/// `n` distinct values of `floor(u * m)` ([`int_below_at`]) in draw order (a value already taken is drawn
/// again); returns them and the LCG state after the last draw used.
pub fn distinct(mut s: u32, n: usize, m: u32) -> (Vec<u32>, u32) {
    assert!(n >= 1 && n <= m as usize);
    let mut seen = vec![false; m as usize];
    let mut out = Vec::with_capacity(n);
    while out.len() < n {
        s = lcg_step(s);
        let x = int_below_at(s, m as i64) as u32;
        assert!(x < m, "floor(u * {m}) = {m} at a draw");
        if !seen[x as usize] {
            seen[x as usize] = true;
            out.push(x);
        }
    }
    (out, s)
}

/// The 24 FSK pilot positions (symbol index, 2..W): an f32 accumulation x = 1,
/// x = x + (W - 2)/24, 24 times, pilot j at floor(x) after the (j + 1)-th addition.
pub fn fsk_pilot_positions(w: i64) -> [i16; FSK_PILOTS] {
    let q = ((w - 2) as f64 / FSK_PILOTS as f64) as f32 as f64;
    let mut x = 1.0f32;
    let mut pos = [0i16; FSK_PILOTS];
    for p in pos.iter_mut() {
        x = (x as f64 + q) as f32;
        *p = x.floor() as i16;
    }
    pos
}

/// The per-level tables of one level.
#[derive(Clone, Debug)]
pub struct LevelTables {
    /// Bit interleaver (n values, n the coded bits).
    pub bit_interleaver: Vec<i32>,
    /// Turbo interleaver (k values, k the info bits).
    pub turbo_interleaver: Vec<i32>,
    /// FSK hop, `[carrier][symbol]`, W - 1 symbols per carrier; empty for PSK/OFDM.
    pub tone_table: Vec<Vec<u8>>,
    /// FSK pilot flags, same shape.
    pub pilot_flags: Vec<Vec<u8>>,
    /// FSK pilot positions per carrier; empty for PSK/OFDM.
    pub pilot_positions: Vec<[i16; FSK_PILOTS]>,
    /// FSK pilot values, same shape as the hop.
    pub pilot_values: Vec<Vec<u8>>,
    /// PSK/OFDM pilot mask, `[row][column]`: rows 0..=last row, columns 0..=W (marks at
    /// columns 2..=W); empty for FSK.
    pub mask: Vec<Vec<u8>>,
    /// PSK/OFDM marks per row in draw order (`[rows][pilots]`); empty for FSK.
    pub marks: Vec<Vec<i16>>,
}

impl LevelTables {
    /// Pilot mask cell `[row][col]`.
    #[inline]
    pub fn mask_at(&self, row: usize, col: usize) -> bool {
        self.mask.get(row).and_then(|r| r.get(col)).is_some_and(|&v| v != 0)
    }

    /// Tables of a level with every cell 0: FSK tables of `carriers` x (`width` - 1), or a
    /// pilot mask of `rows` x (`width` + 1).
    fn blank(fsk: bool, carriers: usize, width: usize, rows: usize, bil: Vec<i32>, til: Vec<i32>) -> LevelTables {
        let (c, r) = if fsk { (carriers, 0) } else { (0, rows) };
        LevelTables {
            bit_interleaver: bil,
            turbo_interleaver: til,
            tone_table: vec![vec![0; width - 1]; c],
            pilot_flags: vec![vec![0; width - 1]; c],
            pilot_positions: vec![[0; FSK_PILOTS]; c],
            pilot_values: vec![vec![0; width - 1]; c],
            mask: vec![vec![0; width + 1]; r],
            marks: Vec::new(),
        }
    }
}

fn build_level_tables(mode: usize) -> Vec<LevelTables> {
    let recs = level_records(mode);
    let mut s = seeded_state(LEVEL_SEED);
    let mut out = Vec::with_capacity(LEVELS);
    for r in recs {
        let (n, k) = (r.coded_bits, r.info_bits);
        let w = r.width as i64;
        let bits = r.bits as u32;
        let (bil, s1) = distinct(s, n, n as u32);
        let (til, s2) = distinct(s1, k, k as u32);
        s = s2;
        let mut d = LevelTables::blank(
            r.family == Family::Fsk,
            r.carriers,
            r.width,
            r.last_row + 1,
            bil.into_iter().map(|v| v as i32).collect(),
            til.into_iter().map(|v| v as i32).collect(),
        );
        if r.family == Family::Fsk {
            let (base, span, spacing) = (r.fsk_lowest as u32, r.fsk_span as u32, r.fsk_spacing as u32);
            let m = span / spacing + (spacing > 1) as u32;
            let st = lcg_states(s, (w - 1) as usize + FSK_PILOTS);
            for j in 0..(w - 1) as usize {
                let v = base + spacing * int_below_at(st[j], m as i64) as u32 + ((j % 2 == 0) && spacing > 1) as u32;
                d.tone_table[0][j] = v as u8;
            }
            let pos = fsk_pilot_positions(w);
            d.pilot_positions[0] = pos;
            for (i, &ps) in pos.iter().enumerate() {
                d.pilot_flags[0][(ps - 2) as usize] = 1;
                d.pilot_values[0][(ps - 2) as usize] =
                    ((int_below_at(st[(w - 1) as usize + i], 8) as u32) << (bits - 3)) as u8;
            }
            s = *st.last().unwrap();
        } else {
            let qam = r.family == Family::Ofdm && bits >= 4;
            let step = r.row_step;
            let mut row = r.first_row;
            let pilots = r.pilots;
            while row <= r.last_row {
                let (v, s1) = if qam {
                    distinct(s, pilots, ((w - 8) / 8 + 1) as u32)
                } else {
                    distinct(s, pilots, (w - 8) as u32)
                };
                s = s1;
                let v: Vec<i16> = v
                    .into_iter()
                    .map(|x| if qam { (8 * x + 3 + (row % 2) as u32) as i16 } else { (x + 5) as i16 })
                    .collect();
                for &c in &v {
                    d.mask[row][c as usize] = 1;
                }
                d.marks.push(v);
                if step == 0 {
                    break;
                }
                row += step;
            }
        }
        out.push(d);
    }
    out
}

/// The per-level tables of a mode, L1..L17 (one LCG stream after seed 43).
pub fn level_tables(mode: usize) -> &'static [LevelTables] {
    level_tables_in(mode, TableSet::Pre2027)
}

/// The per-level tables of a mode in table set `set`: generated ([`TableSet::Pre2027`]) or
/// read from the set's data ([`TableSet::Y2027`]).
pub fn level_tables_in(mode: usize, set: TableSet) -> &'static [LevelTables] {
    static T: OnceLock<[[OnceLock<Vec<LevelTables>>; 3]; 2]> = OnceLock::new();
    let t = T.get_or_init(Default::default);
    t[set.index()][mode].get_or_init(|| match set {
        TableSet::Pre2027 => build_level_tables(mode),
        TableSet::Y2027 => parse_level_tables(mode, y2027_level_data(mode), true).expect("2027 level data"),
    })
}

/// The per-level tables of a mode read from `data` (the layout of [`crate::table_set`]):
/// `turbo_first` puts each level's turbo interleaver before its bit interleaver. The data
/// must end, after the 17 levels, with exactly its 2-byte check sum.
pub fn parse_level_tables(mode: usize, data: &[u8], turbo_first: bool) -> Result<Vec<LevelTables>, String> {
    let mut pos = 0usize;
    let mut rd = |n: usize| -> Result<Vec<u16>, String> {
        let end = pos + 2 * n;
        let b = data.get(pos..end).ok_or_else(|| format!("level data ends at {} of {end} bytes", data.len()))?;
        pos = end;
        Ok(b.chunks_exact(2).map(|p| u16::from_be_bytes([p[0], p[1]])).collect())
    };
    let mut out = Vec::with_capacity(LEVELS);
    for r in level_records(mode) {
        let (n, k) = (r.coded_bits, r.info_bits);
        let w = r.width;
        let c = r.carriers;
        let pilots = r.pilots;
        let (bil, til) = if turbo_first {
            let t = rd(k)?;
            (rd(n)?, t)
        } else {
            let b = rd(n)?;
            (b, rd(k)?)
        };
        let mut d = LevelTables::blank(
            r.family == Family::Fsk,
            c,
            w,
            r.last_row + 1,
            bil.into_iter().map(|v| v as i32).collect(),
            til.into_iter().map(|v| v as i32).collect(),
        );
        if r.family == Family::Fsk {
            let hop = rd((w - 1) * c)?;
            for j in 0..w - 1 {
                for ci in 0..c {
                    d.tone_table[ci][j] = hop[j * c + ci] as u8;
                }
            }
            let pp = rd(c * pilots)?;
            for ci in 0..c {
                for i in 0..pilots {
                    d.pilot_positions[ci][i] = pp[ci * pilots + i] as i16;
                }
            }
            let fv = rd(c * (w - 1) * 2)?;
            for ci in 0..c {
                for j in 0..w - 1 {
                    d.pilot_flags[ci][j] = fv[2 * (ci * (w - 1) + j)] as u8;
                    d.pilot_values[ci][j] = fv[2 * (ci * (w - 1) + j) + 1] as u8;
                }
            }
        } else {
            let (first, last, step) = (r.first_row, r.last_row, r.row_step);
            let rows: Vec<usize> = if step == 0 { vec![first] } else { (first..=last).step_by(step).collect() };
            let marks = rd(rows.len() * pilots)?;
            d.marks = marks.chunks(pilots.max(1)).map(|m| m.iter().map(|&v| v as i16).collect()).collect();
            let mask = rd(rows.len() * (w - 1))?;
            for (i, &row) in rows.iter().enumerate() {
                for j in 0..w - 1 {
                    d.mask[row][2 + j] = mask[i * (w - 1) + j] as u8;
                }
            }
        }
        out.push(d);
    }
    if pos + 2 != data.len() {
        return Err(format!("level data: 17 levels end at {pos}, the file at {} (want 2 more)", data.len()));
    }
    Ok(out)
}

// --- the turbo trellis ----------------------------------------------------------------------

/// Generator taps of the three constituent codes, feedback and feed-forward, highest power
/// of D first: (7, 5), (13, 15), (23, 35) octal.
pub const TRELLIS: [(&[u8], &[u8]); 3] = [
    (&[1, 1, 1], &[1, 0, 1]),
    (&[1, 1, 0, 1], &[1, 0, 1, 1]),
    (&[1, 0, 0, 1, 1], &[1, 1, 1, 0, 1]),
];

/// Trellis tables, indexed `[state][input or step][code]` (code 0..3 = selector 3, 4, 5).
#[derive(Clone, Debug)]
pub struct Trellis {
    pub next_state: [[[i16; 3]; 2]; 16],
    pub parity: [[[i16; 3]; 2]; 16],
    pub predecessor: [[[i16; 3]; 2]; 16],
    pub tail_input: [[[i16; 3]; 4]; 16],
}

/// The trellis tables of the three recursive systematic codes (4, 8 and 16 states).
pub fn trellis() -> &'static Trellis {
    static T: OnceLock<Trellis> = OnceLock::new();
    T.get_or_init(|| {
        let par = |x: u32| (x.count_ones() & 1) as i16;
        let mut t = Trellis {
            next_state: [[[0; 3]; 2]; 16],
            parity: [[[0; 3]; 2]; 16],
            predecessor: [[[0; 3]; 2]; 16],
            tail_input: [[[0; 3]; 4]; 16],
        };
        for (c, (fb, ff)) in TRELLIS.iter().enumerate() {
            let mem = fb.len() - 1;
            let size = 1u32 << mem;
            let fbm: u32 = fb[..mem].iter().enumerate().map(|(i, &b)| (b as u32) << (mem - 1 - i)).sum();
            let ffm: u32 = ff.iter().enumerate().map(|(i, &b)| (b as u32) << (mem - i)).sum();
            for s in 0..size {
                for u in 0..2u32 {
                    let a = u ^ par(s & fbm) as u32;
                    let ns = ((s << 1) | a) & (size - 1);
                    t.next_state[s as usize][u as usize][c] = ns as i16;
                    t.parity[s as usize][u as usize][c] = par(((s << 1) | a) & ffm);
                    t.predecessor[ns as usize][u as usize][c] = s as i16;
                }
                let mut x = s;
                for step in 0..mem {
                    t.tail_input[s as usize][step][c] = par(x & fbm);
                    x = (x << 1) & (size - 1);
                }
            }
        }
        t
    })
}

// --- constellations -------------------------------------------------------------------------

fn inv_gray(mut i: u32) -> u32 {
    let mut g = 0;
    while i != 0 {
        g ^= i;
        i >>= 1;
    }
    g
}

fn qam_amplitudes<const N: usize>(peak: f64, odd: [i32; N]) -> [f64; N] {
    let top = (2 * N - 1) as f64;
    odd.map(|k| k as f64 * peak * 2f64.sqrt() / top)
}

/// The constellations, `[bits - 1][point]` (6 x 64, single precision):
/// PSK (1-3 bits) at angle 2 pi inv_gray(p) / 2^bits, cos and sin in double precision rounded
/// to single; 16-, 32- (cross) and 64-QAM from odd levels times a peak amplitude.
pub fn constellations() -> &'static [[Complex32; 64]; 6] {
    static C: OnceLock<[[Complex32; 64]; 6]> = OnceLock::new();
    C.get_or_init(|| {
        let mut out = [[Complex32::new(0.0, 0.0); 64]; 6];
        for bits in 1..=3u32 {
            for p in 0..(1u32 << bits) {
                let angle = 2.0 * PI * inv_gray(p) as f64 / (1u32 << bits) as f64;
                out[bits as usize - 1][p as usize] = Complex32::new(angle.cos() as f32, angle.sin() as f32);
            }
        }
        let [a, b] = qam_amplitudes(0.55, [3, 1]);
        let lv = [-a, -b, a, b];
        for p in 0..16 {
            out[3][p] = Complex32::new(lv[p >> 2] as f32, lv[p & 3] as f32);
        }
        let [a, b, c] = qam_amplitudes(0.75, [1, 3, 5]);
        let octet = [(a, a), (b, a), (b, c), (c, a), (a, b), (b, b), (a, c), (c, b)];
        for p in 0..32 {
            let (re, im) = octet[p & 7];
            out[4][p] = Complex32::new(
                (if p & 16 != 0 { -re } else { re }) as f32,
                (if p & 8 != 0 { -im } else { im }) as f32,
            );
        }
        let [aa, bb, cc, dd] = qam_amplitudes(0.8, [7, 5, 3, 1]);
        let lv = [-aa, -bb, -dd, -cc, aa, bb, dd, cc];
        for p in 0..64 {
            out[5][p] = Complex32::new(lv[p >> 3] as f32, lv[p & 7] as f32);
        }
        out
    })
}

// --- small byte tables ----------------------------------------------------------------------

/// The FSK symbol map, `[value][bits - 2]`: the inverse Gray code of the value below
/// 2^bits, 0 above.
pub fn symbol_map() -> [[u8; 3]; 16] {
    let mut out = [[0u8; 3]; 16];
    for j in 0..3 {
        for i in 0..(4u32 << j) {
            out[i as usize][j] = inv_gray(i) as u8;
        }
    }
    out
}

/// One byte per level: for levels other than single-carrier PSK, the first such level with
/// the same samples per symbol; 0 otherwise.
pub fn first_level_same_symbol_length(mode: usize) -> [u8; LEVELS] {
    let recs = level_records(mode);
    let mut out = [0u8; LEVELS];
    for l in (0..LEVELS).rev() {
        if !recs[l].single_carrier() {
            out[l] = (0..LEVELS)
                .find(|&j| !recs[j].single_carrier() && recs[j].sps_3k == recs[l].sps_3k)
                .map(|j| j as u8 + 1)
                .unwrap();
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pilot_positions_last() {
        // the f32 accumulation falls short at W = 93, 229, 396
        assert_eq!(fsk_pilot_positions(93)[23], 91);
        assert_eq!(fsk_pilot_positions(229)[23], 227);
        assert_eq!(fsk_pilot_positions(396)[23], 394);
        assert_eq!(fsk_pilot_positions(125)[23], 124);
    }

    #[test]
    fn record_basics() {
        for m in 0..3 {
            for (i, r) in level_records(m).iter().enumerate() {
                let (n, k) = (r.coded_bits, r.info_bits);
                assert!(k <= n && k > 0, "mode {m} L{}", i + 1);
            }
        }
    }
}
