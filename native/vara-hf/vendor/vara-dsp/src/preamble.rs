//! Frame preambles predicted from a station's LCG stream, and a gate in front of the frame
//! search built on them.
//!
//! Every frame's preamble is `floor(u * 2^bits)` drawn from the transmitting station's one
//! stream, in transmit order ([`draws`]): FSK P draws, PSK (P + 1) x carriers, OFDM P x rows.
//! Once decoded frames are placed in that stream, the preamble of a frame still missing
//! between two of them is one of the few sequences between their draws, and correlating the
//! audio against those says whether a frame of a given class can be where a search would look
//! ([`Gate`]).
//!
//! The stream is found from one decoded frame ([`seed`]): the hard decisions on its preamble
//! fit one LCG state of the 2^24 ([`search_state`]), checked by scoring the frame against it.
//! Every other decoded frame is then placed by correlation from its neighbour ([`chain`]).
//!
//! Layouts: FSK preamble symbol k = 1..P is bin `(H[k] + spacing·v - base) mod span + base`.
//! PSK: the first C draws are grid column 0 (one per carrier), then the P preamble columns
//! column-major; each symbol is the constellation point times `conj(scr13)` of its column
//! (preamble column k uses column k, grid column 0 column 0); the preamble occupies the P
//! symbol slots before grid column 0. OFDM: P x rows draws, carrier-major, plain points; the P
//! columns end in the slot of grid column 0. The second frame of a transmission has no
//! preamble and follows the first's column W - 2 directly ([`continues`]).
//!
//! PSK and OFDM scores are differential (each symbol against the one before it on the same
//! carrier): `q = |Σ d·conj(u)| / Σ|d|` over the received products `d` and the template's unit
//! products `u`. The FSK score is the mean share of each preamble symbol's in-band power in
//! its predicted bin. Features and templates are single precision, products accumulated in
//! double.
use crate::demod::unique_positions;
use crate::numeric::{abs2, angle, cdivr, convolve_same, fft_inplace, hamming, mixer, pairwise, sinc, C64};
use crate::tables::{Family, LevelParams, Tables, RATE};
use crate::lcg24::{affine, lcg_back, lcg_states, lcg_step};
use num_complex::Complex32;
use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;
use std::sync::Arc;
use std::time::Instant;

type C32 = Complex32;

/// LCG draws one frame of level `p` takes.
pub fn draws(p: &LevelParams) -> usize {
    match p.family {
        Family::Fsk => p.pre,
        Family::Psk => (p.pre + 1) * p.carriers,
        Family::Ofdm => p.pre * p.rows.len(),
    }
}

/// A station's LCG stream: the state of draw i (0-based) on from state `base` (draw 0
/// is the state that follows it).
#[derive(Clone, Debug)]
pub struct Stream {
    pub base: u32,
    st: Vec<u32>,
}

impl Stream {
    pub fn new(base: u32) -> Self {
        Stream { base, st: lcg_states(base, 1 << 17) }
    }

    /// `floor(u * 2^bits)` for draws idx .. idx + n - 1, one row per entry of `idx`.
    pub fn ints(&mut self, idx: &[i64], n: usize, bits: usize) -> Vec<Vec<u32>> {
        let need = idx.iter().max().map_or(0, |&m| m as usize + n);
        if need > self.st.len() {
            self.st = lcg_states(self.base, need.max(2 * self.st.len()));
        }
        idx.iter()
            .map(|&i| (0..n).map(|k| ((self.st[i as usize + k] as u64) << bits >> 24) as u32).collect())
            .collect()
    }
}

// --- templates ------------------------------------------------------------------------------

fn unit(t: C64) -> C64 {
    let a = t.norm();
    if a > 1e-12 { cdivr(t, a) } else { C64::new(0.0, 0.0) }
}

/// Unit differential products of the P + 1 known symbols per carrier: `[index][carrier][P]`
/// flattened per index.
pub fn psk_template(p: &LevelParams, v: &[Vec<u32>], scr13: &[[C64; 13]]) -> Vec<Vec<C64>> {
    let (c_, pp) = (p.carriers, p.pre);
    v.iter()
        .map(|row| {
            let mut out = Vec::with_capacity(c_ * pp);
            for c in 0..c_ {
                let t: Vec<C64> = (0..=pp)
                    .map(|k| {
                        let d = if k < pp { c_ + k * c_ } else { 0 } + c;
                        let col = if k < pp { k } else { 0 };
                        p.points[row[d] as usize] * scr13[col][c].conj()
                    })
                    .collect();
                for k in 1..=pp {
                    out.push(unit(t[k] * t[k - 1].conj()));
                }
            }
            out
        })
        .collect()
}

/// Unit differential products along each row's P preamble cells: `[index][row][P - 1]`
/// flattened per index.
pub fn ofdm_template(p: &LevelParams, v: &[Vec<u32>]) -> Vec<Vec<C64>> {
    let (nr, pp) = (p.rows.len(), p.pre);
    v.iter()
        .map(|row| {
            let mut out = Vec::with_capacity(nr * (pp - 1));
            for r in 0..nr {
                for k in 1..pp {
                    let a = p.points[row[r * pp + k] as usize];
                    let b = p.points[row[r * pp + k - 1] as usize];
                    out.push(unit(a * b.conj()));
                }
            }
            out
        })
        .collect()
}

/// Predicted FFT bin of each preamble symbol: `[index][P]`.
pub fn fsk_bins(p: &LevelParams, v: &[Vec<u32>]) -> Vec<Vec<usize>> {
    let (base, sp) = (p.base as i64, p.span as i64);
    v.iter()
        .map(|row| {
            (0..p.pre)
                .map(|k| ((p.hop[k + 1] + p.spacing as i64 * row[k] as i64 - base).rem_euclid(sp) + base) as usize)
                .collect()
        })
        .collect()
}

// --- received features ------------------------------------------------------------------------

