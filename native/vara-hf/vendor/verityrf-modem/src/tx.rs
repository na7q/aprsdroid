//! Transmitter: control bursts and data frames (FSK, single-carrier PSK, OFDM) as soundcard
//! audio.
//!
//! * **Control bursts** are one tone per symbol (families 0-1) or two (family 2), each symbol
//!   512 samples at 12 kHz (2048 at 48 kHz). A tone is FFT bin `k` of that symbol length, a
//!   whole number of cycles per symbol: every symbol is `A * sin(2 pi k n / N)` from n = 0,
//!   constant amplitude, no ramp. Two tones share the amplitude.
//! * **FSK frames** are the same construction at the level's symbol length: preamble, then the
//!   data region with pilots interleaved, a tone per symbol from the hopped grid.
//! * **PSK frames**: each carrier's symbols one per `sps` samples at 12 kHz, delayed by the
//!   carrier's stagger, shaped by a windowed-sinc pulse, put on the carrier, summed; brought to
//!   the output rate by a polyphase 4x interpolator (a Kaiser-windowed FIR, beta 5, 81 taps).
//! * **OFDM frames**: each slot the 256-point inverse transform of its cells on the level's
//!   rows with a 32-sample cyclic prefix, scaled to a fixed RMS per mode, then interpolated
//!   the same way.
//!
//! [`AMP`] is the peak of a control burst (0.3806 of full scale); every family's level is
//! scaled by `amp / AMP`.

use num_complex::Complex64;
use std::f64::consts::PI;
use vara_dsp::fec::{self, Trellis};
use vara_dsp::numeric::{bessel_i0, sinc};
use vara_dsp::tables::{Family, LevelParams, Tables};

use crate::link::PreambleStream;

/// The output rate.
pub const RATE: usize = 48000;
/// The control-burst peak, of full scale.
pub const AMP: f64 = 0.3806;
/// A control symbol, samples at 12 kHz.
pub const CONTROL_SPS: usize = 512;

/// One block of `sps12 * rate / 12000` samples per symbol; each symbol a set of FFT bins (at
/// that symbol length) sounding together, sharing the amplitude.
pub fn sine_symbols<S: AsRef<[u16]>>(symbols: &[S], sps12: usize, rate: usize, amp: f64) -> Vec<f64> {
    let n_sym = sps12 * rate / 12000;
    let mut out = vec![0.0; symbols.len() * n_sym];
    let mut cache: std::collections::HashMap<Vec<u16>, Vec<f64>> = std::collections::HashMap::new();
    for (i, tones) in symbols.iter().enumerate() {
        let tones = tones.as_ref();
        let block = cache.entry(tones.to_vec()).or_insert_with(|| {
            (0..n_sym)
                .map(|n| {
                    let mut s = 0.0;
                    for &k in tones {
                        s += (2.0 * PI * k as f64 * n as f64 / n_sym as f64).sin();
                    }
                    amp * s / tones.len() as f64
                })
                .collect()
        });
        out[i * n_sym..(i + 1) * n_sym].copy_from_slice(block);
    }
    out
}

/// A control burst from its tone sequence (sync included): one entry per symbol, one tone or
/// two.
pub fn control_audio<S: AsRef<[u16]>>(tones: &[S], rate: usize, amp: f64) -> Vec<f64> {
    sine_symbols(tones, CONTROL_SPS, rate, amp)
}

// --- data frames -----------------------------------------------------------------------------

/// `body` (everything before the CRC) padded with zeros to the frame's `k / 8` bytes, the
/// CRC-16/GENIBUS appended big-endian. Errors when the body does not fit.
pub fn frame_bytes(body: &[u8], p: &LevelParams) -> Result<Vec<u8>, String> {
    let size = p.k / 8;
    if body.len() + 2 > size {
        return Err(format!("{} bytes do not fit L{} ({} before the CRC)", body.len(), p.level, size as i64 - 2));
    }
    let mut v = body.to_vec();
    v.resize(size - 2, 0);
    Ok(with_crc(&v))
}

/// The bytes with their CRC-16/GENIBUS appended big-endian.
pub fn with_crc(frame_wo_crc: &[u8]) -> Vec<u8> {
    let mut v = frame_wo_crc.to_vec();
    v.extend_from_slice(&fec::crc16_genibus(frame_wo_crc).to_be_bytes());
    v
}

