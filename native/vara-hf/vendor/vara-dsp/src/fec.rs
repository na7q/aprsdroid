//! Frame coding: CRC-16, whitening, the codeword layout, the turbo encoder and decoder.
//!
//! Soft values are log-likelihood ratios in the convention **L = log P(bit = 0) / P(bit = 1)**:
//! a positive value favours 0 and the hard decision is `L < 0`. A punctured or unknown
//! position is an LLR of 0.

use crate::tables::LevelParams;
use crate::vara_tables::Trellis as TrellisTables;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

/// Stands in for minus infinity in the trellis metrics.
pub const NEG: f64 = -1e30;
/// `turbo_decode` stops when the LLRs move by less than this, relatively.
pub const STALL_TOL: f64 = 1e-3;

// --- CRC and whitening ----------------------------------------------------------------------

/// CRC-16/GENIBUS: poly 0x1021, MSB-first, init 0xFFFF, final XOR 0xFFFF.
pub fn crc16_genibus(data: &[u8]) -> u16 {
    static TABLE: OnceLock<[u16; 256]> = OnceLock::new();
    let t = TABLE.get_or_init(|| {
        let mut t = [0u16; 256];
        for (i, e) in t.iter_mut().enumerate() {
            let mut c = (i as u16) << 8;
            for _ in 0..8 {
                c = if c & 0x8000 != 0 { (c << 1) ^ 0x1021 } else { c << 1 };
            }
            *e = c;
        }
        t
    });
    let mut crc = 0xFFFFu16;
    for &b in data {
        crc = (crc << 8) ^ t[((crc >> 8) as u8 ^ b) as usize];
    }
    crc ^ 0xFFFF
}

/// Info bits (MSB-first per byte) to bytes; a trailing partial byte is dropped.
pub fn bits_to_bytes(bits: &[i8]) -> Vec<u8> {
    bits.chunks_exact(8)
        .map(|c| c.iter().fold(0u8, |a, &b| (a << 1) | (b as u8 & 1)))
        .collect()
}

/// Bytes to bits, MSB first.
pub fn bytes_to_bits(data: &[u8]) -> Vec<i8> {
    data.iter().flat_map(|&b| (0..8).rev().map(move |i| ((b >> i) & 1) as i8)).collect()
}

/// Undo (or apply) the whitening: XOR with the PRBS from index 0.
pub fn dewhiten(bits: &[i8], prbs: &[i8]) -> Vec<i8> {
    bits.iter().zip(prbs).map(|(&b, &p)| b ^ p).collect()
}

// --- codeword layout ------------------------------------------------------------------------

/// Where each coded bit of a frame sits in the codeword.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    pub k: usize,
    pub n: usize,
    /// Length of the body, before the 12 termination bits.
    pub body: usize,
    /// `[k]` codeword position of each systematic bit.
    pub sys: Vec<usize>,
    /// `[k]` position of encoder 1's parity, `None` where punctured.
    pub p1: Vec<Option<usize>>,
    /// `[k]` position of encoder 2's parity, `None` where punctured.
    pub p2: Vec<Option<usize>>,
    /// `[3][4]` positions of x1, q1, x2, q2 per tail step.
    pub tail: [[usize; 4]; 3],
}

