//! Protocol tables and per-level parameters, as a receiver or transmitter needs them.
//!
//! [`Tables`] is the table set of one bandwidth mode: the whitening PRBS, the trellis, the
//! FSK symbol map, the constellations, the 13-carrier PSK phase scrambling and the OFDM phase
//! scrambling / QAM pilot comb (all one LCG stream after seed 292), plus the per-level
//! [`LevelParams`] built from the level records and the seed-43 stream of
//! [`crate::vara_tables`]. In [`TableSet::Y2027`] the per-level tables and both phase
//! scramblings come from that set's data instead ([`crate::table_set`]).
//!
//! The family (FSK / single-carrier PSK / OFDM) comes from the level record itself, so the
//! three bandwidth modes share one code path.

use crate::table_set::{y2027_phase_ofdm, y2027_phase_psk13, TableSet};
use crate::lcg24::{table_ints, TABLE_SEED};
use crate::vara_tables::{self as vt, LevelRecord, LevelTables, Trellis};
pub use crate::vara_tables::Family;
use num_complex::{Complex32, Complex64};
use std::f64::consts::PI;
use std::sync::{Arc, OnceLock};

/// Everything downstream of the soundcard runs at 12 kHz.
pub const RATE: f64 = 12000.0;
/// The internal symbol-generation rate; samples per symbol at 12 kHz = inner * 4.
pub const INNER_RATE: f64 = 3000.0;
/// OFDM guard in 12 kHz samples (FFT 256 + 32).
pub const OFDM_GUARD: usize = 32;

/// The 13-carrier PSK phase scrambling draws its phase indices carrier-major: carrier c's
/// first [`SCR13_STRIDE`] columns at `SCR13_STRIDE * c + column`, then the remaining
/// `SCR13_COLS - SCR13_STRIDE` columns of every carrier after all 13 carriers' first parts.
const SCR13_STRIDE: usize = 411;
/// Columns of the 13-carrier PSK phase scrambling.
const SCR13_COLS: usize = 471;
/// The OFDM phase scrambling draws its phase indices row-major, [`OFDM_STRIDE`] per FFT row:
/// grid column c (1-based) of FFT row r at `OFDM_STRIDE * r + c - 1`.
const OFDM_STRIDE: usize = 409;
/// Widest OFDM grid (columns).
pub const OFDM_COLS: usize = 155;
/// Values of the whitening PRBS.
const WHITENING_LEN: usize = 150_000;
/// Phase indices drawn for the phase scramblings.
const PHASE_INDEX_COUNT: usize = 65_000;
/// Phase-index alphabet: `floor(u * 129)`, 0..=128, a phase of `index mod 128` / 128 turns.
const PHASE_INDEX_RANGE: u32 = 129;
/// Phases per turn of a phase index.
const PHASE_STEPS: u32 = 128;

/// Everything needed to demodulate and decode one speed level of one mode.
#[derive(Clone, Debug)]
pub struct LevelParams {
    /// Mode index into [`vt::MODES`].
    pub mode: usize,
    pub level: usize,
    pub family: Family,
    /// Bits per symbol.
    pub bits: usize,
    /// Turbo code selector (4 = 8 states).
    pub code_sel: usize,
    /// Puncturing period selector.
    pub rate_sel: usize,
    /// Info bits per frame.
    pub k: usize,
    /// Codeword / tx bits per frame.
    pub n: usize,
    /// Data-carrying symbols per frame.
    pub data_syms: usize,
    /// Grid columns (PSK/OFDM) or data + pilots + 1 (FSK).
    pub width: usize,
    pub carriers: usize,
    /// Samples per symbol at 3 kHz.
    pub inner: usize,
    /// Preamble symbols.
    pub pre: usize,
    /// FSK tone grid: lowest tone, span, spacing.
    pub base: usize,
    pub span: usize,
    pub spacing: usize,
    /// A single-carrier PSK level's carrier frequencies, Hz ([`LevelRecord::carrier_freqs`]);
    /// empty for FSK and OFDM levels (OFDM carriers are [`LevelParams::rows`]).
    pub freqs: Vec<f64>,
    /// Bit interleaver: `t[i] = c[bit_il[i]]`.
    pub bit_il: Vec<usize>,
    /// Turbo (info-bit) interleaver.
    pub turbo_il: Vec<usize>,
    /// FSK per-symbol tone hop (W - 1 entries).
    pub hop: Vec<i64>,
    /// FSK pilot flags in the data region.
    pub pilot_flags: Vec<i64>,
    /// FSK pilot symbol values.
    pub pilot_values: Vec<i64>,
    /// Constellation points for this level's `bits`.
    pub points: Vec<Complex64>,
    /// OFDM carrier rows (absolute FFT bins); empty otherwise.
    pub rows: Vec<usize>,
    lv: &'static LevelTables,
    data_columns: Vec<OnceLock<Vec<usize>>>,
}

