//! Numeric building blocks shared by the demodulators: FFTs with a cached planner, FFT
//! convolution, pairwise sums in a fixed order, medians and percentiles, window functions.
//!
//! The FFTs are `rustfft`'s. Their round-off is about 1e-15 relative per bin on power-of-two
//! lengths and about 1e-13 on long lengths with large prime factors (Bluestein); the float
//! tolerances downstream cover it.
use num_complex::Complex64;
use rustfft::{Fft, FftPlanner};
use std::sync::{Arc, Mutex, OnceLock};

/// Complex sample type of analytic signals and spectra.
pub type C64 = Complex64;

fn planner() -> &'static Mutex<FftPlanner<f64>> {
    static P: OnceLock<Mutex<FftPlanner<f64>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(FftPlanner::new()))
}

thread_local! {
    /// This thread's plans so far, by (length, inverse).
    static PLANS: std::cell::RefCell<std::collections::HashMap<(usize, bool), Arc<dyn Fft<f64>>>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

fn plan(n: usize, inverse: bool) -> Arc<dyn Fft<f64>> {
    PLANS.with(|m| {
        m.borrow_mut()
            .entry((n, inverse))
            .or_insert_with(|| {
                let mut p = planner().lock().unwrap();
                if inverse { p.plan_fft_inverse(n) } else { p.plan_fft_forward(n) }
            })
            .clone()
    })
}

/// The forward FFT plan of length `n` (shared, thread-safe).
pub fn fft_plan(n: usize) -> Arc<dyn Fft<f64>> {
    plan(n, false)
}

/// The inverse FFT plan of length `n` (unnormalised).
pub fn ifft_plan(n: usize) -> Arc<dyn Fft<f64>> {
    plan(n, true)
}

/// Whether the caller runs on a rayon pool's thread: work split over that pool there (the
/// observer's decoding threads), serial elsewhere. Results are the same either way.
#[inline]
pub fn on_pool() -> bool {
    rayon::current_thread_index().is_some()
}

/// In-place forward FFT.
pub fn fft_inplace(buf: &mut [C64]) {
    if buf.is_empty() {
        return;
    }
    fft_plan(buf.len()).process(buf);
}

/// In-place inverse FFT, normalised by 1/n.
pub fn ifft_inplace(buf: &mut [C64]) {
    let n = buf.len();
    if n == 0 {
        return;
    }
    ifft_plan(n).process(buf);
    let s = 1.0 / n as f64;
    for v in buf.iter_mut() {
        *v *= s;
    }
}

/// FFT of `x` zero-padded (or truncated) to `n` points.
pub fn fft_n(x: &[C64], n: usize) -> Vec<C64> {
    let mut b = vec![C64::new(0.0, 0.0); n];
    let m = x.len().min(n);
    b[..m].copy_from_slice(&x[..m]);
    fft_inplace(&mut b);
    b
}

/// FFT of a real sequence zero-padded to `n` points.
pub fn fft_real_n(x: &[f64], n: usize) -> Vec<C64> {
    let mut b = vec![C64::new(0.0, 0.0); n];
    for (o, &v) in b.iter_mut().zip(x.iter()) {
        o.re = v;
    }
    fft_inplace(&mut b);
    b
}

/// A length >= `n` whose FFT is fast (2^a 3^b 5^c).
pub fn fast_len(n: usize) -> usize {
    let mut best = n.next_power_of_two();
    let mut p5 = 1usize;
    while p5 < best {
        let mut p35 = p5;
        while p35 < best {
            let mut v = p35;
            while v < n {
                v *= 2;
            }
            if v < best {
                best = v;
            }
            p35 *= 3;
        }
        p5 *= 5;
    }
    best.max(1)
}

/// Full linear convolution of `a` with real taps `h`, by FFT (length a + h - 1).
pub fn convolve_full(a: &[C64], h: &[f64]) -> Vec<C64> {
    if a.is_empty() || h.is_empty() {
        return Vec::new();
    }
    let full = a.len() + h.len() - 1;
    if h.len() <= 8 || a.len() <= 8 {
        let mut out = vec![C64::new(0.0, 0.0); full];
        for (i, &av) in a.iter().enumerate() {
            for (j, &hv) in h.iter().enumerate() {
                out[i + j] += av * hv;
            }
        }
        return out;
    }
    let n = fast_len(full);
    let mut fa = fft_n(a, n);
    let hc: Vec<C64> = h.iter().map(|&v| C64::new(v, 0.0)).collect();
    let fh = fft_n(&hc, n);
    for (x, y) in fa.iter_mut().zip(fh.iter()) {
        *x *= *y;
    }
    ifft_inplace(&mut fa);
    fa.truncate(full);
    fa
}

/// The `same` convolution: the centre `a.len()` samples of the full one, starting at
/// `(h.len() - 1) / 2`.
pub fn convolve_same(a: &[C64], h: &[f64]) -> Vec<C64> {
    if a.is_empty() {
        return Vec::new();
    }
    let full = convolve_full(a, h);
    let start = (h.len() - 1) / 2;
    full[start..start + a.len()].to_vec()
}

/// The `valid` convolution: the `a.len() - h.len() + 1` samples where `h` lies inside `a`.
pub fn convolve_valid(a: &[C64], h: &[f64]) -> Vec<C64> {
    if a.len() < h.len() {
        return Vec::new();
    }
    let full = convolve_full(a, h);
    full[h.len() - 1..a.len()].to_vec()
}

/// The `same` convolution of real sequences by direct summation: `max(a.len(), v.len())`
/// samples of the full one, starting at `(a.len() + v.len() - 1 - max(a.len(), v.len())) / 2`,
/// each output summed in increasing index of `a`.
pub fn convolve_same_direct(a: &[f64], v: &[f64]) -> Vec<f64> {
    let (n, m) = (a.len(), v.len());
    if n == 0 || m == 0 {
        return Vec::new();
    }
    // each output is summed over `a`'s index whichever sequence is longer; summing over the
    // longer one instead gives the same result up to rounding
    let full_len = n + m - 1;
    let out_len = n.max(m);
    let start = (full_len - out_len) / 2;
    (start..start + out_len)
        .map(|k| {
            let mut s = 0.0;
            let lo = k.saturating_sub(m - 1);
            let hi = k.min(n - 1);
            for i in lo..=hi {
                s += a[i] * v[k - i];
            }
            s
        })
        .collect()
}

/// Pairwise summation of a contiguous run: fewer than 8 values summed in order; up to 128 in
/// 8 accumulators combined as `((r0 + r1) + (r2 + r3)) + ((r4 + r5) + (r6 + r7))`, then the
/// remainder in order; longer runs split at half (rounded down to a multiple of 8).
pub fn pairwise<T: Copy + std::ops::Add<Output = T> + Default>(a: &[T]) -> T {
    let n = a.len();
    if n < 8 {
        let mut r = T::default();
        for &v in a {
            r = r + v;
        }
        r
    } else if n <= 128 {
        let mut r = [a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7]];
        let mut i = 8;
        while i < n - n % 8 {
            for j in 0..8 {
                r[j] = r[j] + a[i + j];
            }
            i += 8;
        }
        let mut res = ((r[0] + r[1]) + (r[2] + r[3])) + ((r[4] + r[5]) + (r[6] + r[7]));
        while i < n {
            res = res + a[i];
            i += 1;
        }
        res
    } else {
        let mut n2 = n / 2;
        n2 -= n2 % 8;
        pairwise(&a[..n2]) + pairwise(&a[n2..])
    }
}

