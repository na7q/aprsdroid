//! The per-frame S/N reading the rate decisions take.
//!
//! Each good frame's S/N comes from the demodulator's view of the frame's known symbols, one
//! formula per family, then a per-level correction and a smoothing step:
//!
//! * PSK: m = median over every pilot of |Im(u)|, u = r conj(p) / |r conj(p)| (|sin| of the
//!   phase error), the frame's common rotation taken out first, combined in quadrature with
//!   the floor [`phase_floor`]; raw = -20 log10(m) - 20.91 + 10 log10(carriers) + 10 log10(64 / sps) + bias.
//! * OFDM: the same on the pilot-mask cells' recovered points, 20.81 in place of 20.91.
//! * FSK: per pilot symbol the power in its tone's bin over the mean power of the carrier's
//!   other tone bins; raw = 10 log10(median) + 10 log10(carriers) + 10 log10(64 / sps) - 17.2;
//!   the frame's reading is capped at [`FSK_CLEAN`] (per symbol length, [`fsk_clean`]).
//! * every family: frame = raw - (9.4 - shift), shift and bias the level record's
//!   [`LevelRecord::snr_shift_db`] and [`LevelRecord::phase_snr_bias_db`]; sps the samples per
//!   symbol at 3 kHz.
//! * [`Smoother`]: (previous + new) / 2 when the reading rose, else the new reading.
//!
//! Control bursts have their own reading ([`control_reading`], [`ControlSmoother`]): each
//! data symbol's 2048 samples (48 kHz) zero-padded four times, the tone's power over the mean
//! of its 13-tone window's other positions, median, `raw = 10 log10(median) + 10 log10(tones)
//! + 10 log10(1/2) - 13.8`, reading = raw - (9.4 - c), c = 3 / 3 / 6 by family; the symbol
//! windows are taken [`CTL_LAG`] samples late by default.

use num_complex::Complex64;
use rustfft::FftPlanner;
use vara_dsp::tables::{Family, LevelParams, Tables};
use vara_dsp::vara_tables::LevelRecord;

use crate::name::Name;

/// The PSK reading's calibration offset, dB: subtracted from the phase-error term.
pub const PSK_OFFSET_DB: f64 = 20.91;
/// The OFDM reading's calibration offset, dB.
pub const OFDM_OFFSET_DB: f64 = 20.81;
/// The FSK reading's calibration offset, dB: subtracted from the pilot-ratio term.
pub const FSK_OFFSET_DB: f64 = 17.2;
/// The phase-error floor, dB, combined in quadrature with the PSK/OFDM median: it bounds the
/// reading of a clean frame.
pub const PHASE_FLOOR_DB: f64 = -41.4;

/// The calibration offset of the raw formula of family `f`.
pub fn family_const(f: Family) -> f64 {
    match f {
        Family::Psk => PSK_OFFSET_DB,
        Family::Ofdm => OFDM_OFFSET_DB,
        Family::Fsk => FSK_OFFSET_DB,
    }
}

/// [`PHASE_FLOOR_DB`] as an amplitude.
pub fn phase_floor() -> f64 {
    10f64.powf(PHASE_FLOOR_DB / 20.0)
}
/// frame = raw - (LEVEL_REF - shift).
pub const LEVEL_REF: f64 = vara_dsp::vara_tables::SNR_REFERENCE_DB;
/// The most an FSK frame reads, dB (the tone's own leakage bounds the ratio).
pub const FSK_CLEAN: f64 = 2.15;
/// The most an FSK frame of 128-sample symbols reads, dB.
pub const FSK_CLEAN_LONG: f64 = 7.7;
/// A symbol's |u| (PSK/OFDM) or noise mean (FSK) at or below this counts as 0.
pub const TINY: f64 = 1.0 / 128.0;

/// The FSK cap for a symbol length (samples at 12 kHz): [`FSK_CLEAN_LONG`] at 128, else
/// [`FSK_CLEAN`].
pub fn fsk_clean(sps: usize) -> f64 {
    if sps == 128 { FSK_CLEAN_LONG } else { FSK_CLEAN }
}