/// The codeword layout for one level (cached).
///
/// Rate selector 2 is the unpunctured rate-1/3 mother code (w, p1, p2 per info bit);
/// otherwise one parity bit every `rate_sel - 2` info bits, alternately from the two
/// encoders. Then 12 termination bits (x1, q1, x2, q2 per tail step), then zero fill to n.
pub fn layout(k: usize, n: usize, rate_sel: usize) -> Result<Arc<Layout>, String> {
    static CACHE: OnceLock<Mutex<HashMap<(usize, usize, usize), Arc<Layout>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(l) = cache.lock().unwrap().get(&(k, n, rate_sel)) {
        return Ok(l.clone());
    }
    let mut sys = vec![0; k];
    let mut p1 = vec![None; k];
    let mut p2 = vec![None; k];
    let mut pos = 0;
    if rate_sel == 2 {
        for i in 0..k {
            sys[i] = pos;
            p1[i] = Some(pos + 1);
            p2[i] = Some(pos + 2);
            pos += 3;
        }
    } else {
        let m = rate_sel.checked_sub(2).filter(|&m| m > 0).ok_or("bad rate selector")?;
        let mut j = 0;
        for i in 0..k {
            sys[i] = pos;
            pos += 1;
            if i % m == 0 {
                if j % 2 == 0 {
                    p1[i] = Some(pos);
                } else {
                    p2[i] = Some(pos);
                }
                pos += 1;
                j += 1;
            }
        }
    }
    let body = pos;
    let mut tail = [[0; 4]; 3];
    for (s, row) in tail.iter_mut().enumerate() {
        for (j, v) in row.iter_mut().enumerate() {
            *v = body + 4 * s + j;
        }
    }
    if body + 11 >= n {
        return Err(format!("codeword of {n} bits too short for k={k}, rate_sel={rate_sel}"));
    }
    let l = Arc::new(Layout { k, n, body, sys, p1, p2, tail });
    cache.lock().unwrap().insert((k, n, rate_sel), l.clone());
    Ok(l)
}

// --- the constituent code -------------------------------------------------------------------

/// One recursive systematic convolutional code, with the derived predecessor lists and
/// tail paths a decoder needs.
#[derive(Clone, Debug)]
pub struct Trellis {
    pub states: usize,
    /// `[state][input]` next state.
    pub next: Vec<[usize; 2]>,
    /// `[state][input]` parity bit.
    pub par: Vec<[u8; 2]>,
    /// `[state][step]` tail input.
    pub tail_in: Vec<[u8; 3]>,
    /// `[state][j]` the two predecessor states and their inputs.
    pub prev_s: Vec<[usize; 2]>,
    pub prev_b: Vec<[u8; 2]>,
    /// `[end state][step]` (input, parity) driving the encoder back to 0.
    pub tail: Vec<[[u8; 2]; 3]>,
}

impl Trellis {
    /// From the generated tables; `code_sel` 3, 4, 5 = 4, 8, 16 states (others: 8).
    pub fn new(t: &TrellisTables, code_sel: usize) -> Result<Trellis, String> {
        let sel = code_sel.wrapping_sub(3).min(2);
        let states = match code_sel {
            3 => 4,
            5 => 16,
            _ => 8,
        };
        let sel = if (3..=5).contains(&code_sel) { sel } else { 1 };
        let next: Vec<[usize; 2]> =
            (0..states).map(|s| [t.next_state[s][0][sel] as usize, t.next_state[s][1][sel] as usize]).collect();
        let par: Vec<[u8; 2]> = (0..states).map(|s| [t.parity[s][0][sel] as u8, t.parity[s][1][sel] as u8]).collect();
        let tail_in: Vec<[u8; 3]> = (0..states)
            .map(|s| [t.tail_input[s][0][sel] as u8, t.tail_input[s][1][sel] as u8, t.tail_input[s][2][sel] as u8])
            .collect();
        let mut prev: Vec<Vec<(usize, u8)>> = vec![Vec::new(); states];
        for s in 0..states {
            for b in 0..2 {
                prev[next[s][b]].push((s, b as u8));
            }
        }
        if prev.iter().any(|v| v.len() != 2) {
            return Err("trellis is not uniformly 2-input per state".into());
        }
        let prev_s = prev.iter().map(|v| [v[0].0, v[1].0]).collect();
        let prev_b = prev.iter().map(|v| [v[0].1, v[1].1]).collect();
        let mut tail = vec![[[0u8; 2]; 3]; states];
        for s0 in 0..states {
            let mut s = s0;
            for step in 0..3 {
                let x = tail_in[s0][step];
                tail[s0][step] = [x, par[s][x as usize]];
                s = next[s][x as usize];
            }
            if s != 0 {
                return Err(format!("tail from state {s0} ends in {s}, not 0"));
            }
        }
        Ok(Trellis { states, next, par, tail_in, prev_s, prev_b, tail })
    }