/// Frame bytes (CRC included) to the level's `n` transmit bits: whitened, turbo-encoded,
/// bit-interleaved.
pub fn tx_bits(frame: &[u8], p: &LevelParams, t: &Tables) -> Vec<i8> {
    let b = fec::bytes_to_bits(frame);
    let mut w = vec![0i8; p.k];
    for i in 0..b.len().min(p.k) {
        w[i] = b[i];
    }
    for i in 0..p.k {
        w[i] ^= t.prbs[i];
    }
    let tr = Trellis::new(t.trellis, p.code_sel).expect("trellis");
    let c = fec::encode_codeword(&w, p, &tr);
    p.bit_il.iter().map(|&i| c[i]).collect()
}

fn fsk_tone(p: &LevelParams, hop: i64, v: i64) -> u16 {
    ((hop + p.spacing as i64 * v - p.base as i64).rem_euclid(p.span as i64) + p.base as i64) as u16
}

/// Every FFT bin of an FSK frame: the preamble (one value per symbol, through the hop one
/// place on), then the data region with its pilots.
pub fn fsk_tones(frame: &[u8], p: &LevelParams, t: &Tables, preamble_v: &[u32]) -> Result<Vec<u16>, String> {
    if p.family != Family::Fsk {
        return Err(format!("L{} is not FSK", p.level));
    }
    if preamble_v.len() != p.pre {
        return Err(format!("L{} needs {} preamble values", p.level, p.pre));
    }
    let mut out: Vec<u16> = preamble_v.iter().enumerate().map(|(i, &v)| fsk_tone(p, p.hop[i + 1], v as i64)).collect();
    let bits = tx_bits(frame, p, t);
    let mut q = 0;
    for j in 0..p.data_syms + p.fsk_pilots() {
        let v = if p.pilot_flags[j] != 0 {
            p.pilot_values[j]
        } else {
            let mut u = 0usize;
            for &b in &bits[q..q + p.bits] {
                u = 2 * u + b as usize;
            }
            q += p.bits;
            t.symbol_map[u][p.bits - 2] as i64
        };
        out.push(fsk_tone(p, p.hop[j], v));
    }
    assert_eq!(q, p.n);
    Ok(out)
}

/// An FSK frame as audio at `rate`.
pub fn fsk_audio(frame: &[u8], p: &LevelParams, t: &Tables, preamble_v: &[u32], rate: usize, amp: f64) -> Result<Vec<f64>, String> {
    let tones = fsk_tones(frame, p, t, preamble_v)?;
    let syms: Vec<[u16; 1]> = tones.iter().map(|&k| [k]).collect();
    Ok(sine_symbols(&syms, p.sps(), rate, amp))
}

/// LCG draws one frame of level `p` takes from the preamble stream: FSK P, PSK
/// (P + 1) x carriers, OFDM P x rows.
pub fn preamble_draws(p: &LevelParams) -> usize {
    match p.family {
        Family::Fsk => p.pre,
        Family::Psk => (p.pre + 1) * p.carriers,
        Family::Ofdm => p.pre * p.rows.len(),
    }
}