fn taps(p: &LevelParams) -> Vec<f64> {
    let n = 257;
    let bw = if p.carriers < 2 { 60.0 } else { 60.0f64.min((p.freqs[1] - p.freqs[0]) / 2.0) };
    let w = hamming(n);
    let h: Vec<f64> = (0..n)
        .map(|i| {
            let m = (i as f64 - (n - 1) as f64 / 2.0) / RATE;
            2.0 * bw / RATE * sinc(2.0 * bw * m) * w[i]
        })
        .collect();
    let s = pairwise(&h);
    h.iter().map(|v| v / s).collect()
}

/// Received differential products at grid-column-0 positions `pos` (into `x`):
/// `[pos][carrier][P]` flattened per position.
pub fn psk_features(x: &[f64], pos: &[i64], p: &LevelParams) -> Vec<Vec<C64>> {
    let (pp, sps) = (p.pre as i64, p.sps() as i64);
    let c_ = p.carriers;
    let mut out = vec![vec![C64::new(0.0, 0.0); c_ * p.pre]; pos.len()];
    if pos.is_empty() {
        return out;
    }
    let h = taps(p);
    let pad = h.len() as i64;
    let delays = p.delays();
    let lo = 0.max(pos.iter().min().unwrap() - pp * sps - pad);
    let hi = (x.len() as i64).min(pos.iter().max().unwrap() + *delays.iter().max().unwrap() as i64 + pad + 1);
    if hi <= lo {
        return out;
    }
    for c in 0..c_ {
        let mixed: Vec<C64> = (lo..hi).map(|t| x[t as usize] * mixer(p.freqs[c], t as f64, RATE)).collect();
        let bb = convolve_same(&mixed, &h);
        let n = bb.len() as i64;
        for (o, &q) in pos.iter().enumerate() {
            let idx: Vec<i64> = (-pp..=0).map(|j| q + delays[c] as i64 + j * sps - lo).collect();
            if !idx.iter().all(|&i| i >= 0 && i < n) {
                continue;
            }
            for k in 0..p.pre {
                out[o][c * p.pre + k] = bb[idx[k + 1] as usize] * bb[idx[k] as usize].conj();
            }
        }
    }
    out
}

/// Received differential products along each row's preamble cells at grid-column-0 symbol
/// periods `pos`: `[pos][row][P - 1]` flattened per position.
pub fn ofdm_features(z: &[C64], pos: &[i64], p: &LevelParams) -> Vec<Vec<C64>> {
    let (pp, nf, per) = (p.pre, p.sps(), p.period() as i64);
    let nr = p.rows.len();
    let mut out = vec![vec![C64::new(0.0, 0.0); nr * (pp - 1)]; pos.len()];
    let ok: Vec<bool> =
        pos.iter().map(|&q| q - (pp as i64 - 1) * per >= 0 && q + nf as i64 <= z.len() as i64).collect();
    if !ok.iter().any(|&v| v) {
        return out;
    }
    let mut starts = Vec::new();
    for (i, &q) in pos.iter().enumerate() {
        if ok[i] {
            let first = q - (pp as i64 - 1) * per;
            starts.extend((0..pp).map(|k| first + per * k as i64));
        }
    }
    let (uniq, inv) = unique_positions(&starts);
    let mut buf = vec![C64::new(0.0, 0.0); nf];
    let cells: Vec<Vec<C64>> = uniq
        .iter()
        .map(|&u| {
            buf.copy_from_slice(&z[u as usize..u as usize + nf]);
            fft_inplace(&mut buf);
            p.rows.iter().map(|&r| buf[r]).collect()
        })
        .collect();
    let mut row = 0;
    for (i, o) in out.iter_mut().enumerate() {
        if !ok[i] {
            continue;
        }
        for r in 0..nr {
            for k in 1..pp {
                let a = cells[inv[row * pp + k]][r];
                let b = cells[inv[row * pp + k - 1]][r];
                o[r * (pp - 1) + k - 1] = a * b.conj();
            }
        }
        row += 1;
    }
    out
}

/// Each preamble symbol's power spectrum over its in-band power, every distinct symbol
/// position transformed once: (spectra `[position][bin]`, the row of each `[pos][symbol]`,
/// which positions fit in `x`).
#[allow(clippy::type_complexity)]
pub fn fsk_shares(x: &[f64], pos: &[i64], p: &LevelParams) -> (Vec<Vec<f64>>, Vec<Vec<usize>>, Vec<bool>) {
    let (n, pp) = (p.sps(), p.pre);
    let ok: Vec<bool> = pos.iter().map(|&q| q >= 0 && q + (pp * n) as i64 <= x.len() as i64).collect();
    let starts: Vec<i64> = pos
        .iter()
        .zip(ok.iter())
        .flat_map(|(&q, &k)| {
            let s = if k { q } else { 0 };
            (0..pp).map(move |j| s + (n * j) as i64)
        })
        .collect();
    let (uniq, inv) = unique_positions(&starts);
    let mut buf = vec![C64::new(0.0, 0.0); n];
    let pw: Vec<Vec<f64>> = uniq
        .iter()
        .map(|&u| {
            for (b, &v) in buf.iter_mut().zip(x[u as usize..u as usize + n].iter()) {
                *b = C64::new(v, 0.0);
            }
            fft_inplace(&mut buf);
            let row: Vec<f64> = buf.iter().map(|c| abs2(*c)).collect();
            let tot = pairwise(&row[p.base..p.base + p.span]) + 1e-30;
            row.iter().map(|v| v / tot).collect()
        })
        .collect();
    let rows = (0..pos.len()).map(|i| inv[i * pp..(i + 1) * pp].to_vec()).collect();
    (pw, rows, ok)
}

// --- scores ---------------------------------------------------------------------------------

fn to32(v: &[C64]) -> Vec<C32> {
    v.iter().map(|c| C32::new(c.re as f32, c.im as f32)).collect()
}

/// `|Σ_n f[n] conj(u[n])|` with single-precision products accumulated in double.
#[inline]
fn corr(f: &[C32], u: &[C32]) -> f64 {
    corr2(f, u).sqrt()
}