    /// The 8-state code every level uses (selector 4).
    pub fn default_code() -> &'static Trellis {
        static T: OnceLock<Trellis> = OnceLock::new();
        T.get_or_init(|| Trellis::new(crate::vara_tables::trellis(), 4).unwrap())
    }

    /// Parity stream and the state the encoder ends in.
    pub fn run(&self, bits: &[i8]) -> (Vec<i8>, usize) {
        let mut state = 0;
        let out = bits
            .iter()
            .map(|&b| {
                let p = self.par[state][b as usize] as i8;
                state = self.next[state][b as usize];
                p
            })
            .collect();
        (out, state)
    }
}

/// Encode whitened info bits `w` (length k) into the n-bit codeword.
pub fn encode_codeword_raw(w: &[i8], n: usize, rate_sel: usize, turbo_il: &[usize], tr: &Trellis) -> Vec<i8> {
    let lay = layout(w.len(), n, rate_sel).expect("layout");
    let (pa1, s1) = tr.run(w);
    let wi: Vec<i8> = turbo_il.iter().map(|&i| w[i]).collect();
    let (pa2, s2) = tr.run(&wi);
    let mut c = vec![0i8; n];
    for i in 0..w.len() {
        c[lay.sys[i]] = w[i];
        if let Some(p) = lay.p1[i] {
            c[p] = pa1[i];
        }
        if let Some(p) = lay.p2[i] {
            c[p] = pa2[i];
        }
    }
    for step in 0..3 {
        let [x1, q1] = tr.tail[s1][step];
        let [x2, q2] = tr.tail[s2][step];
        for (j, v) in [x1, q1, x2, q2].into_iter().enumerate() {
            c[lay.tail[step][j]] = v as i8;
        }
    }
    c
}

/// Encode whitened info bits into a level's n-bit codeword.
pub fn encode_codeword(w: &[i8], p: &LevelParams, tr: &Trellis) -> Vec<i8> {
    assert_eq!(w.len(), p.k);
    encode_codeword_raw(w, p.n, p.rate_sel, &p.turbo_il, tr)
}

// --- BCJR -----------------------------------------------------------------------------------

/// Log-MAP BCJR in the probability domain (scaled forward-backward): the a-posteriori LLR
/// per info bit. `lu` is the input-bit LLR, `lp` the parity LLR (0 where punctured),
/// `beta_end` the terminal-state metric. An output sum that underflows is floored at
/// 1e-300 (LLR capped at about ±690).
pub fn bcjr(lu: &[f64], lp: &[f64], beta_end: &[f64], tr: &Trellis) -> Vec<f64> {
    bcjr_gp(lu, &gammas(lp), beta_end, tr)
}

/// Per bit, the branch factors of an LLR `l`: `[1, exp(-|l|)]` ordered by the sign of `l`
/// (the factor of the less likely value is the exponential).
pub fn gammas(l: &[f64]) -> Vec<[f64; 2]> {
    l.iter()
        .map(|&x| {
            let h = x / 2.0;
            let e = (-2.0 * h.abs()).exp();
            if h >= 0.0 { [1.0, e] } else { [e, 1.0] }
        })
        .collect()
}

/// [`bcjr`] with the parity LLRs given as their [`gammas`].
pub fn bcjr_gp(lu: &[f64], gp: &[[f64; 2]], beta_end: &[f64], tr: &Trellis) -> Vec<f64> {
    match tr.states {
        4 => bcjr_n::<4>(lu, gp, beta_end, tr),
        8 => bcjr_n::<8>(lu, gp, beta_end, tr),
        16 => bcjr_n::<16>(lu, gp, beta_end, tr),
        _ => unreachable!("a trellis has 4, 8 or 16 states"),
    }
}