/// The sum of a contiguous run, by [`pairwise`] summation.
pub fn sum<T: Copy + std::ops::Add<Output = T> + Default>(a: &[T]) -> T {
    pairwise(a)
}

/// The mean of a contiguous run: the [`pairwise`] sum over the length (NaN when empty).
pub fn mean(a: &[f64]) -> f64 {
    if a.is_empty() {
        return f64::NAN;
    }
    pairwise(a) / a.len() as f64
}

/// Complex mean.
pub fn cmean(a: &[C64]) -> C64 {
    if a.is_empty() {
        return C64::new(f64::NAN, f64::NAN);
    }
    cdivr(pairwise(a), a.len() as f64)
}

fn sorted(v: &[f64]) -> Vec<f64> {
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    s
}

/// Linear interpolation from `a` to `b` at `t`, computed from `b` backwards when `t >= 0.5`.
fn lerp(a: f64, b: f64, t: f64) -> f64 {
    let d = b - a;
    if t >= 0.5 { b - d * (1.0 - t) } else { a + d * t }
}

/// The `q`th percentile: linear interpolation between the sorted values at positions
/// `floor(q / 100 * (n - 1))` and the next (NaN when empty).
pub fn percentile(v: &[f64], q: f64) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    let s = sorted(v);
    let pos = q / 100.0 * (s.len() - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = (lo + 1).min(s.len() - 1);
    lerp(s[lo], s[hi], pos - lo as f64)
}