/// `|Σ_n f[n] conj(u[n])|²`.
#[inline]
fn corr2(f: &[C32], u: &[C32]) -> f64 {
    let (mut re, mut im) = (0.0f64, 0.0f64);
    for (a, b) in f.iter().zip(u.iter()) {
        re += (a.re * b.re + a.im * b.im) as f64;
        im += (a.im * b.re - a.re * b.im) as f64;
    }
    re * re + im * im
}

fn mags(f: &[C32]) -> Vec<f64> {
    f.iter().map(|c| c.norm() as f64).collect()
}

fn mixed_stretch(z: &[C64], lo: usize, hi: usize, df: f64, origin: i64) -> Vec<C64> {
    if df == 0.0 {
        return z[lo..hi].to_vec();
    }
    (lo..hi).map(|i| z[i] * mixer(df, (i as i64 + origin) as f64, RATE)).collect()
}

fn reach_of(p: &LevelParams) -> i64 {
    ((p.pre + 1) * p.period() + 512) as i64
}

fn templates(p: &LevelParams, v: &[Vec<u32>], scr13: &[[C64; 13]]) -> Vec<Vec<C32>> {
    let t = if p.family == Family::Psk { psk_template(p, v, scr13) } else { ofdm_template(p, v) };
    t.iter().map(|r| to32(r)).collect()
}

fn features(zz: &[C64], q: &[i64], p: &LevelParams) -> Vec<Vec<C32>> {
    let f = if p.family == Family::Psk {
        let xr: Vec<f64> = zz.iter().map(|c| c.re).collect();
        psk_features(&xr, q, p)
    } else {
        ofdm_features(zz, q, p)
    };
    f.iter().map(|r| to32(r)).collect()
}

/// `q[pos][index]`: how well a frame of level `p` whose preamble is draw `index` on fits with
/// its sync point at `pos` (FSK: first preamble symbol; PSK: grid column 0's sample; OFDM:
/// grid column 0's symbol period) in `z` mixed down by `df` (`origin`: where z's sample 0 sits
/// in the recording); and each position's effective number of products (FSK: P).
#[allow(clippy::too_many_arguments)]
pub fn scores(
    z: &[C64],
    pos: &[i64],
    p: &LevelParams,
    idx: &[i64],
    st: &mut Stream,
    scr13: &[[C64; 13]],
    df: f64,
    origin: i64,
) -> (Vec<Vec<f64>>, Vec<f64>) {
    if pos.is_empty() || idx.is_empty() {
        return (vec![vec![0.0; idx.len()]; pos.len()], vec![0.0; pos.len()]);
    }
    let v = st.ints(idx, draws(p), p.bits);
    let reach = reach_of(p);
    let lo = 0.max(pos.iter().min().unwrap() - reach) as usize;
    let hi = (z.len() as i64).min(pos.iter().max().unwrap() + reach + *p.delays().iter().max().unwrap() as i64) as usize;
    let zz = mixed_stretch(z, lo, hi.max(lo), df, origin);
    let q: Vec<i64> = pos.iter().map(|&x| x - lo as i64).collect();
    if p.family == Family::Fsk {
        let xr: Vec<f64> = zz.iter().map(|c| c.re).collect();
        let (pw, row, ok) = fsk_shares(&xr, &q, p);
        let b = fsk_bins(p, &v);
        let out = (0..pos.len())
            .map(|o| {
                if !ok[o] {
                    return vec![0.0; idx.len()];
                }
                b.iter()
                    .map(|bi| {
                        let vals: Vec<f64> = (0..p.pre).map(|k| pw[row[o][k]][bi[k]]).collect();
                        pairwise(&vals) / p.pre as f64
                    })
                    .collect()
            })
            .collect();
        return (out, vec![p.pre as f64; pos.len()]);
    }
    let f = features(&zz, &q, p);
    let u = templates(p, &v, scr13);
    let mut neff = Vec::with_capacity(pos.len());
    let out = f
        .iter()
        .map(|fr| {
            let m = mags(fr);
            let a = pairwise(&m);
            let sq: Vec<f64> = m.iter().map(|v| v * v).collect();
            neff.push(a * a / (pairwise(&sq) + 1e-30));
            u.iter().map(|ur| corr(fr, ur) / (a + 1e-30)).collect()
        })
        .collect();
    (out, neff)
}

/// [`scores`] reduced over the draws, for PSK and OFDM: per position (sorted ascending) the
/// best q, the draw it is at, and the effective number of products. Positions far apart are
/// taken in separate stretches.
#[allow(clippy::too_many_arguments)]
pub fn best_scores(
    z: &[C64],
    pos: &[i64],
    p: &LevelParams,
    idx: &[i64],
    st: &mut Stream,
    scr13: &[[C64; 13]],
    df: f64,
    origin: i64,
) -> (Vec<f64>, Vec<i64>, Vec<f64>) {
    let mut pos = pos.to_vec();
    pos.sort_unstable();
    let n = pos.len();
    let (mut qs, mut at, mut ne) = (vec![0.0; n], vec![0i64; n], vec![0.0; n]);
    if pos.is_empty() || idx.is_empty() {
        return (qs, at, ne);
    }
    let v = st.ints(idx, draws(p), p.bits);
    let u = templates(p, &v, scr13);
    let reach = reach_of(p);
    let maxd = *p.delays().iter().max().unwrap() as i64;
    let mut groups = Vec::new();
    let mut a = 0;
    for i in 1..=n {
        if i == n || pos[i] - pos[i - 1] > 2 * reach {
            groups.push((a, i));
            a = i;
        }
    }
    for (a, b) in groups {
        let pp = &pos[a..b];
        let lo = 0.max(pp[0] - reach) as usize;
        let hi = (z.len() as i64).min(pp[pp.len() - 1] + reach + maxd).max(lo as i64) as usize;
        let zz = mixed_stretch(z, lo, hi, df, origin);
        let q: Vec<i64> = pp.iter().map(|&x| x - lo as i64).collect();
        let f = features(&zz, &q, p);
        let one = |fr: &Vec<C32>| {
            let m = mags(fr);
            let s1 = pairwise(&m);
            let sq: Vec<f64> = m.iter().map(|v| v * v).collect();
            let e = s1 * s1 / (pairwise(&sq) + 1e-30);
            let (mut best, mut bi) = (0.0f64, 0usize);
            for (i, ur) in u.iter().enumerate() {
                let c = corr2(fr, ur);
                if c > best {
                    best = c;
                    bi = i;
                }
            }
            (best.sqrt() / (s1 + 1e-30), idx[bi], e)
        };
        let got: Vec<(f64, i64, f64)> = if crate::numeric::on_pool() && f.len() * u.len() > 256 {
            use rayon::prelude::*;
            f.par_iter().with_min_len(4).map(one).collect()
        } else {
            f.iter().map(one).collect()
        };
        for (o, (qv, av, e)) in got.into_iter().enumerate() {
            qs[a + o] = qv;
            at[a + o] = av;
            ne[a + o] = e;
        }
    }
    (qs, at, ne)
}