/// [`bcjr`] for an `N`-state trellis: the same operations in the same order, on fixed-size
/// state vectors, with each bit's output taken during the backward recursion.
fn bcjr_n<const N: usize>(lu: &[f64], gpv: &[[f64; 2]], beta_end: &[f64], tr: &Trellis) -> Vec<f64> {
    let k = lu.len();
    let mut ps = [[0usize; 2]; N];
    let mut pb = [[0usize; 2]; N];
    let mut pq = [[0usize; 2]; N];
    let mut nx = [[0usize; 2]; N];
    let mut par = [[0usize; 2]; N];
    for s in 0..N {
        for j in 0..2 {
            ps[s][j] = tr.prev_s[s][j];
            pb[s][j] = tr.prev_b[s][j] as usize;
            pq[s][j] = tr.par[ps[s][j]][pb[s][j]] as usize;
            nx[s][j] = tr.next[s][j];
            par[s][j] = tr.par[s][j] as usize;
        }
    }
    let g: Vec<([f64; 2], [f64; 2])> = gammas(lu).into_iter().zip(gpv.iter().copied()).collect();
    let mut alpha: Vec<[f64; N]> = Vec::with_capacity(k + 1);
    let mut a0 = [0.0f64; N];
    a0[0] = 1.0;
    alpha.push(a0);
    for i in 0..k {
        let a = alpha[i];
        let (gu, gp) = g[i];
        let mut an = [0.0f64; N];
        let mut total = 0.0;
        for s in 0..N {
            let v = a[ps[s][0]] * gu[pb[s][0]] * gp[pq[s][0]] + a[ps[s][1]] * gu[pb[s][1]] * gp[pq[s][1]];
            an[s] = v;
            total += v;
        }
        for v in an.iter_mut() {
            *v /= total;
        }
        alpha.push(an);
    }
    let top = beta_end.iter().fold(NEG, |m, &x| if x > m { x } else { m });
    let mut bn = [0.0f64; N];
    let mut total = 0.0;
    for s in 0..N {
        bn[s] = (beta_end[s] - top).exp();
        total += bn[s];
    }
    for v in bn.iter_mut() {
        *v /= total;
    }
    let mut out = vec![0.0f64; k];
    for i in (0..k).rev() {
        let a = &alpha[i];
        let (gu, gp) = g[i];
        let (mut s0, mut s1) = (0.0, 0.0);
        for s in 0..N {
            s0 += a[s] * gp[par[s][0]] * bn[nx[s][0]];
            s1 += a[s] * gp[par[s][1]] * bn[nx[s][1]];
        }
        s0 *= gu[0];
        s1 *= gu[1];
        out[i] = s0.max(1e-300).ln() - s1.max(1e-300).ln();
        let mut bi = [0.0f64; N];
        let mut total = 0.0;
        for s in 0..N {
            let v = gu[0] * gp[par[s][0]] * bn[nx[s][0]] + gu[1] * gp[par[s][1]] * bn[nx[s][1]];
            bi[s] = v;
            total += v;
        }
        for v in bi.iter_mut() {
            *v /= total;
        }
        bn = bi;
    }
    out
}

/// [`bcjr`] for any number of states.
#[cfg(test)]
fn bcjr_any(lu: &[f64], lp: &[f64], beta_end: &[f64], tr: &Trellis) -> Vec<f64> {
    let k = lu.len();
    let ns = tr.states;
    let mut alpha = vec![0.0f64; (k + 1) * ns];
    let mut beta = vec![0.0f64; (k + 1) * ns];
    let mut gu = vec![[0.0f64; 2]; k];
    let mut gp = vec![[0.0f64; 2]; k];
    for i in 0..k {
        let (hu, hp) = (lu[i] / 2.0, lp[i] / 2.0);
        let eu = (-2.0 * hu.abs()).exp();
        let ep = (-2.0 * hp.abs()).exp();
        gu[i] = if hu >= 0.0 { [1.0, eu] } else { [eu, 1.0] };
        gp[i] = if hp >= 0.0 { [1.0, ep] } else { [ep, 1.0] };
    }
    alpha[0] = 1.0;
    for i in 0..k {
        let (a, rest) = alpha.split_at_mut((i + 1) * ns);
        let a = &a[i * ns..];
        let an = &mut rest[..ns];
        let mut total = 0.0;
        for s in 0..ns {
            let [s0, s1] = tr.prev_s[s];
            let [b0, b1] = tr.prev_b[s];
            let v = a[s0] * gu[i][b0 as usize] * gp[i][tr.par[s0][b0 as usize] as usize]
                + a[s1] * gu[i][b1 as usize] * gp[i][tr.par[s1][b1 as usize] as usize];
            an[s] = v;
            total += v;
        }
        for v in an.iter_mut() {
            *v /= total;
        }
    }
    let top = beta_end.iter().fold(NEG, |m, &x| if x > m { x } else { m });
    let mut total = 0.0;
    for s in 0..ns {
        beta[k * ns + s] = (beta_end[s] - top).exp();
        total += beta[k * ns + s];
    }
    for s in 0..ns {
        beta[k * ns + s] /= total;
    }
    for i in (0..k).rev() {
        let (b, rest) = beta.split_at_mut((i + 1) * ns);
        let bi = &mut b[i * ns..];
        let bn = &rest[..ns];
        let mut total = 0.0;
        for s in 0..ns {
            let v = gu[i][0] * gp[i][tr.par[s][0] as usize] * bn[tr.next[s][0]]
                + gu[i][1] * gp[i][tr.par[s][1] as usize] * bn[tr.next[s][1]];
            bi[s] = v;
            total += v;
        }
        for v in bi.iter_mut() {
            *v /= total;
        }
    }
    (0..k)
        .map(|i| {
            let a = &alpha[i * ns..(i + 1) * ns];
            let bn = &beta[(i + 1) * ns..(i + 2) * ns];
            let (mut s0, mut s1) = (0.0, 0.0);
            for s in 0..ns {
                s0 += a[s] * gp[i][tr.par[s][0] as usize] * bn[tr.next[s][0]];
                s1 += a[s] * gp[i][tr.par[s][1] as usize] * bn[tr.next[s][1]];
            }
            s0 *= gu[i][0];
            s1 *= gu[i][1];
            s0.max(1e-300).ln() - s1.max(1e-300).ln()
        })
        .collect()
}