/// The median: the middle element, or the mean of the two middle ones (NaN when empty).
pub fn median(v: &[f64]) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    let s = sorted(v);
    let n = s.len();
    if n % 2 == 1 { s[n / 2] } else { (s[n / 2 - 1] + s[n / 2]) / 2.0 }
}

/// The median of the values that are not NaN (NaN when there are none).
pub fn median_skip_nan(v: &[f64]) -> f64 {
    let w: Vec<f64> = v.iter().copied().filter(|x| !x.is_nan()).collect();
    median(&w)
}

/// The Hamming window of `m` points: `0.54 + 0.46 cos(pi n / (m - 1))` for n = 1 - m, 3 - m,
/// ..., m - 1 (`[1]` for m = 1).
pub fn hamming(m: usize) -> Vec<f64> {
    if m == 1 {
        return vec![1.0];
    }
    (0..m)
        .map(|i| {
            let n = 1.0 - m as f64 + 2.0 * i as f64;
            0.54 + 0.46 * (std::f64::consts::PI * n / (m - 1) as f64).cos()
        })
        .collect()
}

/// The normalised sinc: sin(pi x) / (pi x), 1 at x = 0.
pub fn sinc(x: f64) -> f64 {
    if x == 0.0 {
        1.0
    } else {
        let y = std::f64::consts::PI * x;
        y.sin() / y
    }
}

/// The argument of `z`: `atan2(im, re)`.
pub fn angle(z: C64) -> f64 {
    z.im.atan2(z.re)
}

/// The complex quotient by Smith's method, reciprocal form: with `r` the ratio of the
/// denominator's smaller part to its larger, the numerator terms are multiplied by
/// `1 / (larger + smaller * r)`.
#[inline]
pub fn cdiv(a: C64, b: C64) -> C64 {
    let (ar, ai, br, bi) = (a.re, a.im, b.re, b.im);
    let abs_br = br.abs();
    let abs_bi = bi.abs();
    if abs_br >= abs_bi {
        if abs_br == 0.0 && abs_bi == 0.0 {
            // a zero denominator gives inf/nan per component
            return C64::new(ar / abs_br, ai / abs_bi);
        }
        let rat = bi / br;
        let scl = 1.0 / (br + bi * rat);
        C64::new((ar + ai * rat) * scl, (ai - ar * rat) * scl)
    } else {
        let rat = br / bi;
        let scl = 1.0 / (bi + br * rat);
        C64::new((ar * rat + ai) * scl, (ai * rat - ar) * scl)
    }
}

/// A complex number over a real one, as [`cdiv`] with the real one as a complex.
#[inline]
pub fn cdivr(a: C64, r: f64) -> C64 {
    cdiv(a, C64::new(r, 0.0))
}

/// The complex quotient by Smith's method, division form: as [`cdiv`], but the numerator
/// terms are divided by `larger + smaller * r` (NaN for a zero denominator). The two forms
/// round differently; each caller uses the one its results are defined with.
#[inline]
pub fn cdiv_direct(a: C64, b: C64) -> C64 {
    let (ar, ai, br, bi) = (a.re, a.im, b.re, b.im);
    if br.abs() >= bi.abs() {
        if br == 0.0 {
            return C64::new(f64::NAN, f64::NAN);
        }
        let ratio = bi / br;
        let denom = br + bi * ratio;
        C64::new((ar + ai * ratio) / denom, (ai - ar * ratio) / denom)
    } else {
        let ratio = br / bi;
        let denom = br * ratio + bi;
        C64::new((ar * ratio + ai) / denom, (ai * ratio - ar) / denom)
    }
}

/// `|z|^2` as the hypot, squared.
#[inline]
pub fn abs2(z: C64) -> f64 {
    let a = z.norm();
    a * a
}

/// A complex number to a real power: `exp(y log(a))`, with `log(a) = ln|a| + i arg(a)`.
pub fn cpow_real(a: C64, y: f64) -> C64 {
    let (lr, li) = (a.norm().ln(), angle(a));
    let (re, im) = (y * lr, y * li);
    let e = re.exp();
    C64::new(e * im.cos(), e * im.sin())
}

/// Whether both parts are finite.
#[inline]
pub fn finite(z: C64) -> bool {
    z.re.is_finite() && z.im.is_finite()
}

/// `exp(-2 pi i f n / RATE)`, its argument evaluated in the order `-2 * pi * f * n / RATE`.
#[inline]
pub fn mixer(f: f64, n: f64, rate: f64) -> C64 {
    // the argument -2 pi i f n / rate is purely imaginary: only its imaginary part is formed,
    // multiplied left to right
    let arg = -2.0 * std::f64::consts::PI * f * n / rate;
    C64::new(arg.cos(), arg.sin())
}