impl LevelParams {
    /// This level's pilot-mask cell `[row][col]`.
    #[inline]
    pub fn mask(&self, row: usize, col: usize) -> bool {
        self.lv.mask_at(row, col)
    }

    /// The raw per-level tables.
    pub fn level_tables(&self) -> &'static LevelTables {
        self.lv
    }

    /// Mode name.
    pub fn mode_name(&self) -> &'static str {
        vt::MODES[self.mode]
    }

    /// Samples per symbol at 12 kHz (FSK symbol / PSK symbol / OFDM FFT size).
    pub fn sps(&self) -> usize {
        self.inner * 4
    }

    /// Samples per symbol period on the air (OFDM adds the guard).
    pub fn period(&self) -> usize {
        if self.family == Family::Ofdm { self.sps() + OFDM_GUARD } else { self.sps() }
    }

    /// Pilot symbols per FSK frame.
    pub fn fsk_pilots(&self) -> usize {
        self.width - self.data_syms - 1
    }

    /// Total FSK symbols in a frame, preamble included: preamble + data + pilots, which is
    /// `pre + width - 1`. Defined for every family (frame lengths take it for PSK levels too).
    pub fn fsk_symbols(&self) -> usize {
        self.pre + self.width - 1
    }

    /// Data symbols per carrier (PSK/OFDM).
    pub fn per_carrier(&self) -> usize {
        self.data_syms / self.carriers
    }

    /// Symbol periods a burst occupies, preamble included.
    pub fn frame_symbols(&self) -> usize {
        match self.family {
            Family::Fsk => self.fsk_symbols(),
            Family::Ofdm => self.pre + self.width - 1,
            Family::Psk => self.pre + self.width,
        }
    }

    /// Per-carrier transmit delay in 12 kHz samples.
    pub fn delays(&self) -> Vec<usize> {
        let step = self.sps() / self.inner;
        let r = |x: f64| x.round_ties_even() as usize;
        match self.carriers {
            1 => vec![0],
            3 => vec![0, r(self.inner as f64 / 3.0) * step, r(2.0 * self.inner as f64 / 3.0) * step],
            n => (0..n).map(|c| if c % 2 == 0 { 0 } else { r(self.inner as f64 / 2.0) * step }).collect(),
        }
    }

    /// The grid columns of `carrier` that carry data, in order (cached).
    pub fn data_columns(&self, carrier: usize) -> &[usize] {
        self.data_columns[carrier].get_or_init(|| self.build_data_columns(carrier))
    }

    fn build_data_columns(&self, carrier: usize) -> Vec<usize> {
        let mut cols: Vec<usize> = if self.family == Family::Ofdm {
            let row = self.rows[carrier];
            (1..self.width)
                .filter(|&c| {
                    let mut mark = self.mask(row, c + 1);
                    if self.bits >= 4 {
                        mark |= c >= 1 + row % 2 && (c - 1 - row % 2) % 8 == 0;
                    } else {
                        mark |= c == 1;
                    }
                    !mark
                })
                .collect()
        } else {
            (1..self.width).filter(|&c| !self.mask(carrier, c)).collect()
        };
        cols.truncate(self.per_carrier());
        cols
    }

    /// The pilot-comb columns of an OFDM QAM carrier.
    pub fn comb_columns(&self, carrier: usize) -> Vec<usize> {
        let row = self.rows[carrier];
        (1 + row % 2..self.width).step_by(8).collect()
    }
}

impl std::fmt::Display for LevelParams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} Hz L{} ({}, {} bit/sym, {} carrier{}, k={} n={})",
            self.mode_name(),
            self.level,
            self.family.as_str(),
            self.bits,
            self.carriers,
            if self.carriers != 1 { "s" } else { "" },
            self.k,
            self.n
        )
    }
}

/// The table set of one bandwidth mode, with per-level parameters.
#[derive(Debug)]
pub struct Tables {
    /// Mode index into [`vt::MODES`].
    pub mode: usize,
    /// The table set these tables come from.
    pub set: TableSet,
    /// Whitening PRBS, `floor(u * 2)`, 150 000 values.
    pub prbs: Vec<i8>,
    /// Trellis tables.
    pub trellis: &'static Trellis,
    /// FSK inverse-Gray symbol map.
    pub symbol_map: [[u8; 3]; 16],
    /// 13-carrier phase scrambling of the single-carrier PSK levels, `[column][carrier]`.
    pub scr13: Vec<[Complex64; 13]>,
    /// OFDM phase scrambling, `[FFT row - mc_row_base][column]` (column 0 is NaN).
    pub mc_scr: Vec<Vec<Complex64>>,
    /// OFDM QAM pilot comb, same shape (0 off the comb).
    pub mc_comb: Vec<Vec<Complex64>>,
    /// First FFT row of `mc_scr`.
    pub mc_row_base: usize,
    levels: Vec<Arc<LevelParams>>,
}