#[inline]
fn logaddexp2(a: f64, b: f64) -> f64 {
    let (hi, lo) = if a > b { (a, b) } else { (b, a) };
    hi + (lo - hi).exp().ln_1p()
}

/// The same log-MAP BCJR in the log domain (slower). Agrees with
/// [`bcjr`] to rounding except where [`bcjr`]'s output floor applies.
pub fn bcjr_log(lu: &[f64], lp: &[f64], beta_end: &[f64], tr: &Trellis) -> Vec<f64> {
    let k = lu.len();
    let ns = tr.states;
    let mut gamma = vec![[0.0f64; 2]; k * ns];
    for i in 0..k {
        let (hu, hp) = (lu[i] / 2.0, lp[i] / 2.0);
        for s in 0..ns {
            gamma[i * ns + s] = [
                hu + (1.0 - 2.0 * tr.par[s][0] as f64) * hp,
                -hu + (1.0 - 2.0 * tr.par[s][1] as f64) * hp,
            ];
        }
    }
    let mut alpha = vec![NEG; (k + 1) * ns];
    alpha[0] = 0.0;
    for i in 0..k {
        let mut top = NEG;
        for s in 0..ns {
            let [p0, p1] = tr.prev_s[s];
            let [b0, b1] = tr.prev_b[s];
            let a0 = alpha[i * ns + p0] + gamma[i * ns + p0][b0 as usize];
            let a1 = alpha[i * ns + p1] + gamma[i * ns + p1][b1 as usize];
            let v = logaddexp2(a0, a1);
            alpha[(i + 1) * ns + s] = v;
            top = top.max(v);
        }
        for s in 0..ns {
            alpha[(i + 1) * ns + s] -= top;
        }
    }
    let mut beta = vec![0.0; (k + 1) * ns];
    let top = beta_end.iter().fold(NEG, |m, &x| m.max(x));
    for s in 0..ns {
        beta[k * ns + s] = beta_end[s] - top;
    }
    for i in (0..k).rev() {
        let mut top = NEG;
        for s in 0..ns {
            let g = gamma[i * ns + s];
            let v = logaddexp2(g[0] + beta[(i + 1) * ns + tr.next[s][0]], g[1] + beta[(i + 1) * ns + tr.next[s][1]]);
            beta[i * ns + s] = v;
            top = top.max(v);
        }
        for s in 0..ns {
            beta[i * ns + s] -= top;
        }
    }
    (0..k)
        .map(|i| {
            let m = |s: usize, b: usize| alpha[i * ns + s] + gamma[i * ns + s][b] + beta[(i + 1) * ns + tr.next[s][b]];
            let t0 = (0..ns).map(|s| m(s, 0)).fold(NEG, f64::max);
            let t1 = (0..ns).map(|s| m(s, 1)).fold(NEG, f64::max);
            let s0: f64 = (0..ns).map(|s| (m(s, 0) - t0).exp()).sum();
            let s1: f64 = (0..ns).map(|s| (m(s, 1) - t1).exp()).sum();
            (t0 + s0.ln()) - (t1 + s1.ln())
        })
        .collect()
}