/// `u ** (2**bits)` by repeated squaring.
#[inline]
pub fn pow2k(mut u: C64, bits: usize) -> C64 {
    for _ in 0..bits {
        u *= u;
    }
    u
}

/// The modified Bessel function of order 0.
pub fn bessel_i0(x: f64) -> f64 {
    let a = x.abs();
    if a <= 30.0 {
        let q = a * a / 4.0;
        let (mut term, mut s, mut k) = (1.0f64, 1.0f64, 1.0f64);
        loop {
            term *= q / (k * k);
            s += term;
            if term < s * 1e-17 {
                break;
            }
            k += 1.0;
        }
        s
    } else {
        let mut term = 1.0f64;
        let mut s = 1.0f64;
        for k in 1..30 {
            let kf = k as f64;
            term *= (2.0 * kf - 1.0) * (2.0 * kf - 1.0) / (kf * 8.0 * a);
            s += term;
            if term.abs() < 1e-17 * s {
                break;
            }
        }
        s * a.exp() / (2.0 * std::f64::consts::PI * a).sqrt()
    }
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// Rational-rate resampling of `x` by `up / down`, polyphase: zero insertion by `up`, a
/// Kaiser-windowed (beta 5) sinc low-pass of `20 * max(up, down) + 1` taps with cutoff
/// `1 / max(up, down)` of Nyquist, normalised by its pairwise sum and scaled by `up`, then
/// every `down`-th output, aligned so the output samples are centred on the input's
/// (`ceil(len * up / down)` of them; the input is taken as zero outside its ends).
pub fn resample_rational(x: &[f64], up: usize, down: usize) -> Vec<f64> {
    let g = gcd(up, down);
    let (up, down) = (up / g, down / g);
    if up == 1 && down == 1 {
        return x.to_vec();
    }
    let n_in = x.len();
    let n_out = (n_in * up).div_ceil(down);
    let max_rate = up.max(down);
    let half_len = 10 * max_rate;
    let numtaps = 2 * half_len + 1;
    // windowed sinc: cutoff 1 / max_rate (of Nyquist), Kaiser window beta 5, normalised to unit
    // sum
    let cutoff = 1.0 / max_rate as f64;
    let alpha = 0.5 * (numtaps - 1) as f64;
    let beta = 5.0;
    let ib = bessel_i0(beta);
    let mut h: Vec<f64> = (0..numtaps)
        .map(|i| {
            let m = i as f64 - alpha;
            let r = m / alpha;
            let w = bessel_i0(beta * (1.0 - r * r).sqrt()) / ib;
            cutoff * sinc(cutoff * m) * w
        })
        .collect();
    let s = pairwise(&h);
    for v in h.iter_mut() {
        *v = *v / s * up as f64;
    }
    resample_with(x, &h, half_len, up, down, n_out)
}

/// [`resample_rational`] with the filter `h` (`half_len` either side of its centre): the filter
/// is preceded by `lead_zeros` zeros so its centre falls on an output, and the first
/// `lead_outputs` outputs (before the input's first sample) are skipped.
fn resample_with(x: &[f64], h: &[f64], half_len: usize, up: usize, down: usize, n_out: usize) -> Vec<f64> {
    let n_in = x.len();
    let lead_zeros = down - half_len % down;
    let lead_outputs = (half_len + lead_zeros) / down;
    let mut hp = vec![0.0; lead_zeros];
    hp.extend_from_slice(h);
    let out_len = |lh: usize| ((n_in - 1) * up + lh - 1) / down + 1;
    while out_len(hp.len()) < n_out + lead_outputs {
        hp.push(0.0);
    }
    // y[k] = sum_j hp[j] * u[k * down - j], u the input upsampled by `up` (zeros between)
    if up == 1 {
        // decimation: the same sums in the same order over the taps that meet the input, split
        // over the current pool's threads when on one
        let hl = hp.len();
        let one = |k: usize| {
            let t = k * down;
            let jmax = t.min(hl - 1);
            let jmin = (t + 1).saturating_sub(n_in);
            let mut acc = 0.0;
            if jmin <= jmax {
                for (h, v) in hp[jmin..=jmax].iter().zip(x[t - jmax..=t - jmin].iter().rev()) {
                    acc += h * v;
                }
            }
            acc
        };
        let ks = lead_outputs..lead_outputs + n_out;
        if on_pool() && n_out >= 8192 {
            use rayon::prelude::*;
            return ks.into_par_iter().with_min_len(2048).map(one).collect();
        }
        return ks.map(one).collect();
    }
    (lead_outputs..lead_outputs + n_out).map(|k| poly_sum(&hp, x, up, down, k)).collect()
}

/// [`resample_rational`]'s output `k`: the taps `hp` over the input upsampled by `up` at `k * down`.
fn poly_sum(hp: &[f64], x: &[f64], up: usize, down: usize, k: usize) -> f64 {
    let t = k * down;
    let mut acc = 0.0;
    let jmax = t.min(hp.len() - 1);
    let mut j = t % up;
    while j <= jmax {
        let i = (t - j) / up;
        if i < x.len() {
            acc += hp[j] * x[i];
        }
        j += up;
    }
    acc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles() {
        let v = [5.0, 1.0, 3.0, 2.0, 4.0];
        assert_eq!(percentile(&v, 50.0), 3.0);
        assert!((percentile(&v, 5.0) - 1.2).abs() < 1e-12);
        assert_eq!(median(&[1.0, 2.0, 3.0, 4.0]), 2.5);
    }

    #[test]
    fn resampling() {
        // known outputs of the polyphase resampler on sin(0.01 n^2), n < 203
        let x: Vec<f64> = (0..203).map(|n| (0.01 * (n * n) as f64).sin()).collect();
        let y = resample_rational(&x, 1, 4);
        assert_eq!(y.len(), 51);
        for (i, w) in [(0, 0.0023923086769841897), (1, 0.15619034964197695), (7, 1.0328929272409475), (25, -0.0002411667183691829), (50, 0.017965334989932386)] {
            assert!((y[i] - w).abs() < 1e-12, "{i}: {} vs {w}", y[i]);
        }
        let y = resample_rational(&x, 3, 2);
        assert_eq!(y.len(), 305);
        for (i, w) in [(1, 0.004167129469344376), (7, 0.21574630496417685), (100, 0.4457414182651252), (304, -0.3273893677179348)] {
            assert!((y[i] - w).abs() < 1e-12, "{i}: {} vs {w}", y[i]);
        }
    }

    #[test]
    fn decimation_sums_as_the_general_path() {
        // the decimating path (and its pool split) gives every output bit for bit as the
        // general sum over the upsampled input does
        let x: Vec<f64> = (0..60_000i64).map(|n| (0.0007 * (n * n % 9973) as f64).sin() + 1e-3 * (n % 17) as f64).collect();
        let h: Vec<f64> = (0..81).map(|i| ((i as f64 - 40.0) * 0.21).sin() / (1.0 + (i as f64 - 40.0).abs())).collect();
        let mut hp = vec![0.0; 4 - 40 % 4];
        hp.extend_from_slice(&h);
        for n in [5usize, 100, 60_000] {
            let xs = &x[..n];
            let n_out = n.div_ceil(4);
            let pre = (40 + 4 - 40 % 4) / 4;
            let mut hpl = hp.clone();
            while ((n - 1) + hpl.len() - 1) / 4 + 1 < n_out + pre {
                hpl.push(0.0);
            }
            let want: Vec<u64> = (pre..pre + n_out).map(|k| poly_sum(&hpl, xs, 1, 4, k).to_bits()).collect();
            let got: Vec<u64> = resample_with(xs, &h, 40, 1, 4, n_out).iter().map(|v| v.to_bits()).collect();
            assert_eq!(got, want, "{n}");
            let pool = rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap();
            let got: Vec<u64> = pool.install(|| resample_with(xs, &h, 40, 1, 4, n_out)).iter().map(|v| v.to_bits()).collect();
            assert_eq!(got, want, "{n} on a pool");
        }
    }

    #[test]
    fn convolution() {
        let a: Vec<C64> = (0..50).map(|i| C64::new(i as f64, -(i as f64) * 0.5)).collect();
        let h: Vec<f64> = (0..17).map(|i| (i as f64 * 0.3).sin()).collect();
        let f = convolve_full(&a, &h);
        for k in 0..f.len() {
            let mut s = C64::new(0.0, 0.0);
            for j in 0..h.len() {
                if k >= j && k - j < a.len() {
                    s += a[k - j] * h[j];
                }
            }
            assert!((s - f[k]).norm() < 1e-9);
        }
        assert_eq!(fast_len(1000), 1000);
        assert_eq!(fast_len(1001), 1024);
    }
}