/// The phase indices: `floor(u * 129)`, 65 000 draws after seed 292.
pub fn phase_indices() -> &'static [u32] {
    static P: OnceLock<Vec<u32>> = OnceLock::new();
    P.get_or_init(|| table_ints(PHASE_INDEX_COUNT, PHASE_INDEX_RANGE, TABLE_SEED))
}

/// The 2027 phase data as indices.
fn y2027_indices(ofdm: bool) -> &'static [u32] {
    static P: OnceLock<[Vec<u32>; 2]> = OnceLock::new();
    let p = P.get_or_init(|| {
        [y2027_phase_psk13().iter().map(|&v| v as u32).collect(), y2027_phase_ofdm().iter().map(|&v| v as u32).collect()]
    });
    &p[ofdm as usize]
}

impl Tables {
    /// Build the pre-2027 tables of mode `"500"`, `"2300"` or `"2750"`.
    pub fn new(mode: &str) -> Result<Tables, String> {
        Self::new_in(mode, TableSet::Pre2027)
    }

    /// Build the tables of mode `"500"`, `"2300"` or `"2750"` in table set `set`.
    pub fn new_in(mode: &str, set: TableSet) -> Result<Tables, String> {
        let mi = vt::mode_index(mode).ok_or_else(|| format!("mode must be one of {:?}", vt::MODES))?;
        Ok(Self::for_index(mi, set))
    }

    /// The shared, lazily built pre-2027 tables of a mode.
    pub fn shared(mode: &str) -> Result<&'static Tables, String> {
        Self::shared_in(mode, TableSet::Pre2027)
    }

    /// The shared, lazily built tables of a mode in table set `set`.
    pub fn shared_in(mode: &str, set: TableSet) -> Result<&'static Tables, String> {
        static T: OnceLock<[[OnceLock<Tables>; 3]; 2]> = OnceLock::new();
        let mi = vt::mode_index(mode).ok_or_else(|| format!("mode must be one of {:?}", vt::MODES))?;
        let t = T.get_or_init(Default::default);
        Ok(t[set.index()][mi].get_or_init(|| Self::for_index(mi, set)))
    }

    fn for_index(mode: usize, set: TableSet) -> Tables {
        let prbs = table_ints(WHITENING_LEN, 2, TABLE_SEED).into_iter().map(|v| v as i8).collect();
        let (psk13, ofdm) = match set {
            TableSet::Pre2027 => (phase_indices(), phase_indices()),
            TableSet::Y2027 => (y2027_indices(false), y2027_indices(true)),
        };
        let (scr13, (mc_scr, mc_comb, mc_row_base)) = (build_scr13(psk13), build_mc(mode, ofdm));
        let mut t = Tables {
            mode,
            set,
            prbs,
            trellis: vt::trellis(),
            symbol_map: vt::symbol_map(),
            scr13,
            mc_scr,
            mc_comb,
            mc_row_base,
            levels: Vec::new(),
        };
        t.levels = (1..=vt::LEVELS).map(|l| Arc::new(build_level(mode, l, set))).collect();
        t
    }

    /// Mode name.
    pub fn mode_name(&self) -> &'static str {
        vt::MODES[self.mode]
    }

    /// Next state `[state][input][code]`.
    pub fn next_state(&self) -> &[[[i16; 3]; 2]; 16] {
        &self.trellis.next_state
    }
    /// Parity `[state][input][code]`.
    pub fn parity(&self) -> &[[[i16; 3]; 2]; 16] {
        &self.trellis.parity
    }
    /// Tail input `[state][step][code]`.
    pub fn tail_in(&self) -> &[[[i16; 3]; 4]; 16] {
        &self.trellis.tail_input
    }

    /// The parameters of level `lvl` (1-based).
    pub fn level(&self, lvl: usize) -> &LevelParams {
        &self.levels[lvl - 1]
    }

    /// A shareable handle to level `lvl`.
    pub fn level_arc(&self, lvl: usize) -> Arc<LevelParams> {
        self.levels[lvl - 1].clone()
    }

    /// All levels, optionally of one family.
    pub fn levels(&self, family: Option<Family>) -> Vec<&LevelParams> {
        self.levels.iter().map(|p| &**p).filter(|p| family.is_none_or(|f| p.family == f)).collect()
    }

    /// This level's OFDM phase-scrambling cells, `[carrier][column]`.
    pub fn ofdm_scrambling(&self, p: &LevelParams) -> Vec<&[Complex64]> {
        p.rows.iter().map(|&r| self.mc_scr[r - self.mc_row_base].as_slice()).collect()
    }

    /// The pilot-comb cells of an OFDM QAM level, `[carrier][column]`.
    pub fn comb_reference(&self, p: &LevelParams) -> Vec<&[Complex64]> {
        p.rows.iter().map(|&r| self.mc_comb[r - self.mc_row_base].as_slice()).collect()
    }
}