/// The median: the middle element, or the mean of the two middle ones; 0 for no values.
pub fn median(x: &[f64]) -> f64 {
    let mut a = x.to_vec();
    a.sort_by(|p, q| p.total_cmp(q));
    let n = a.len();
    if n == 0 {
        return 0.0;
    }
    if n % 2 == 1 { a[(n - 1) / 2] } else { 0.5 * (a[n / 2 - 1] + a[n / 2]) }
}

/// 10 log10(x), -100 for x <= 0.
pub fn db10(x: f64) -> f64 {
    if x > 0.0 { 10.0 * x.log10() } else { -100.0 }
}

/// |sin| of the phase error of each received symbol against its reference (0 where
/// |rx conj(ref)| <= [`TINY`]).
pub fn phase_metric(rx: &[Complex64], refs: &[Complex64]) -> Vec<f64> {
    rx.iter()
        .zip(refs)
        .map(|(r, p)| {
            let u = r * p.conj();
            let mag = u.norm();
            if mag > TINY { (u.im / mag).abs() } else { 0.0 }
        })
        .collect()
}

/// PSK (or OFDM: pass z[t] as rx and z[t-1] as ref) raw S/N, dB.
pub fn psk_raw(rx: &[Complex64], refs: &[Complex64], carriers: usize, sps: usize, bias: f64, family: Family) -> f64 {
    let m = median(&phase_metric(rx, refs));
    -2.0 * db10(m) - family_const(family) + db10(carriers as f64) + db10(64.0 / sps as f64) + bias
}

/// Per pilot symbol: power in the pilot tone's bin / mean power of the carrier's other tone
/// bins (0 when that mean is not above [`TINY`]).
pub fn fsk_ratios(bin_power: &[Vec<f64>], pilot_bins: &[usize], tone_bins: &[Vec<usize>]) -> Vec<f64> {
    bin_power
        .iter()
        .zip(pilot_bins)
        .zip(tone_bins)
        .map(|((p, &b), tb)| {
            let s: f64 = tb.iter().map(|&i| p[i]).sum();
            let noise = (s - p[b]) / (tb.len() - 1) as f64;
            if noise > TINY { p[b] / noise } else { 0.0 }
        })
        .collect()
}

/// FSK raw S/N from the pilot ratios.
pub fn fsk_raw(ratios: &[f64], carriers: usize, sps: usize) -> f64 {
    db10(median(ratios)) + db10(carriers as f64) + db10(64.0 / sps as f64) - family_const(Family::Fsk)
}

/// The level correction: what is compared with the level thresholds.
pub fn frame_snr(raw: f64, shift: f64) -> f64 {
    raw - (LEVEL_REF - shift)
}

/// (shift, bias) of one level record: its S/N shift and phase S/N bias.
pub fn level_snr_terms(rec: &LevelRecord) -> (f64, f64) {
    (rec.snr_shift_db as f64, rec.phase_snr_bias_db as f64)
}

/// The rate decision's S/N: the mean of the last two readings when the reading rose, the new
/// reading when it fell or held. One per link.
#[derive(Clone, Debug, Default)]
pub struct Smoother {
    pub prev: Option<f64>,
}

impl Smoother {
    pub fn new() -> Smoother {
        Smoother { prev: None }
    }
    pub fn reset(&mut self) {
        self.prev = None;
    }
    pub fn update(&mut self, snr: f64) -> f64 {
        let prev = self.prev.replace(snr);
        match prev {
            Some(p) if snr > p => 0.5 * (p + snr),
            _ => snr,
        }
    }
}

// --- the reading from a decoded frame's own pilots ------------------------------------------

/// The median of the magnitudes (the mean of the middle two for an even count).
fn median_magnitude(u: &[Complex64]) -> f64 {
    let mut a: Vec<f64> = u.iter().map(|z| z.norm()).collect();
    a.sort_by(|p, q| p.total_cmp(q));
    let n = a.len();
    if n % 2 == 1 { a[n / 2] } else { (a[n / 2 - 1] + a[n / 2]) / 2.0 }
}