/// [`scores`] maximised over positions, per draw, for PSK and OFDM.
#[allow(clippy::too_many_arguments)]
fn column_max(
    z: &[C64],
    pos: &[i64],
    p: &LevelParams,
    idx: &[i64],
    st: &mut Stream,
    scr13: &[[C64; 13]],
    df: f64,
    origin: i64,
) -> Vec<f64> {
    let v = st.ints(idx, draws(p), p.bits);
    let u = templates(p, &v, scr13);
    let reach = reach_of(p);
    let lo = 0.max(pos.iter().min().unwrap() - reach) as usize;
    let hi = (z.len() as i64)
        .min(pos.iter().max().unwrap() + reach + *p.delays().iter().max().unwrap() as i64)
        .max(lo as i64) as usize;
    let zz = mixed_stretch(z, lo, hi, df, origin);
    let q: Vec<i64> = pos.iter().map(|&x| x - lo as i64).collect();
    let f = features(&zz, &q, p);
    let inv: Vec<f64> = f.iter().map(|fr| 1.0 / (pairwise(&mags(fr)) + 1e-30)).collect();
    u.iter()
        .map(|ur| {
            let mut best = 0.0f64;
            for (fr, &iv) in f.iter().zip(inv.iter()) {
                let m = corr(fr, ur) * iv;
                if m > best {
                    best = m;
                }
            }
            best
        })
        .collect()
}

// --- anchors ---------------------------------------------------------------------------------

/// A decoded frame placed in the stream: its sync point (recording coordinates), level, the
/// draw its preamble starts at (None: a second frame of a transmission, no preamble of its own).
#[derive(Clone, Debug, PartialEq)]
pub struct Anchor {
    pub sync: i64,
    pub level: usize,
    pub index: Option<i64>,
    pub draws: usize,
    pub q: f64,
    pub df: f64,
}

/// What a gate needs from the session: the stream and the frames placed in it.
#[derive(Clone, Debug)]
pub struct Context {
    pub base: u32,
    pub anchors: Vec<Anchor>,
}

/// A decoded frame as the chain sees it.
#[derive(Clone, Debug)]
pub struct Placed {
    pub sync: Option<i64>,
    pub level: usize,
    pub crc_ok: bool,
    pub offset_hz: f64,
}

/// Draws an anchor's search looks past its neighbour's.
pub const ANCHOR_REACH: i64 = 4096;
/// An anchor's score, and its margin over any other stream position.
pub const ANCHOR_Q: f64 = 0.6;
pub const ANCHOR_MARGIN: f64 = 0.15;
/// Draws either side of an index window.
pub const SLACK: i64 = 4;
/// The stream position given to the frame the stream is found from.
pub const SEED_INDEX: i64 = 1 << 16;
/// ...which must then score this at it.
pub const SEED_Q: f64 = 0.8;

/// Samples from one frame's sync point to that of a frame sent straight after it.
pub fn frame_span(p: &LevelParams) -> i64 {
    match p.family {
        Family::Ofdm => ((p.width - 1 + p.pre) * p.period()) as i64,
        Family::Psk => ((p.width - 1) * p.sps()) as i64,
        Family::Fsk => (p.fsk_symbols() * p.sps()) as i64,
    }
}

/// How far from [`frame_span`] a back-to-back frame's sync point may be.
pub fn span_tolerance(p: &LevelParams) -> i64 {
    if p.family == Family::Psk { 2 * p.sps() as i64 } else { 12 * p.period() as i64 }
}

/// Whether a frame at `sync` could be the second of a transmission whose first is `prev`.
pub fn continues(prev: Option<&Anchor>, sync: i64, p: &LevelParams) -> bool {
    prev.is_some_and(|a| a.level == p.level && (sync - a.sync - frame_span(p)).abs() <= span_tolerance(p))
}

/// (index, score, best score more than 2 draws away) of a decoded frame's preamble, searched
/// over draws lo..hi and 48 samples either side of its sync point; `z` starts at recording
/// sample `origin`.
#[allow(clippy::too_many_arguments)]
pub fn locate(
    z: &[C64],
    origin: i64,
    sync: i64,
    p: &LevelParams,
    df: f64,
    st: &mut Stream,
    lo: i64,
    hi: i64,
    scr13: &[[C64; 13]],
) -> (i64, f64, f64) {
    let l0 = lo.max(0);
    let win: Vec<i64> = (l0..hi.max(l0 + 1)).collect();
    let pos: Vec<i64> = (sync - 48..sync + 49).step_by(4).map(|q| q - origin).collect();
    let col: Vec<f64> = if p.family == Family::Fsk {
        let (q, _) = scores(z, &pos, p, &win, st, scr13, df, origin);
        (0..win.len()).map(|i| q.iter().map(|r| r[i]).fold(f64::NEG_INFINITY, f64::max)).collect()
    } else {
        column_max(z, &pos, p, &win, st, scr13, df, origin)
    };
    let mut i = 0;
    for j in 1..col.len() {
        if col[j] > col[i] {
            i = j;
        }
    }
    let far = (0..win.len()).filter(|&j| (win[j] - win[i]).abs() > 2).map(|j| col[j]).fold(None, |m: Option<f64>, v| {
        Some(m.map_or(v, |m| m.max(v)))
    });
    (win[i], col[i], far.unwrap_or(0.0))
}