/// `exp(2 pi i (v mod 128) / 128)`.
fn phase(v: u32) -> Complex64 {
    let th = 2.0 * PI * (v % PHASE_STEPS) as f64 / PHASE_STEPS as f64;
    Complex64::new(th.cos(), th.sin())
}

fn build_scr13(v: &[u32]) -> Vec<[Complex64; 13]> {
    (0..SCR13_COLS)
        .map(|j| {
            let mut row = [Complex64::new(0.0, 0.0); 13];
            for (c, cell) in row.iter_mut().enumerate() {
                let idx = if j < SCR13_STRIDE {
                    SCR13_STRIDE * c + j
                } else {
                    13 * SCR13_STRIDE + (SCR13_COLS - SCR13_STRIDE) * c + j - SCR13_STRIDE
                };
                *cell = phase(v[idx]);
            }
            row
        })
        .collect()
}

#[allow(clippy::type_complexity)]
fn build_mc(mode: usize, v: &[u32]) -> (Vec<Vec<Complex64>>, Vec<Vec<Complex64>>, usize) {
    let carriers = vt::level_records(mode)
        .iter()
        .filter(|r| r.family == Family::Ofdm)
        .map(|r| r.carriers)
        .max()
        .unwrap();
    let base = first_ofdm_row(carriers);
    let mut scr = Vec::with_capacity(carriers);
    let mut comb = Vec::with_capacity(carriers);
    for row in base..base + carriers {
        // grid column 0 carries no scrambling
        let mut s = vec![Complex64::new(f64::NAN, 0.0)];
        s.extend((1..OFDM_COLS).map(|c| phase(v[OFDM_STRIDE * row + c - 1]).conj()));
        let mut cb = vec![Complex64::new(0.0, 0.0); OFDM_COLS];
        for c in (1 + row % 2..OFDM_COLS).step_by(8) {
            cb[c] = s[c];
        }
        scr.push(s);
        comb.push(cb);
    }
    (scr, comb, base)
}

/// The FFT row of an OFDM level's first carrier: the carriers centred on row 32.
fn first_ofdm_row(carriers: usize) -> usize {
    32 - (carriers - 1) / 2
}

fn build_level(mode: usize, lvl: usize, set: TableSet) -> LevelParams {
    let r: &LevelRecord = &vt::level_records(mode)[lvl - 1];
    let lv = &vt::level_tables_in(mode, set)[lvl - 1];
    let carriers = r.carriers;
    let bits = r.bits;
    let family = r.family;
    let consts: &[[Complex32; 64]; 6] = vt::constellations();
    let rows = if family == Family::Ofdm {
        let first = first_ofdm_row(carriers);
        (first..first + carriers).collect()
    } else {
        Vec::new()
    };
    LevelParams {
        mode,
        level: lvl,
        family,
        bits,
        code_sel: r.code_selector,
        rate_sel: r.puncturing,
        k: r.info_bits,
        n: r.coded_bits,
        data_syms: r.data_symbols,
        width: r.width,
        carriers,
        inner: r.sps_3k,
        pre: r.preamble_symbols,
        base: r.fsk_lowest,
        span: r.fsk_span,
        spacing: r.fsk_spacing,
        freqs: r.carrier_freqs(),
        bit_il: lv.bit_interleaver.iter().map(|&v| v as usize).collect(),
        turbo_il: lv.turbo_interleaver.iter().map(|&v| v as usize).collect(),
        hop: lv.tone_table.first().map(|t| t.iter().map(|&v| v as i64).collect()).unwrap_or_default(),
        pilot_flags: lv.pilot_flags.first().map(|t| t.iter().map(|&v| v as i64).collect()).unwrap_or_default(),
        pilot_values: lv.pilot_values.first().map(|t| t.iter().map(|&v| v as i64).collect()).unwrap_or_default(),
        points: consts[bits - 1][..1 << bits].iter().map(|c| Complex64::new(c.re as f64, c.im as f64)).collect(),
        rows,
        lv,
        data_columns: (0..carriers).map(|_| OnceLock::new()).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn families() {
        let t = Tables::new("2300").unwrap();
        let f: Vec<_> = t.levels(None).iter().map(|p| p.family).collect();
        assert_eq!(f[0], Family::Fsk);
        assert_eq!(f[4], Family::Psk);
        assert_eq!(f[9], Family::Ofdm);
        assert_eq!(t.level(17).rows.first(), Some(&27));
        assert!(Tables::new("1000").is_err());
    }
}