/// Terminal-state metric from the transmitted termination bits.
pub fn tail_metric(lx: &[f64; 3], lq: &[f64; 3], tr: &Trellis) -> Vec<f64> {
    let mut out = vec![0.0; tr.states];
    for step in 0..3 {
        for (s, o) in out.iter_mut().enumerate() {
            let [x, q] = tr.tail[s][step];
            *o += (1.0 - 2.0 * x as f64) * lx[step] / 2.0 + (1.0 - 2.0 * q as f64) * lq[step] / 2.0;
        }
    }
    out
}

/// The outcome of [`turbo_decode`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurboResult {
    /// The decoded whitened info bits w.
    pub bits: Vec<i8>,
    /// Turbo iterations used (0 = the systematic bits sufficed).
    pub iterations: usize,
    /// The acceptance test (CRC) passed.
    pub accepted: bool,
}

/// Decode a codeword's soft values into the whitened info bits w (explicit code parameters).
///
/// Iterative log-MAP decoding of the two constituent codes through the turbo interleaver.
/// `accept` is an optional predicate on the hard-decided bits (the frame's CRC), checked
/// after the systematic bits and after each half-iteration; the loop also stops at a fixed
/// point (two still iterations: no hard decision changed and the mean LLR change under
/// [`STALL_TOL`] of the mean |LLR|).
pub fn turbo_decode_raw(
    c_llr: &[f64],
    k: usize,
    n: usize,
    rate_sel: usize,
    perm: &[usize],
    tr: &Trellis,
    mut accept: Option<&mut dyn FnMut(&[i8]) -> bool>,
    max_iterations: usize,
) -> TurboResult {
    let lay = layout(k, n, rate_sel).expect("layout");
    let c: Vec<f64> = c_llr.iter().map(|&x| if x.is_nan() { 0.0 } else { x.clamp(-50.0, 50.0) }).collect();
    let ls: Vec<f64> = lay.sys.iter().map(|&i| c[i]).collect();
    let lp1: Vec<f64> = lay.p1.iter().map(|p| p.map_or(0.0, |i| c[i])).collect();
    let lp2: Vec<f64> = lay.p2.iter().map(|p| p.map_or(0.0, |i| c[i])).collect();
    let col = |j: usize| [c[lay.tail[0][j]], c[lay.tail[1][j]], c[lay.tail[2][j]]];
    let (gp1, gp2) = (gammas(&lp1), gammas(&lp2));
    let beta1 = tail_metric(&col(0), &col(1), tr);
    let beta2 = tail_metric(&col(2), &col(3), tr);
    let mut inverse = vec![0usize; perm.len()];
    for (i, &p) in perm.iter().enumerate() {
        inverse[p] = i;
    }
    let hard_of = |v: &[f64]| v.iter().map(|&x| (x < 0.0) as i8).collect::<Vec<i8>>();
    let mut check = |h: &[i8]| accept.as_mut().is_some_and(|f| f(h));

    let mut hard = hard_of(&ls);
    if check(&hard) {
        return TurboResult { bits: hard, iterations: 0, accepted: true };
    }
    let mut ext2 = vec![0.0; k];
    let mut prev_total: Option<Vec<f64>> = None;
    let mut still = 0;
    for it in 1..=max_iterations {
        let in1: Vec<f64> = (0..k).map(|i| ls[i] + ext2[i]).collect();
        let post1 = bcjr_gp(&in1, &gp1, &beta1, tr);
        let ext1: Vec<f64> = (0..k).map(|i| post1[i] - ls[i] - ext2[i]).collect();
        hard = hard_of(&post1);
        if check(&hard) {
            return TurboResult { bits: hard, iterations: it, accepted: true };
        }
        let in2: Vec<f64> = perm.iter().map(|&p| ls[p] + ext1[p]).collect();
        let post2 = bcjr_gp(&in2, &gp2, &beta2, tr);
        let e2p: Vec<f64> = (0..k).map(|j| post2[j] - ls[perm[j]] - ext1[perm[j]]).collect();
        ext2 = inverse.iter().map(|&j| e2p[j]).collect();
        let total: Vec<f64> = (0..k).map(|i| ls[i] + ext1[i] + ext2[i]).collect();
        hard = hard_of(&total);
        if check(&hard) {
            return TurboResult { bits: hard, iterations: it, accepted: true };
        }
        let stalled = prev_total.as_ref().is_some_and(|pt| {
            let same = pt.iter().zip(&total).all(|(a, b)| (*a < 0.0) == (*b < 0.0));
            let kf = k as f64;
            let moved = pt.iter().zip(&total).map(|(a, b)| (b - a).abs()).sum::<f64>() / kf;
            let size = total.iter().map(|x| x.abs()).sum::<f64>() / kf;
            same && moved < STALL_TOL * size
        });
        if stalled {
            still += 1;
            if still >= 2 {
                return TurboResult { bits: hard, iterations: it, accepted: false };
            }
        } else {
            still = 0;
        }
        prev_total = Some(total);
    }
    TurboResult { bits: hard, iterations: max_iterations, accepted: false }
}