/// One observation of a frame's preamble.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Observation {
    /// Draw offset from the frame's first draw.
    pub draw: i64,
    /// PSK / OFDM: the draw offset of the point the angle is taken from; None for FSK.
    pub from_draw: Option<i64>,
    /// FSK: the symbol value; else the angle between the two points.
    pub target: f64,
    /// The observation's weight.
    pub weight: f64,
}

/// Hard decisions on one frame's preamble.
pub fn observations(z: &[C64], origin: i64, sync: i64, p: &LevelParams, df: f64, scr13: &[[C64; 13]]) -> Vec<Observation> {
    let q = [sync - origin];
    let zz = mixed_stretch(z, 0, z.len(), df, origin);
    let mut out = Vec::new();
    match p.family {
        Family::Fsk => {
            let xr: Vec<f64> = zz.iter().map(|c| c.re).collect();
            let (pw, row, ok) = fsk_shares(&xr, &q, p);
            if !ok[0] {
                return out;
            }
            let m = 1i64 << p.bits;
            let (base, sp) = (p.base as i64, p.span as i64);
            for k in 0..p.pre {
                let spec = &pw[row[0][k]];
                let band = &spec[p.base..p.base + p.span];
                let mut a = 0;
                for j in 1..band.len() {
                    if band[j] > band[a] {
                        a = j;
                    }
                }
                let b = p.base + a;
                let v: Vec<i64> = (0..m)
                    .filter(|&vv| (p.hop[k + 1] + p.spacing as i64 * vv - base).rem_euclid(sp) + base == b as i64)
                    .collect();
                if v.len() == 1 {
                    out.push(Observation { draw: k as i64, from_draw: None, target: v[0] as f64, weight: spec[b] });
                }
            }
        }
        Family::Psk => {
            let xr: Vec<f64> = zz.iter().map(|c| c.re).collect();
            let d = &psk_features(&xr, &q, p)[0];
            let (c_, pp) = (p.carriers, p.pre);
            for c in 0..c_ {
                for k in 0..pp {
                    let da = c_ + k * c_ + c;
                    let db = if k + 1 < pp { c_ + (k + 1) * c_ + c } else { c };
                    let sa = scr13[k][c];
                    let sb = scr13[if k + 1 < pp { k + 1 } else { 0 }][c];
                    let dv = d[c * pp + k];
                    out.push(Observation { draw: da as i64, from_draw: Some(db as i64), target: angle(dv * sb * sa.conj()), weight: dv.norm() });
                }
            }
        }
        Family::Ofdm => {
            if p.bits >= 4 {
                return out;
            }
            let d = &ofdm_features(&zz, &q, p)[0];
            let pp = p.pre;
            for r in 0..p.rows.len() {
                for k in 0..pp - 1 {
                    let dv = d[r * (pp - 1) + k];
                    out.push(Observation { draw: (r * pp + k) as i64, from_draw: Some((r * pp + k + 1) as i64), target: angle(dv), weight: dv.norm() });
                }
            }
        }
    }
    out
}

fn angle_steps(p: &LevelParams) -> Vec<i64> {
    let m = 1i64 << p.bits;
    p.points.iter().map(|&c| ((angle(c) / (2.0 * PI / m as f64)).round_ties_even() as i64).rem_euclid(m)).collect()
}

fn target_step(t: f64, m: i64) -> i64 {
    ((t / (2.0 * PI / m as f64)).round_ties_even() as i64).rem_euclid(m)
}

/// More states than this fitting the strongest observations say nothing.
const MAX_SURVIVORS: usize = 200_000;

/// Every LCG state (the one before the frame's first draw) the observations fit, as
/// (state, errors over all of them), fewest errors first (at most 8): the strongest few
/// observations tried on all 2^24 states with two errors allowed, the rest on the survivors.
pub fn search_state(obs: &[Observation], p: &LevelParams) -> Vec<(u32, i64)> {
    if obs.is_empty() {
        return Vec::new();
    }
    let m = 1i64 << p.bits;
    let fsk = p.family == Family::Fsk;
    let ang = angle_steps(p);
    let mut obs = obs.to_vec();
    obs.sort_by(|a, b| b.weight.partial_cmp(&a.weight).unwrap_or(std::cmp::Ordering::Equal));
    let chance = 1.0 / m as f64;
    let mut n1 = 4usize;
    while n1 < obs.len()
        && (1u64 << 24) as f64 * ((n1 * (n1 - 1)) as f64 / 2.0) * chance.powi(n1 as i32 - 2) > 2e4
    {
        n1 += 1;
    }
    let first = &obs[..n1.min(obs.len())];
    let allow = 2;
    let mut slots: Vec<i64> = first.iter().flat_map(|o| [Some(o.draw), o.from_draw]).flatten().collect();
    slots.sort_unstable();
    slots.dedup();
    let jump: Vec<(u64, u64)> = slots.iter().map(|&k| {
        let (a, c) = affine(k as u64 + 1);
        (a as u64, c as u64)
    }).collect();
    let wh: HashMap<i64, usize> = slots.iter().enumerate().map(|(i, &k)| (k, i)).collect();
    let ia: Vec<usize> = first.iter().map(|o| wh[&o.draw]).collect();
    let ib: Vec<usize> = first.iter().map(|o| o.from_draw.map_or(0, |k| wh[&k])).collect();
    let tq: Vec<i64> = first.iter().map(|o| if fsk { o.target as i64 } else { target_step(o.target, m) }).collect();
    let bits = p.bits as u32;
    let draw = |j: usize, s: u64| -> i64 { ((((jump[j].0 * s + jump[j].1) & 0xFFFFFF) << bits) >> 24) as i64 };
    let mut surv: Vec<u32> = Vec::new();
    for s in 0..(1u64 << 24) {
        let mut err = 0;
        for j in 0..ia.len() {
            let va = draw(ia[j], s);
            let ok = if fsk {
                va == tq[j]
            } else {
                let v_from = draw(ib[j], s);
                (ang[v_from as usize] - ang[va as usize] - tq[j]).rem_euclid(m) == 0
            };
            if !ok {
                err += 1;
                if err > allow {
                    break;
                }
            }
        }
        if err <= allow {
            if surv.len() <= MAX_SURVIVORS {
                surv.push(s as u32);
            }
        }
    }
    if surv.is_empty() || surv.len() > MAX_SURVIVORS {
        return Vec::new();
    }
    let d = obs.iter().map(|o| o.from_draw.map_or(o.draw, |b| o.draw.max(b))).max().unwrap() as usize + 1;
    let mut errs: Vec<(usize, i64)> = surv
        .iter()
        .enumerate()
        .map(|(i, &s0)| {
            let mut vals = Vec::with_capacity(d);
            let mut x = s0;
            for _ in 0..d {
                x = lcg_step(x);
                vals.push((((x as u64) << bits) >> 24) as i64);
            }
            let mut e = 0;
            for o in &obs {
                let va = vals[o.draw as usize];
                let ok = if fsk {
                    va == o.target as i64
                } else {
                    let v_from = vals[o.from_draw.unwrap() as usize];
                    (ang[v_from as usize] - ang[va as usize] - target_step(o.target, m)).rem_euclid(m) == 0
                };
                if !ok {
                    e += 1;
                }
            }
            (i, e)
        })
        .collect();
    errs.sort_by_key(|&(_, e)| e);
    errs.into_iter().take(8).map(|(i, e)| (surv[i], e)).collect()
}