/// Each part with NaN as 0 and an infinity as the largest finite value of its sign.
fn clamp_non_finite(z: Complex64) -> Complex64 {
    let f = |v: f64| if v.is_nan() { 0.0 } else if v == f64::INFINITY { f64::MAX } else if v == f64::NEG_INFINITY { f64::MIN } else { v };
    Complex64::new(f(z.re), f(z.im))
}

/// |sin phase error| of every pilot of a single-carrier PSK frame: the differential symbol at
/// each pilot-mask mark with the scrambling ratio taken out (sent as 1), each carrier's
/// values scaled by their median magnitude, the frame's common rotation removed. `bands[c]`
/// is carrier c's complex baseband at 12 kHz, `off` the sample of grid column 0 (before the
/// carrier's stagger).
pub fn psk_pilot_metric<B: AsRef<[Complex64]>>(bands: &[B], off: i64, p: &LevelParams, scr13: &[[Complex64; 13]]) -> Vec<f64> {
    let sps = p.sps() as i64;
    let delays = p.delays();
    let mut us: Vec<Vec<Complex64>> = Vec::new();
    for (c, z) in bands.iter().enumerate() {
        let z = z.as_ref();
        let cols: Vec<usize> = (1..p.width - 1).filter(|&col| p.mask(c, col)).collect();
        if cols.is_empty() {
            continue;
        }
        let mut u = Vec::new();
        for &col in &cols {
            let idx = col as i64 * sps + off + delays[c] as i64;
            if idx >= z.len() as i64 || idx - sps < 0 {
                continue;
            }
            let ratio = scr13[col][c].conj() / scr13[col - 1][c].conj();
            let v = z[idx as usize] * z[(idx - sps) as usize].conj() / ratio;
            u.push(clamp_non_finite(v));
        }
        let med = if u.is_empty() { 0.0 } else { median_magnitude(&u) };
        if med > 0.0 {
            for v in u.iter_mut() {
                *v /= med;
            }
        }
        us.push(u);
    }
    if us.is_empty() {
        return Vec::new();
    }
    let tot: Complex64 = us.iter().flatten().sum();
    let rot = if tot.norm() > 0.0 { Complex64::from_polar(1.0, -tot.arg()) } else { Complex64::new(1.0, 0.0) };
    let one = Complex64::new(1.0, 0.0);
    us.iter().flat_map(|u| u.iter().map(|&v| phase_metric(&[v * rot], &[one])[0]).collect::<Vec<_>>()).collect()
}

/// |sin phase error| at an OFDM frame's pilot-mask cells from the demodulator's recovered
/// points `est[carrier][column]` and their usability `ok` (differential levels: the cell over
/// the carrier's previous one with the scrambling out; QAM levels: against the comb's channel
/// estimate). Columns 2 .. W-1 whose mask mark (`mask[row][col + 1]`) is set.
pub fn ofdm_pilot_metric(est: &[Vec<Complex64>], ok: &[Vec<bool>], p: &LevelParams) -> Vec<f64> {
    let mut out = Vec::new();
    let one = Complex64::new(1.0, 0.0);
    for (k, &row) in p.rows.iter().enumerate() {
        let ncol = est[k].len();
        for c in 2..p.width {
            if p.mask(row, c + 1) && c < ncol && ok[k][c] {
                out.push(phase_metric(&[est[k][c]], &[one])[0]);
            }
        }
    }
    out
}

/// Per-symbol power spectrum of an FSK frame's symbols, `[symbol][bin]` (an `sps`-point
/// transform of the real samples from `start`).
pub fn fsk_powers(x: &[f64], start: usize, p: &LevelParams) -> Vec<Vec<f64>> {
    let n = p.sps();
    let fft = FftPlanner::<f64>::new().plan_fft_forward(n);
    (0..p.fsk_symbols())
        .map(|s| {
            let mut buf: Vec<Complex64> = x[start + s * n..start + (s + 1) * n].iter().map(|&v| Complex64::new(v, 0.0)).collect();
            fft.process(&mut buf);
            buf.iter().map(|z| z.norm_sqr()).collect()
        })
        .collect()
}