/// [`turbo_decode_raw`] for one level.
pub fn turbo_decode(
    c_llr: &[f64],
    p: &LevelParams,
    tr: &Trellis,
    accept: Option<&mut dyn FnMut(&[i8]) -> bool>,
    max_iterations: usize,
) -> TurboResult {
    turbo_decode_raw(c_llr, p.k, p.n, p.rate_sel, &p.turbo_il, tr, accept, max_iterations)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tables::Tables;
    use crate::lcg24::Lcg24;

    #[test]
    fn crc_check_value() {
        assert_eq!(crc16_genibus(b"123456789"), 0xD64E);
    }

    #[test]
    fn encode_decode_clean() {
        let t = Tables::shared("2300").unwrap();
        let tr = Trellis::default_code();
        let mut r = Lcg24::new();
        for lvl in [1, 5, 10, 16] {
            let p = t.level(lvl);
            let w: Vec<i8> = (0..p.k).map(|_| (r.next_unit() < 0.5) as i8).collect();
            let c = encode_codeword(&w, p, tr);
            let llr: Vec<f64> = c.iter().map(|&b| if b == 0 { 4.0 } else { -4.0 }).collect();
            let res = turbo_decode(&llr, p, tr, None, 2);
            assert_eq!(res.bits, w, "L{lvl}");
        }
    }

    #[test]
    fn bcjr_kernels_identical() {
        let tt = crate::vara_tables::trellis();
        let mut r = Lcg24::new();
        for sel in [3, 4, 5] {
            let Ok(tr) = Trellis::new(tt, sel) else { continue };
            for scale in [0.5, 6.0, 80.0] {
                let k = 300;
                let mut lu: Vec<f64> = (0..k).map(|_| (r.next_unit() - 0.5) * scale).collect();
                let lp: Vec<f64> = (0..k).map(|i| if i % 3 == 2 { 0.0 } else { (r.next_unit() - 0.5) * scale }).collect();
                lu[7] = 0.0;
                let be: Vec<f64> = (0..tr.states).map(|_| (r.next_unit() - 0.5) * scale).collect();
                let a = bcjr(&lu, &lp, &be, &tr);
                let b = bcjr_any(&lu, &lp, &be, &tr);
                let same = a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits());
                assert!(same, "states {} scale {scale}", tr.states);
            }
        }
    }

    #[test]
    fn bcjr_domains_agree() {
        let tr = Trellis::default_code();
        let mut r = Lcg24::new();
        let lu: Vec<f64> = (0..200).map(|_| (r.next_unit() - 0.5) * 6.0).collect();
        let lp: Vec<f64> = (0..200).map(|_| (r.next_unit() - 0.5) * 6.0).collect();
        let be = vec![0.0; 8];
        let a = bcjr(&lu, &lp, &be, tr);
        let b = bcjr_log(&lu, &lp, &be, tr);
        for (x, y) in a.iter().zip(&b) {
            assert!((x - y).abs() < 1e-9, "{x} {y}");
        }
    }
}