/// A data frame of any level, its preamble drawn from `stream` (advanced by the frame's
/// draws). Returns (audio, values drawn).
///
/// `bad_preamble`: the draws are consumed (the stream stays in step) but every value sent is
/// moved by half the alphabet. `frame2`: a pair's second frame, sent straight after the first
/// with no preamble of its own. PSK: its grid column 0 is drawn after the first frame's
/// draws. FSK: two preambles are drawn and the second is sent. OFDM: three are drawn and the
/// middle one is sent.
pub fn frame_audio(
    frame: &[u8],
    p: &LevelParams,
    t: &Tables,
    stream: &mut PreambleStream,
    rate: usize,
    amp: f64,
    bad_preamble: bool,
    frame2: Option<&[u8]>,
) -> Result<(Vec<f64>, Vec<u32>), String> {
    let n = preamble_draws(p);
    let mut all = stream.draw(n, p.bits as u32);
    let sets = match (p.family, frame2.is_some()) {
        (Family::Fsk, true) => 2,
        (Family::Ofdm, true) => 3,
        _ => 1,
    };
    for _ in 1..sets {
        all.extend(stream.draw(n, p.bits as u32));
    }
    // the second of two sets (FSK), the middle of three (OFDM)
    let used = if sets == 1 { 0 } else { 1 };
    let mut pv = all[used * n..(used + 1) * n].to_vec();
    if bad_preamble {
        let m = 1u32 << p.bits;
        pv = pv.iter().map(|&v| (v + m / 2) % m).collect();
        all[used * n..(used + 1) * n].copy_from_slice(&pv);
    }
    match p.family {
        Family::Fsk => {
            let mut tones = fsk_tones(frame, p, t, &pv)?;
            if let Some(f2) = frame2 {
                tones.extend_from_slice(&fsk_tones(f2, p, t, &pv)?[p.pre..]);
            }
            let syms: Vec<[u16; 1]> = tones.iter().map(|&k| [k]).collect();
            Ok((sine_symbols(&syms, p.sps(), rate, amp), all))
        }
        Family::Psk => {
            if let Some(f2) = frame2 {
                let pv2 = stream.draw(p.carriers, p.bits as u32);
                let a = psk_audio(frame, p, t, &pv, rate, amp, Some((f2, &pv2)));
                all.extend(pv2);
                Ok((a, all))
            } else {
                Ok((psk_audio(frame, p, t, &pv, rate, amp, None), all))
            }
        }
        Family::Ofdm => {
            let mut cells = ofdm_cells(frame, p, t, &pv);
            if let Some(f2) = frame2 {
                let c2 = ofdm_cells(f2, p, t, &pv);
                for (row, r2) in cells.iter_mut().zip(c2) {
                    row.extend_from_slice(&r2[p.pre..]);
                }
            }
            Ok((ofdm_synth(&cells, p, rate, amp, false, 0), all))
        }
    }
}

// --- single-carrier PSK -----------------------------------------------------------------------

/// The frame's transmit bits grouped `bits` at a time, MSB first: constellation indices.
pub fn tx_symbol_indices(frame: &[u8], p: &LevelParams, t: &Tables) -> Vec<usize> {
    let bits = tx_bits(frame, p, t);
    let n = bits.len() / p.bits;
    (0..n)
        .map(|i| bits[i * p.bits..(i + 1) * p.bits].iter().fold(0usize, |u, &b| 2 * u + b as usize))
        .collect()
}

/// Every symbol of a single-carrier PSK frame as sent, `[carrier][slot]`, P + W - 1 slots
/// (P = 0 for a pair's second frame, `preamble` false):
///
/// * the frame's draws: the first C are grid column 0 (one per carrier), then the P preamble
///   columns, all carriers of one column before the next;
/// * preamble slot k: point(draw) x conj(scr[k][c]);
/// * grid column 0: point(draw); then column by column `grid = grid_prev x point`, the point
///   being the carrier's next data symbol or 1 at a pilot-mask mark; each sent as
///   grid x conj(scr[col][c]); columns 0 .. W-2 are sent.
pub fn psk_symbols(frame: &[u8], p: &LevelParams, t: &Tables, draws: &[u32], preamble: bool) -> Vec<Vec<Complex64>> {
    let (c_n, w, d) = (p.carriers, p.width, p.per_carrier());
    let pp = if preamble { p.pre } else { 0 };
    let pts = &p.points;
    let u = tx_symbol_indices(frame, p, t);
    let scr = &t.scr13;
    let mut out = vec![vec![Complex64::new(0.0, 0.0); pp + w - 1]; c_n];
    for c in 0..c_n {
        for k in 0..pp {
            out[c][k] = pts[draws[c_n + k * c_n + c] as usize] * scr[k][c].conj();
        }
        let mut g = pts[draws[c] as usize];
        out[c][pp] = g * scr[0][c].conj();
        let data = &u[c * d..(c + 1) * d];
        let mut i = 0;
        for col in 1..w - 1 {
            if p.mask(c, col) {
                g = g * Complex64::new(1.0, 0.0);
            } else {
                g = g * pts[data[i]];
                i += 1;
            }
            out[c][pp + col] = g * scr[col][c].conj();
        }
        assert_eq!(i, d);
    }
    out
}