fn fsk_bin(p: &LevelParams, j: usize, v: i64) -> usize {
    ((p.hop[j] + p.spacing as i64 * v - p.base as i64).rem_euclid(p.span as i64) + p.base as i64) as usize
}

/// The pilot ratios of an FSK frame whose first preamble symbol is at `x[start]` (empty when
/// the frame does not fit): the pilot tone's power over the mean of the carrier's other tone
/// bins, the noise floored at 1e-6 of the tone.
pub fn fsk_pilot_ratios(x: &[f64], start: i64, p: &LevelParams) -> Vec<f64> {
    if start < 0 || start as usize + p.fsk_symbols() * p.sps() > x.len() {
        return Vec::new();
    }
    let power = fsk_powers(x, start as usize, p);
    let m = 1i64 << p.bits;
    let mut out = Vec::new();
    for j in 0..p.data_syms + p.fsk_pilots() {
        if p.pilot_flags[j] == 0 {
            continue;
        }
        let row = &power[p.pre + j];
        let b = fsk_bin(p, j, p.pilot_values[j]);
        let s: f64 = (0..m).map(|v| row[fsk_bin(p, j, v)]).sum();
        let noise = (s - row[b]) / (m - 1) as f64;
        out.push(if row[b] > 0.0 { row[b] / noise.max(row[b] * 1e-6) } else { 0.0 });
    }
    out
}

/// Grid points per FSK symbol at which a broadcast frame's windows are placed.
pub const FSK_GRID_DIV: usize = 8;
/// The top of a broadcast FSK frame's reading.
pub const FSK_GRID_CEIL: f64 = 31.0;

/// The reading of a broadcast FSK frame: the pilot ratios with the windows moved to the
/// grid point (every sps / 8 samples of the receive stream, offset `phase`) nearest the
/// frame's start; `origin` is the stream index of `x[0]`. Bounded at [`FSK_GRID_CEIL`].
pub fn fsk_grid_reading(x: &[f64], start: i64, p: &LevelParams, shift: f64, origin: i64, phase: i64) -> Option<f64> {
    let g = (p.sps() / FSK_GRID_DIV).max(1) as i64;
    let mut d = (phase - (origin + start)).rem_euclid(g);
    if d as f64 > g as f64 / 2.0 {
        d -= g;
    }
    let r = fsk_pilot_ratios(x, start + d, p);
    if r.is_empty() {
        return None;
    }
    let v = frame_snr(fsk_raw(&r, p.carriers.max(1), p.inner), shift);
    Some(-10.0 * (10f64.powf(-v / 10.0) + 10f64.powf(-FSK_GRID_CEIL / 10.0)).log10())
}