fn products(p: &LevelParams) -> usize {
    match p.family {
        Family::Fsk => p.pre,
        Family::Psk => p.carriers * p.pre,
        Family::Ofdm => p.rows.len() * (p.pre - 1),
    }
}

/// `get(lo, hi)`: the analytic recording's samples lo..hi (recording coordinates), None where
/// they are no longer held.
pub type Getter<'a> = dyn Fn(i64, i64) -> Option<Vec<C64>> + 'a;

/// The stream, found from a decoded frame's own preamble: the base state that puts that frame
/// at draw [`SEED_INDEX`], or None.
pub fn seed(get: &Getter, frames: &[Placed], t: &Tables, tries: usize, tried: &mut HashSet<(i64, usize)>) -> Option<u32> {
    let mut usable: Vec<&Placed> = frames
        .iter()
        .filter(|f| {
            let p = t.level(f.level);
            f.crc_ok && f.sync.is_some() && !(p.family == Family::Ofdm && p.bits >= 4)
        })
        .collect();
    usable.sort_by_key(|f| std::cmp::Reverse(products(t.level(f.level))));
    let pick: Vec<&Placed> =
        usable.into_iter().filter(|f| !tried.contains(&(f.sync.unwrap(), f.level))).take(tries).collect();
    for f in pick {
        let sync = f.sync.unwrap();
        tried.insert((sync, f.level));
        let p = t.level(f.level);
        let reach = ((p.pre + 2) * p.period() + 64) as i64;
        let lo = 0.max(sync - reach);
        let Some(z) = get(lo, sync + reach) else { continue };
        let obs = observations(&z, lo, sync, p, f.offset_hz, &t.scr13);
        for (s, e) in search_state(&obs, p).into_iter().take(2) {
            if e as f64 > 0.3 * obs.len() as f64 {
                break;
            }
            let base = lcg_back(s, SEED_INDEX as usize);
            let mut st = Stream::new(base);
            let got = locate(&z, lo, sync, p, f.offset_hz, &mut st, SEED_INDEX - ANCHOR_REACH, SEED_INDEX + ANCHOR_REACH, &t.scr13);
            if got.0 == SEED_INDEX && got.1 >= SEED_Q && got.1 - got.2 >= ANCHOR_MARGIN {
                return Some(base);
            }
        }
    }
    None
}

/// What [`chain`] keeps between calls: the stream once found, the frames tried for it, and
/// each placement searched.
#[derive(Default, Debug)]
pub struct ChainCache {
    pub base: Option<u32>,
    pub tried: HashSet<(i64, usize)>,
    pub placed: HashMap<(i64, usize, i64, i64), Option<(i64, f64, f64)>>,
}

enum Place {
    Gone,
    No,
    At(Anchor),
}