/// PSK transmit pulses: (mode, level) -> (Hann window length at 12 kHz, sinc cutoff Hz, peak
/// scale).
pub const PSK_PULSE: [(&str, usize, (usize, f64, f64)); 15] = [
    ("2300", 5, (144, 58.0, 0.1345)),
    ("2300", 6, (144, 58.0, 0.1068)),
    ("2300", 7, (368, 60.0, 0.0597)),
    ("2300", 8, (384, 60.0, 0.0509)),
    ("2300", 9, (384, 62.0, 0.0447)),
    ("500", 4, (144, 56.0, 0.192)),
    ("500", 5, (144, 56.0, 0.192)),
    ("500", 6, (408, 62.0, 0.0955)),
    ("500", 14, (144, 56.0, 0.192)),
    ("2750", 5, (144, 58.0, 0.134)),
    ("2750", 6, (144, 58.0, 0.104)),
    ("2750", 7, (408, 62.0, 0.0602)),
    ("2750", 8, (408, 62.0, 0.0506)),
    ("2750", 9, (368, 61.0, 0.0453)),
    ("2750", 10, (360, 60.0, 0.0391)),
];

/// The total peak scale a level without a table entry splits over its carriers.
pub const PSK_PULSE_SCALE_SUM: f64 = 0.42;

fn pulse_of(mode: &str, level: usize) -> Option<(usize, f64, f64)> {
    PSK_PULSE.iter().find(|e| e.0 == mode && e.1 == level).map(|e| e.2)
}

/// (Hann window length at 12 kHz, sinc cutoff Hz, peak scale) of the level's pulse: the
/// table's entry, else the 2300 Hz level with as many carriers, else (384, 60, [`PSK_PULSE_SCALE_SUM`] / C).
pub fn psk_pulse_params(p: &LevelParams) -> (usize, f64, f64) {
    if let Some(v) = pulse_of(p.mode_name(), p.level) {
        return v;
    }
    let by_carriers = match p.carriers {
        3 => Some(5),
        4 => Some(6),
        6 => Some(7),
        8 => Some(8),
        10 => Some(9),
        _ => None,
    };
    if let Some(l) = by_carriers {
        return pulse_of("2300", l).unwrap();
    }
    (384, 60.0, PSK_PULSE_SCALE_SUM / p.carriers as f64)
}

/// The level's pulse at 12 kHz, odd length, centred: `2 scale sinc(2 fc u / 12000) hann(u)`.
pub fn psk_pulse(p: &LevelParams) -> Vec<f64> {
    let (window, cutoff, scale) = psk_pulse_params(p);
    let h = (window / 2) as i64;
    (-h..=h)
        .map(|u| {
            let w = 0.5 * (1.0 + (2.0 * PI * u as f64 / window as f64).cos());
            2.0 * scale * sinc(2.0 * cutoff * u as f64 / 12000.0) * w
        })
        .collect()
}

/// A single-carrier PSK frame as audio (see the module notes); `second`: a pair's second
/// frame and its C draws, its symbols straight after the first frame's.
pub fn psk_audio(frame: &[u8], p: &LevelParams, t: &Tables, draws: &[u32], rate: usize, amp: f64, second: Option<(&[u8], &[u32])>) -> Vec<f64> {
    let mut s = psk_symbols(frame, p, t, draws, true);
    if let Some((f2, d2)) = second {
        let s2 = psk_symbols(f2, p, t, d2, false);
        for (a, b) in s.iter_mut().zip(s2) {
            a.extend(b);
        }
    }
    let h = psk_pulse(p);
    let half = h.len() / 2;
    let n = s[0].len();
    let delays = p.delays();
    let sps = p.sps();
    let l = n * sps + delays.iter().max().copied().unwrap_or(0) + 2 * half;
    let mut y = vec![0.0; l];
    let mut bb = vec![Complex64::new(0.0, 0.0); l];
    for (c, sc) in s.iter().enumerate() {
        bb.iter_mut().for_each(|v| *v = Complex64::new(0.0, 0.0));
        // the impulse train convolved with the pulse, centred and kept to the train's length: the
        // symbol at q adds s * h[i + half - q] at every i where that index is in the pulse
        for (j, &sym) in sc.iter().enumerate() {
            let q = half + delays[c] + j * sps;
            let lo = q.saturating_sub(half);
            let hi = (q + half).min(l - 1);
            for i in lo..=hi {
                bb[i] += sym * h[i + half - q];
            }
        }
        let w = 2.0 * PI * p.freqs[c];
        for (tt, v) in y.iter_mut().enumerate() {
            let ph = w * tt as f64 / 12000.0;
            *v += bb[tt].re * ph.cos() - bb[tt].im * ph.sin();
        }
    }
    let g = amp / AMP;
    y.iter_mut().for_each(|v| *v *= g);
    if rate != 12000 { resample_up(&y, rate / 12000) } else { y }
}