/// What the demodulator kept of a decoded frame, as the reading needs it.
pub enum FrameView<'a> {
    /// FSK: the real samples and the first preamble symbol's index.
    Fsk { x: &'a [f64], start: i64 },
    /// Single-carrier PSK: each carrier's baseband and grid column 0's sample.
    Psk { bands: &'a [Vec<Complex64>], off: i64 },
    /// OFDM: the recovered points per (carrier, column) and their usability.
    Ofdm { est: &'a [Vec<Complex64>], ok: &'a [Vec<bool>] },
}

/// The corrected S/N reading (before smoothing) of a decoded frame; None when its view
/// has no pilots to read.
pub fn frame_reading(view: &FrameView, p: &LevelParams, tables: &Tables, shift: f64, bias: f64) -> Option<f64> {
    let m = match view {
        FrameView::Fsk { x, start } => {
            let r = fsk_pilot_ratios(x, *start, p);
            if r.is_empty() {
                return None;
            }
            let raw = fsk_raw(&r, p.carriers.max(1), p.inner);
            return Some(frame_snr(raw, shift).min(fsk_clean(p.sps())));
        }
        FrameView::Psk { bands, off } => psk_pilot_metric(bands, *off, p, &tables.scr13),
        FrameView::Ofdm { est, ok } => ofdm_pilot_metric(est, ok, p),
    };
    if m.is_empty() {
        return None;
    }
    let fam = if matches!(view, FrameView::Psk { .. }) { Family::Psk } else { Family::Ofdm };
    let raw = -2.0 * db10(median(&m).hypot(phase_floor())) - family_const(fam) + db10(p.carriers as f64) + db10(64.0 / p.inner as f64) + bias;
    Some(frame_snr(raw, shift))
}

// --- the reading from a control burst ----------------------------------------------------------

/// Symbols per family, one sync symbol included.
pub const CTL_SYMBOLS: [usize; 3] = [32, 16, 8];
/// Tones per symbol.
pub const CTL_TONES: [usize; 3] = [1, 1, 2];
/// Tone slots that must be the strongest of their candidates for an offset to count.
pub const CTL_HITS: [usize; 3] = [19, 13, 12];
/// reading = raw - (LEVEL_REF - CTL_LEVEL[f]).
pub const CTL_LEVEL: [f64; 3] = [3.0, 3.0, 6.0];
pub const CTL_CONST: f64 = 13.8;
/// Tone positions in a tone's window.
pub const CTL_SPAN: usize = 13;
/// Of which every second is a candidate tone.
pub const CTL_CHOICES: usize = 7;
pub const CTL_NOISE_DIV: f64 = 6.0;
/// A control symbol at 48 kHz.
pub const CTL_SYM48: usize = 2048;
/// Zero padding: fine bins per tone step.
pub const CTL_PAD: usize = 4;
/// The symbol windows' default misalignment, 48 kHz samples.
pub const CTL_LAG: i64 = 64;

fn class_first(cls: u8) -> i64 {
    match cls {
        1 => 50,
        2 => 29,
        _ => 22,
    }
}

fn msg_class(msg: u8, mode: u8) -> u8 {
    if (15..=18).contains(&msg) || (26..=30).contains(&msg) || (36..=40).contains(&msg) {
        2
    } else if (22..=25).contains(&msg) || (31..=35).contains(&msg) || [47, 48, 58].contains(&msg) {
        1
    } else if (41..=44).contains(&msg) {
        3
    } else {
        mode
    }
}

/// The tone class (1-3) of a burst by its link name in mode `bw`; None for a prefixed
/// response naming a lower level or an unknown bandwidth.
pub fn control_class(name: &Name, bw: u32) -> Option<u8> {
    let (mode, req, resp) = match bw {
        500 => (1u8, 31u8, 25u8),
        2300 => (2, 26, 18),
        2750 => (3, 36, 44),
        _ => return None,
    };
    let msg = match *name {
        Name::Request => req,
        Name::Response => resp,
        Name::ResponseL(_) => return None,
        Name::Burst { fam, msg, .. } => {
            // the link book names the mode's request / response 26 / 18 (and the reverse)
            let swap = match fam {
                0 => Some((26u8, req)),
                1 => Some((18u8, resp)),
                _ => None,
            };
            match swap {
                Some((a, b)) if msg == a || msg == b => {
                    if msg == a { b } else { a }
                }
                _ => msg,
            }
        }
    };
    Some(msg_class(msg, mode))
}

/// The first tone of `tone`'s 13-tone window; `d` the symbol's number counting the family's
/// single sync symbol as 1.
pub fn tone_base(tone: u16, cls: u8, d: usize) -> i64 {
    let par = if d % 2 == 0 && cls != 1 { 1 } else { 0 };
    tone as i64 - (tone as i64 - class_first(cls) - par).rem_euclid(14)
}

/// Power per fine bin of `n_sym` consecutive control symbols from `start`: `[n_sym][bins]`
/// (zero-padded four times; samples outside `x` are zero).
pub fn control_powers(x: &[f64], start: i64, n_sym: usize, rate: usize) -> Vec<Vec<f64>> {
    let n = CTL_SYM48 * rate / 48000;
    let nfft = CTL_PAD * n;
    let fft = FftPlanner::<f64>::new().plan_fft_forward(nfft);
    (0..n_sym)
        .map(|i| {
            let a = start + (i * n) as i64;
            let mut buf = vec![Complex64::new(0.0, 0.0); nfft];
            for k in 0..n {
                let q = a + k as i64;
                if q >= 0 && (q as usize) < x.len() {
                    buf[k] = Complex64::new(x[q as usize], 0.0);
                }
            }
            fft.process(&mut buf);
            buf[..nfft / 2 + 1].iter().map(|z| z.norm_sqr()).collect()
        })
        .collect()
}

/// (tone, window base) per data symbol and tone slot: two `[n_data][tones]` arrays.
pub fn control_slots<S: AsRef<[u16]>>(tones: &[S], family: usize, cls: u8) -> (Vec<Vec<i64>>, Vec<Vec<i64>>) {
    let nd = CTL_SYMBOLS[family] - 1;
    let data = &tones[tones.len() - nd..];
    let nt = CTL_TONES[family];
    let mut t = vec![vec![0i64; nt]; nd];
    let mut b = vec![vec![0i64; nt]; nd];
    for (i, sym) in data.iter().enumerate() {
        for (c, &k) in sym.as_ref().iter().take(nt).enumerate() {
            t[i][c] = k as i64;
            b[i][c] = tone_base(k, cls, i + 2);
        }
    }
    (t, b)
}

/// The fine-bin offset the reading is taken at: among o0 - 1, o0, o0 + 1, the largest sum of
/// the tones' powers among the offsets at which enough tone slots are the strongest of their
/// candidates (ties to the later); 0 when none qualifies.
pub fn control_offset(pw: &[Vec<f64>], t: &[Vec<i64>], b: &[Vec<i64>], family: usize, o0: i64) -> i64 {
    let (mut best, mut best_o) = (0.0f64, 0i64);
    for o in [o0 - 1, o0, o0 + 1] {
        let Some((hits, total)) = control_hits_at(pw, t, b, o) else { continue };
        if hits >= CTL_HITS[family] && total >= best {
            best = total;
            best_o = o;
        }
    }
    best_o
}

/// At fine-bin offset `o`: (tone slots whose tone is the strongest of its candidates, the sum
/// of the tones' powers); None when a window falls outside the spectrum.
pub fn control_hits_at(pw: &[Vec<f64>], t: &[Vec<i64>], b: &[Vec<i64>], o: i64) -> Option<(usize, f64)> {
    let nb = pw[0].len() as i64;
    let pad = CTL_PAD as i64;
    let min_sig = t.iter().flatten().map(|&k| pad * k + o).min().unwrap();
    let max_top = b.iter().flatten().map(|&k| pad * (k + CTL_SPAN as i64 - 1) + o).max().unwrap();
    if min_sig < 0 || max_top >= nb {
        return None;
    }
    let mut hits = 0;
    let mut total = 0.0;
    for (i, (ti, bi)) in t.iter().zip(b).enumerate() {
        for (&k, &bb) in ti.iter().zip(bi) {
            let sig = pw[i][(pad * k + o) as usize];
            let mut top = f64::NEG_INFINITY;
            for j in 0..CTL_CHOICES as i64 {
                top = top.max(pw[i][(pad * (bb + 2 * j) + o) as usize]);
            }
            if top > 0.0 && top == sig {
                hits += 1;
            }
            total += sig;
        }
    }
    Some((hits, total))
}

/// sig / noise per data symbol and tone slot, flattened (0 where the noise is not above 0).
pub fn control_ratios(pw: &[Vec<f64>], t: &[Vec<i64>], b: &[Vec<i64>], o: i64) -> Vec<f64> {
    let nb = pw[0].len() as i64;
    let pad = CTL_PAD as i64;
    let at = |i: usize, q: i64| pw[i][q.clamp(0, nb - 1) as usize];
    let mut out = Vec::new();
    for (i, (ti, bi)) in t.iter().zip(b).enumerate() {
        for (&k, &bb) in ti.iter().zip(bi) {
            let sig = at(i, pad * k + o);
            let mut span = 0.0;
            for q in 0..CTL_SPAN as i64 {
                span += at(i, pad * (bb + q) + o);
            }
            let noise = (span - sig) / CTL_NOISE_DIV;
            out.push(if noise > 0.0 { sig / noise } else { 0.0 });
        }
    }
    out
}

/// The reading (before [`ControlSmoother`]) of the control burst whose first sample (sync
/// included) is `x[start]` at `rate`; `tones` its tone sequence, `family` 0-2, `cls` its tone
/// class ([`control_class`]); `offset_hz` a known frequency offset; `lag` the symbol windows'
/// misalignment in samples at `rate` (None: [`CTL_LAG`] at 48 kHz, scaled).
#[allow(clippy::too_many_arguments)]
pub fn control_reading<S: AsRef<[u16]>>(x: &[f64], start: i64, tones: &[S], family: usize, cls: u8, offset_hz: f64, lag: Option<i64>, rate: usize) -> f64 {
    control_reading_missed(x, start, tones, family, cls, offset_hz, lag, rate).0
}

/// [`control_reading`] and the burst's missed tone slots: the family's slots
/// ([`ctl_slots`]) less those whose tone is the strongest of its candidates at the offset the
/// reading is taken at.
#[allow(clippy::too_many_arguments)]
pub fn control_reading_missed<S: AsRef<[u16]>>(x: &[f64], start: i64, tones: &[S], family: usize, cls: u8, offset_hz: f64, lag: Option<i64>, rate: usize) -> (f64, usize) {
    let nd = CTL_SYMBOLS[family] - 1;
    let n = CTL_SYM48 * rate / 48000;
    let lag = lag.unwrap_or(CTL_LAG * rate as i64 / 48000);
    let first = start + ((tones.len() - nd) * n) as i64 + lag;
    let pw = control_powers(x, first, nd, rate);
    let (t, b) = control_slots(tones, family, cls);
    let fine_hz = rate as f64 / (CTL_PAD * n) as f64;
    let o = control_offset(&pw, &t, &b, family, (offset_hz / fine_hz).round_ties_even() as i64);
    let m = median(&control_ratios(&pw, &t, &b, o));
    let raw = db10(m) + db10(CTL_TONES[family] as f64) + db10(64.0 / 128.0) - CTL_CONST;
    let hits = control_hits_at(&pw, &t, &b, o).map_or(0, |h| h.0);
    (raw - (LEVEL_REF - CTL_LEVEL[family]), ctl_slots(family).saturating_sub(hits))
}

/// Fine bins either side of 0 [`control_offset_hz`] searches (±140.6 Hz at 48 kHz).
pub const CTL_SEARCH: i64 = 24;

/// The frequency offset (Hz) of the control burst whose first sample (sync included) is
/// `x[start]`: among the fine-bin offsets within ±[`CTL_SEARCH`] at which at least
/// [`CTL_HITS`] tone slots are the strongest of their candidates, the one with the largest sum
/// of the tones' powers (ties to the one nearer 0), placed between fine bins by a parabola
/// through the logarithms of that sum at it and its two neighbours; None when none qualifies.
/// The symbol windows are taken [`CTL_LAG`] late.
pub fn control_offset_hz<S: AsRef<[u16]>>(x: &[f64], start: i64, tones: &[S], family: usize, cls: u8, rate: usize) -> Option<f64> {
    let nd = CTL_SYMBOLS[family] - 1;
    let n = CTL_SYM48 * rate / 48000;
    let first = start + ((tones.len() - nd) * n) as i64 + CTL_LAG * rate as i64 / 48000;
    let pw = control_powers(x, first, nd, rate);
    let (t, b) = control_slots(tones, family, cls);
    let mut best: Option<(f64, i64)> = None;
    let mut order: Vec<i64> = (-CTL_SEARCH..=CTL_SEARCH).collect();
    order.sort_by_key(|o| o.abs());
    for o in order {
        let Some((hits, total)) = control_hits_at(&pw, &t, &b, o) else { continue };
        if hits >= CTL_HITS[family] && best.is_none_or(|(v, _)| total > v) {
            best = Some((total, o));
        }
    }
    let (v0, o) = best?;
    let side = |q: i64| control_hits_at(&pw, &t, &b, q).map(|h| h.1);
    let frac = match (side(o - 1), side(o + 1)) {
        (Some(a), Some(c)) if a > 0.0 && c > 0.0 && v0 > 0.0 => {
            let (a, b0, c) = (a.ln(), v0.ln(), c.ln());
            let d = a - 2.0 * b0 + c;
            if d < 0.0 { (0.5 * (a - c) / d).clamp(-0.5, 0.5) } else { 0.0 }
        }
        _ => 0.0,
    };
    let fine_hz = rate as f64 / (CTL_PAD * n) as f64;
    Some((o as f64 + frac) * fine_hz)
}

/// `x` moved `df` Hz down in frequency (the real part of its analytic signal mixed by
/// `exp(-2 pi i df n / rate)`).
pub fn shift_down(x: &[f64], df: f64, rate: usize) -> Vec<f64> {
    let z = vara_dsp::demod::analytic(x);
    z.iter().enumerate().map(|(n, &c)| (c * vara_dsp::numeric::mixer(df, n as f64, rate as f64)).re).collect()
}

/// A control burst's tone slots after its sync symbol: (symbols - 1) x tones per symbol.
pub fn ctl_slots(family: usize) -> usize {
    (CTL_SYMBOLS[family] - 1) * CTL_TONES[family]
}

/// The fewest hit tone slots (codeword tone the strongest of its candidates) a control burst
/// of each family needs to be named.
pub const CTL_MIN_HITS: [usize; 3] = [19, 13, 12];

/// The most missed tone slots a named control burst of `family` may have: 12, 2, 2.
pub fn ctl_max_missed(family: usize) -> usize {
    ctl_slots(family).saturating_sub(CTL_MIN_HITS[family])
}

/// The control-burst S/N the level expectation uses: the lower of the newest reading and the
/// one before it. `reset()` at each link's end; a station that has finished no link yet
/// starts from `prev = Some(0.0)`.
#[derive(Clone, Debug, Default)]
pub struct ControlSmoother {
    pub prev: Option<f64>,
    pub value: Option<f64>,
}

impl ControlSmoother {
    pub fn new(prev: Option<f64>) -> ControlSmoother {
        ControlSmoother { prev, value: None }
    }
    pub fn reset(&mut self) {
        self.prev = None;
    }
    pub fn update(&mut self, reading: f64) -> f64 {
        let prev = self.prev.replace(reading);
        let v = match prev {
            Some(p) if reading >= p => p,
            _ => reading,
        };
        self.value = Some(v);
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn medians() {
        assert_eq!(median(&[]), 0.0);
        assert_eq!(median(&[3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(&[4.0, 1.0, 2.0, 3.0]), 2.5);
    }

    #[test]
    fn smoothers() {
        let mut s = Smoother::new();
        assert_eq!(s.update(10.0), 10.0);
        assert_eq!(s.update(14.0), 12.0);
        assert_eq!(s.update(8.0), 8.0);
        let mut c = ControlSmoother::new(Some(0.0));
        assert_eq!(c.update(5.0), 0.0);
        assert_eq!(c.update(3.0), 3.0);
        assert_eq!(c.update(4.0), 3.0);
    }

    #[test]
    fn missed_limits() {
        assert_eq!([ctl_slots(0), ctl_slots(1), ctl_slots(2)], [31, 15, 14]);
        assert_eq!([ctl_max_missed(0), ctl_max_missed(1), ctl_max_missed(2)], [12, 2, 2]);
    }
}