/// Every CRC-good frame placed in its station's stream, in time order; None when the stream
/// is not found or a frame that is no continuation fits nowhere.
pub fn chain(get: &Getter, frames: &[Placed], t: &Tables, cache: &mut ChainCache) -> Option<Context> {
    let mut seen: Vec<((i64, usize), &Placed)> = Vec::new();
    for f in frames {
        if let (true, Some(s)) = (f.crc_ok, f.sync) {
            let key = (s.div_euclid(64), f.level);
            if !seen.iter().any(|(k, _)| *k == key) {
                seen.push((key, f));
            }
        }
    }
    let mut sorted: Vec<&Placed> = seen.into_iter().map(|(_, f)| f).collect();
    sorted.sort_by_key(|f| f.sync.unwrap());
    let mut fs: Vec<&Placed> = Vec::new();
    for f in sorted {
        if let Some(last) = fs.last() {
            if (f.sync.unwrap() - last.sync.unwrap()).abs() < 4 * t.level(f.level).period() as i64 {
                continue;
            }
        }
        fs.push(f);
    }
    if fs.is_empty() {
        return None;
    }
    if cache.base.is_none() {
        let owned: Vec<Placed> = fs.iter().map(|f| (*f).clone()).collect();
        cache.base = seed(get, &owned, t, 3, &mut cache.tried);
    }
    let base = cache.base?;
    let mut st = Stream::new(base);
    let mut place = |f: &Placed, lo: i64, hi: i64, cache: &mut ChainCache| -> Place {
        let p = t.level(f.level);
        let sync = f.sync.unwrap();
        let key = (sync, f.level, lo, hi);
        if !cache.placed.contains_key(&key) {
            let reach = ((p.pre + 2) * p.period() + 64) as i64;
            let a = 0.max(sync - reach);
            let Some(z) = get(a, sync + reach) else { return Place::Gone };
            let got = if z.is_empty() { None } else { Some(locate(&z, a, sync, p, f.offset_hz, &mut st, lo, hi, &t.scr13)) };
            cache.placed.insert(key, got);
        }
        match cache.placed[&key] {
            Some(g) if g.1 >= ANCHOR_Q && g.1 - g.2 >= ANCHOR_MARGIN => Place::At(Anchor {
                sync,
                level: f.level,
                index: Some(g.0),
                draws: draws(p),
                q: g.1,
                df: f.offset_hz,
            }),
            _ => Place::No,
        }
    };
    let mut at = None;
    let mut anchor0 = None;
    for (i, f) in fs.iter().enumerate() {
        if let Place::At(a) = place(f, SEED_INDEX - 2, SEED_INDEX + 3, cache) {
            if a.index == Some(SEED_INDEX) {
                at = Some(i);
                anchor0 = Some(a);
                break;
            }
        }
    }
    let at = at?;
    let mut out: Vec<Option<Anchor>> = vec![None; fs.len()];
    out[at] = anchor0;
    for i in at + 1..fs.len() {
        let prev = out[..i].iter().rev().flatten().find(|x| x.index.is_some()).unwrap().clone();
        let lo = prev.index.unwrap() + prev.draws as i64 - SLACK;
        match place(fs[i], lo, lo + ANCHOR_REACH, cache) {
            Place::Gone => out[i] = None,
            Place::At(a) => out[i] = Some(a),
            Place::No => {
                let p = t.level(fs[i].level);
                if !continues(out[i - 1].as_ref(), fs[i].sync.unwrap(), p) {
                    return None;
                }
                out[i] = Some(Anchor { sync: fs[i].sync.unwrap(), level: fs[i].level, index: None, draws: draws(p), q: 0.0, df: fs[i].offset_hz });
            }
        }
    }
    for i in (0..at).rev() {
        let nxt = out[i + 1..].iter().flatten().find(|x| x.index.is_some()).unwrap().clone();
        let p = t.level(fs[i].level);
        let hi = nxt.index.unwrap() - draws(p) as i64 + SLACK + 1;
        match place(fs[i], hi - ANCHOR_REACH, hi, cache) {
            Place::Gone => out[i] = None,
            Place::At(a) => out[i] = Some(a),
            Place::No => {
                let prev = if i == 0 {
                    None
                } else {
                    Some(Anchor { sync: fs[i - 1].sync.unwrap(), level: fs[i - 1].level, index: None, draws: 0, q: 0.0, df: 0.0 })
                };
                if i == 0 || !continues(prev.as_ref(), fs[i].sync.unwrap(), p) {
                    return None;
                }
                out[i] = Some(Anchor { sync: fs[i].sync.unwrap(), level: fs[i].level, index: None, draws: draws(p), q: 0.0, df: fs[i].offset_hz });
            }
        }
    }
    Some(Context { base, anchors: out.into_iter().flatten().collect() })
}

// --- the gate --------------------------------------------------------------------------------

/// Detection statistic a class must reach (`q² · neff - ln K`).
pub const GATE_Z: f64 = 6.0;
/// Classes with fewer products are never excluded.
pub const GATE_MIN_PRODUCTS: usize = 40;
/// FSK is never gated.
pub const GATE_MIN_FSK: usize = 1 << 30;
/// A wider draw window is not searched (the class is let through).
pub const GATE_MAX_WINDOW: usize = 4000;
/// Pass 3's widest shift, symbols.
pub const RETRY_SYMBOLS: i64 = 2;
/// Over the fastest level's draws per second, for a one-sided window.
pub const RATE_MARGIN: f64 = 1.25;

fn step_div(f: Family) -> usize {
    match f {
        Family::Fsk => 8,
        Family::Psk => 4,
        Family::Ofdm => 3,
    }
}

/// Draws per second a station can take at most (with [`RATE_MARGIN`]); None at 500 Hz.
pub fn rate_bound(t: &Tables) -> Option<f64> {
    if t.mode_name() == "500" {
        return None;
    }
    let m = t
        .levels(None)
        .iter()
        .map(|p| draws(p) as f64 * RATE / (p.frame_symbols() * p.period()) as f64)
        .fold(f64::NEG_INFINITY, f64::max);
    Some(RATE_MARGIN * m)
}

/// Whether a class of level `p` can be gated at all.
pub fn gateable(p: &LevelParams) -> bool {
    if p.family == Family::Fsk { p.pre >= GATE_MIN_FSK } else { products(p) >= GATE_MIN_PRODUCTS }
}

/// One [`Gate::score`]: best q, its sync point, its draw, window size (-1: unbounded), best
/// `q² · neff`, trials, CPU seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GateScore {
    pub q: f64,
    pub sync: i64,
    pub draw: i64,
    pub window: i64,
    pub z: f64,
    pub trials: usize,
    pub cpu: f64,
}

/// Which detector classes a repair over recording samples `region` may still find.
#[derive(Clone)]
pub struct Gate {
    pub ctx: Context,
    pub z: Arc<Vec<C64>>,
    pub origin: i64,
    pub r0: i64,
    pub r1: i64,
    pub rate: Option<f64>,
    pub a: Option<Anchor>,
    pub b: Option<Anchor>,
    pub indexed: Vec<Anchor>,
    pub dfs: Vec<f64>,
    pub log: bool,
    /// Every admission decision: (level, by continuation, lo, admitted).
    pub seen: Vec<(usize, bool, i64, bool)>,
    pub cpu: f64,
    st: Stream,
    scr13: Vec<[C64; 13]>,
}