// --- polyphase interpolation ------------------------------------------------------------------

/// The interpolation filter for factor `up`: 20 up + 1 taps, a Kaiser-windowed (beta 5)
/// sinc with cutoff 1/up of Nyquist, unit DC gain, times `up`.
pub fn interp_filter(up: usize) -> Vec<f64> {
    let half = 10 * up;
    let m = 2 * half + 1;
    let alpha = 0.5 * (m - 1) as f64;
    let fc = 1.0 / up as f64;
    let beta = 5.0;
    let i0b = bessel_i0(beta);
    let mut h: Vec<f64> = (0..m)
        .map(|i| {
            let x = i as f64 - alpha;
            let r = (i as f64 - alpha) / alpha;
            let win = bessel_i0(beta * (1.0 - r * r).sqrt()) / i0b;
            fc * sinc(fc * x) * win
        })
        .collect();
    let s: f64 = h.iter().sum();
    for v in h.iter_mut() {
        *v /= s;
        *v *= up as f64;
    }
    h
}

/// `y` interpolated by the integer factor `up` (zero insertion, then the [`interp_filter`],
/// output aligned on the input): `up * len` samples.
pub fn resample_up(y: &[f64], up: usize) -> Vec<f64> {
    if up == 1 {
        return y.to_vec();
    }
    let h = interp_filter(up);
    let half = (h.len() - 1) / 2;
    let n_out = y.len() * up;
    let mut out = vec![0.0; n_out];
    for (m, o) in out.iter_mut().enumerate() {
        // out[m] = sum_k h[k] xu[half + m - k], xu[j] = y[j / up] where j % up == 0
        let top = half + m;
        let k0 = top % up;
        let mut acc = 0.0;
        let mut k = k0;
        while k < h.len() {
            if k <= top {
                let j = (top - k) / up;
                if j < y.len() {
                    acc += h[k] * y[j];
                }
            }
            k += up;
        }
        *o = acc;
    }
    out
}

// --- OFDM ----------------------------------------------------------------------------------------

/// The RMS of a 500 Hz OFDM frame at peak [`AMP`], of full scale.
pub const OFDM_RMS_500: f64 = 0.157;
/// The RMS of a 2300 or 2750 Hz OFDM frame at peak [`AMP`], of full scale.
pub const OFDM_RMS: f64 = 0.141;

/// The RMS of an OFDM frame at peak [`AMP`], per mode.
pub fn ofdm_rms(mode: &str) -> f64 {
    if mode == "500" { OFDM_RMS_500 } else { OFDM_RMS }
}

/// Every cell of an OFDM frame as sent, `[carrier][slot]`, P + W - 1 slots: the P preamble
/// columns, then grid columns 1 .. W-1.
///
/// * preamble: point(draw), the draws carrier by carrier (P per carrier), no scrambling;
/// * PSK levels (bits < 4): column 1 is 1, then `D = D_prev x point` along the carrier, the
///   point being the next data symbol or 1 at a mark; the cell is D x scr[col];
/// * QAM levels: data cells point x scr[col]; the comb and the marks carry 1 x scr[col].
pub fn ofdm_cells(frame: &[u8], p: &LevelParams, t: &Tables, draws: &[u32]) -> Vec<Vec<Complex64>> {
    let (pp, w, d) = (p.pre, p.width, p.per_carrier());
    let pts = &p.points;
    let u = tx_symbol_indices(frame, p, t);
    let scr = t.ofdm_scrambling(p);
    let nan0 = |z: Complex64| if z.re.is_nan() || z.im.is_nan() { Complex64::new(0.0, 0.0) } else { z };
    let one = Complex64::new(1.0, 0.0);
    let mut out = vec![vec![Complex64::new(0.0, 0.0); pp + w - 1]; p.rows.len()];
    for k in 0..p.rows.len() {
        for j in 0..pp {
            out[k][j] = pts[draws[k * pp + j] as usize];
        }
        let data = &u[k * d..(k + 1) * d];
        let mut val = vec![one; w];
        for (i, &col) in p.data_columns(k).iter().enumerate() {
            val[col] = pts[data[i]];
        }
        if p.bits < 4 {
            let mut acc = one;
            for col in 1..w {
                // the running product from column 1 on (column 1 itself is 1)
                acc = if col == 1 { val[1] } else { acc * val[col] };
                out[k][pp + col - 1] = acc * nan0(scr[k][col]);
            }
        } else {
            for col in 1..w {
                out[k][pp + col - 1] = val[col] * nan0(scr[k][col]);
            }
        }
    }
    out
}