impl Gate {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        ctx: Context,
        z: Arc<Vec<C64>>,
        origin: i64,
        region: (i64, i64),
        scr13: &[[C64; 13]],
        df: Option<f64>,
        log: bool,
        rate: Option<f64>,
    ) -> Gate {
        let (r0, r1) = region;
        let idx: Vec<Anchor> = ctx.anchors.iter().filter(|a| a.index.is_some()).cloned().collect();
        let a = idx.iter().filter(|a| a.sync < r0 - 64).last().cloned();
        let b = idx.iter().find(|a| a.sync > r1 + 64).cloned();
        let near: Vec<f64> = [&a, &b].iter().filter_map(|x| x.as_ref().map(|y| y.df)).collect();
        let mut cands: Vec<f64> = df.into_iter().collect();
        cands.extend(near);
        if cands.is_empty() {
            cands.push(0.0);
        }
        let mut dfs: Vec<f64> = Vec::new();
        for d in cands {
            if dfs.iter().all(|e| (d - e).abs() > 1.0) {
                dfs.push(d);
            }
        }
        let st = Stream::new(ctx.base);
        Gate { ctx, z, origin, r0, r1, rate, a, b, indexed: idx, dfs, log, seen: Vec::new(), cpu: 0.0, st, scr13: scr13.to_vec() }
    }

    /// The draws a frame of level `p` in the region can start at; None: unbounded.
    pub fn window(&self, p: &LevelParams) -> Option<Vec<i64>> {
        if (self.a.is_none() || self.b.is_none()) && (self.rate.is_none() || (self.a.is_none() && self.b.is_none())) {
            return None;
        }
        let d = draws(p) as i64;
        let lo = match &self.a {
            Some(a) => a.index.unwrap() + a.draws as i64 - SLACK,
            None => {
                let b = self.b.as_ref().unwrap();
                b.index.unwrap() - (self.rate.unwrap() * (b.sync - self.r0) as f64 / RATE) as i64 - 300
            }
        };
        let hi = match &self.b {
            Some(b) => b.index.unwrap() - d + SLACK,
            None => {
                let a = self.a.as_ref().unwrap();
                a.index.unwrap() + a.draws as i64 + (self.rate.unwrap() * (self.r1 - a.sync) as f64 / RATE) as i64 + 300
            }
        };
        let mut w: Vec<i64> = (lo.max(0)..=hi).collect();
        for a in &self.indexed {
            let ai = a.index.unwrap();
            w.retain(|&x| x <= ai - d + SLACK || x >= ai + a.draws as i64 - SLACK);
        }
        Some(w)
    }

    /// Level `p`'s class at sync points `pos` (recording coordinates).
    pub fn score(&mut self, p: &LevelParams, pos: &[i64]) -> GateScore {
        let w = self.window(p);
        let Some(w) = w.filter(|w| w.len() <= GATE_MAX_WINDOW) else {
            let len = self.window(p).map_or(-1, |w| w.len() as i64);
            return GateScore { q: 2.0, sync: -1, draw: -1, window: len, z: 0.0, trials: 0, cpu: 0.0 };
        };
        let pos: Vec<i64> =
            pos.iter().map(|&q| q - self.origin).filter(|&q| q >= 0 && q < self.z.len() as i64).collect();
        if w.is_empty() || pos.is_empty() {
            return GateScore { q: -1.0, sync: -1, draw: -1, window: w.len() as i64, z: 0.0, trials: 0, cpu: 0.0 };
        }
        let t0 = Instant::now();
        let mut best = (-1.0, -1i64, -1i64);
        let mut bz = 0.0f64;
        let dfs = if p.family != Family::Psk { self.dfs.clone() } else { vec![0.0] };
        let mut sorted = pos.clone();
        sorted.sort_unstable();
        for &df in &dfs {
            let (q, at, ne) = best_scores(&self.z, &pos, p, &w, &mut self.st, &self.scr13, df, self.origin);
            let mut o = 0;
            for j in 1..q.len() {
                if q[j] > q[o] {
                    o = j;
                }
            }
            if q[o] > best.0 {
                best = (q[o], sorted[o] + self.origin, at[o]);
            }
            for (qq, nn) in q.iter().zip(ne.iter()) {
                bz = bz.max(qq * qq * nn);
            }
        }
        let dt = t0.elapsed().as_secs_f64();
        self.cpu += dt;
        GateScore {
            q: best.0,
            sync: best.1,
            draw: best.2,
            window: w.len() as i64,
            z: bz,
            trials: pos.len() * w.len() * dfs.len(),
            cpu: (dt * 1e4).round() / 1e4,
        }
    }

    /// Whether a frame of level `p`'s class (its levels `levels`) whose sync point a search
    /// can place anywhere in lo..hi (recording coordinates), and pass 3 up to
    /// [`RETRY_SYMBOLS`] beyond, may be there.
    pub fn admit(&mut self, p: &LevelParams, levels: &[usize], lo: i64, hi: i64) -> bool {
        if !gateable(p) {
            return true;
        }
        let per = p.period() as i64;
        let reach = RETRY_SYMBOLS * per + per / 2;
        let (lo, hi) = (lo - reach, hi + reach);
        let tol = span_tolerance(p);
        let span = frame_span(p);
        for a in &self.ctx.anchors {
            if levels.contains(&a.level) && lo - tol <= a.sync + span && a.sync + span <= hi + tol {
                self.seen.push((p.level, true, lo, true));
                return true;
            }
        }
        let step = (p.sps() / step_div(p.family)).max(1);
        let mut pos: Vec<i64> = (lo..=hi).step_by(step).collect();
        pos.extend((lo - tol..=hi + tol).step_by(step).map(|q| q - span));
        pos.sort_unstable();
        pos.dedup();
        let s = self.score(p, &pos);
        let ok = s.q > 1.5 || (s.window > 0 && s.z - (s.trials.max(1) as f64).ln() >= GATE_Z);
        self.seen.push((p.level, false, lo, ok || self.log));
        ok || self.log
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn back_inverts() {
        let s = 0x123456;
        let mut x = s;
        for _ in 0..1000 {
            x = lcg_step(x);
        }
        assert_eq!(lcg_back(x, 1000), s);
    }
}