/// An OFDM frame as audio: each slot the 256-point inverse transform of its cells, extended to
/// the 288-sample period by a cyclic prefix (`suffix` false) or suffix, scaled to the mode's
/// RMS times `amp / AMP`, brought to `rate`. `shift` moves the transform's time origin.
#[allow(clippy::too_many_arguments)]
pub fn ofdm_audio(frame: &[u8], p: &LevelParams, t: &Tables, draws: &[u32], rate: usize, amp: f64, suffix: bool, shift: i64) -> Vec<f64> {
    ofdm_synth(&ofdm_cells(frame, p, t, draws), p, rate, amp, suffix, shift)
}

/// OFDM cells `[row][slot]` as audio (see [`ofdm_audio`]).
pub fn ofdm_synth(cells: &[Vec<Complex64>], p: &LevelParams, rate: usize, amp: f64, suffix: bool, shift: i64) -> Vec<f64> {
    let (nf, per) = (p.sps(), p.period());
    let g = per - nf;
    let len = nf + 2 * g;
    // basis[c][s] = exp(2 pi i row_c n_s / nf), n_s = s - g + shift
    let basis: Vec<Vec<Complex64>> = p
        .rows
        .iter()
        .map(|&row| {
            (0..len)
                .map(|s| {
                    let n = s as i64 - g as i64 + shift;
                    let ph = 2.0 * PI * (row as i64 * n) as f64 / nf as f64;
                    Complex64::new(ph.cos(), ph.sin())
                })
                .collect()
        })
        .collect();
    let slots = cells[0].len();
    let first = if suffix { g } else { 0 };
    let mut y = Vec::with_capacity(slots * per);
    for slot in 0..slots {
        for s in first..first + per {
            let mut acc = 0.0;
            for (c, b) in basis.iter().enumerate() {
                let z = cells[c][slot];
                acc += z.re * b[s].re - z.im * b[s].im;
            }
            y.push(acc);
        }
    }
    let ms = y.iter().map(|v| v * v).sum::<f64>() / y.len() as f64;
    let gain = ofdm_rms(p.mode_name()) / ms.sqrt() * amp / AMP;
    y.iter_mut().for_each(|v| *v *= gain);
    if rate != 12000 { resample_up(&y, rate / 12000) } else { y }
}

// --- what the host puts on the air ----------------------------------------------------------

/// A link's control burst by name at `rate`, peak `amp`; None if the link has no such burst.
pub fn render_control(link: &crate::link::Link, name: &crate::name::Name, rate: usize, amp: f64) -> Option<Vec<f64>> {
    link.message(name).map(|seq| control_audio(&seq, rate, amp))
}

/// A data frame from its body (everything before the CRC) at `p`'s level, a pair's second
/// body too, the preamble drawn from `stream`.
#[allow(clippy::too_many_arguments)]
pub fn render_frame(body: &[u8], second: Option<&[u8]>, p: &LevelParams, t: &Tables, stream: &mut PreambleStream, rate: usize, amp: f64) -> Result<Vec<f64>, String> {
    let fb = frame_bytes(body, p)?;
    let fb2 = match second {
        Some(b) => Some(frame_bytes(b, p)?),
        None => None,
    };
    Ok(frame_audio(&fb, p, t, stream, rate, amp, false, fb2.as_deref())?.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interp_filter_unit_gain() {
        let h = interp_filter(4);
        assert_eq!(h.len(), 81);
        let s: f64 = h.iter().sum();
        assert!((s - 4.0).abs() < 1e-12);
        // symmetric
        for i in 0..40 {
            assert!((h[i] - h[80 - i]).abs() < 1e-15);
        }
    }

    #[test]
    fn frame_bytes_fits() {
        let t = Tables::shared("2300").unwrap();
        let p = t.level(4);
        let fb = frame_bytes(b"abc", p).unwrap();
        assert_eq!(fb.len(), p.k / 8);
        assert!(frame_bytes(&vec![0u8; p.k / 8], p).is_err());
    }
}
