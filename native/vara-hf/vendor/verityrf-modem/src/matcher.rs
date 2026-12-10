//! Naming the other station's control bursts as they arrive, fast enough to answer in time:
//! the spectra, the bookkeeping and the decision.
//!
//! A control burst is one or two tones per symbol, each an FFT bin of the 2048-sample symbol
//! at 48 kHz, so a burst whose start is known to a few samples is named by the share of each
//! symbol's power that falls in a message's bins, averaged over its symbols. Each symbol's
//! spectrum is taken once per alignment around the detected onset as soon as its audio is in
//! ([`Live::advance`] says which), and every message is scored on what has arrived.
//!
//! The decision ([`Live::decide`]) is made at a message's last symbol: a complete message wins
//! when it scores at least [`THRESHOLD`] and beats, by [`MARGIN`], both every other complete
//! message and the same-length prefix of every longer message. A burst no alignment names on
//! frequency is tried again at whole-bin shifts up to ±[`SHIFTS`].

use std::cmp::Ordering;
use std::collections::HashMap;
use std::ops::Range;

pub const RATE: u32 = 48000;
/// control symbol at 48 kHz
pub const N: usize = 2048;
/// bins below this are not counted
pub const FLOOR_BIN: usize = 8;
/// nor above this
pub const TOP_BIN: usize = 160;
pub const THRESHOLD: f64 = 0.4;
pub const MARGIN: f64 = 0.15;
pub const SHIFTS: i32 = 5;

/// The alignments tried around the energy onset (samples): -256..4096 step 32.
pub fn default_offsets() -> Vec<i64> {
    (-256..4097).step_by(32).collect()
}

/// The messages a matcher may name: names with their tone sequences (sync included), each
/// symbol as two bins (bin 0 = no second tone).
#[derive(Clone, Debug)]
pub struct Book {
    pub names: Vec<String>,
    pub seqs: Vec<Vec<[usize; 2]>>,
    pub lengths: Vec<usize>,
    pub max_len: usize,
    /// per length (ascending), the indices of its messages in book order
    pub by_len: Vec<(usize, Vec<usize>)>,
}

impl Book {
    pub fn new(messages: Vec<(String, Vec<Vec<usize>>)>) -> Book {
        let mut names = Vec::new();
        let mut seqs = Vec::new();
        for (n, s) in messages {
            names.push(n);
            seqs.push(
                s.iter()
                    .map(|t| {
                        let mut p = [0usize; 2];
                        for (i, &v) in t.iter().take(2).enumerate() {
                            p[i] = v;
                        }
                        p
                    })
                    .collect::<Vec<_>>(),
            );
        }
        let mut lengths: Vec<usize> = seqs.iter().map(|s| s.len()).collect();
        lengths.sort();
        lengths.dedup();
        let max_len = *lengths.last().unwrap_or(&0);
        let by_len = lengths.iter().map(|&l| (l, (0..seqs.len()).filter(|&i| seqs[i].len() == l).collect())).collect();
        Book { names, seqs, lengths, max_len, by_len }
    }

    pub fn length(&self, i: usize) -> usize {
        self.seqs[i].len()
    }
}

/// One message's score: (score, message index, alignment offset, complete).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Score {
    pub score: f64,
    pub name: usize,
    pub offset: i64,
    pub complete: bool,
}

/// A settled burst: (message index, score, first sample, end sample).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Decision {
    pub name: usize,
    pub score: f64,
    pub start: i64,
    pub end: i64,
}

/// Per-symbol, per-alignment power shares: `frac[off][sym][bin]` (bins 0..=N/2).
#[derive(Clone, Debug)]
pub struct Fractions {
    pub n_off: usize,
    pub max_len: usize,
    pub data: Vec<f32>,
}

impl Fractions {
    pub fn new(n_off: usize, max_len: usize) -> Fractions {
        Fractions { n_off, max_len, data: vec![0.0; n_off * max_len * (N / 2 + 1)] }
    }
    pub fn row(&self, off: usize, sym: usize) -> &[f32] {
        let w = N / 2 + 1;
        let i = (off * self.max_len + sym) * w;
        &self.data[i..i + w]
    }
    pub fn row_mut(&mut self, off: usize, sym: usize) -> &mut [f32] {
        let w = N / 2 + 1;
        let i = (off * self.max_len + sym) * w;
        &mut self.data[i..i + w]
    }
}

/// Score every message of `book` on its first min(m, L) symbols over the first `n_off`
/// alignments; `shift` != 0: tones `shift` bins up, each over two adjacent bins.
pub fn score_fractions(book: &Book, frac: &Fractions, offsets: &[i64], m: usize, n_off: usize, shift: i32) -> Vec<Score> {
    let mut out = Vec::new();
    let top = (N / 2 - 1) as i64;
    for (l, idx) in &book.by_len {
        let k = (*l).min(m);
        for &j in idx {
            let t = &book.seqs[j];
            let mut best = (f32::NEG_INFINITY, 0usize);
            for o in 0..n_off {
                let mut acc = 0f32;
                for (s, pair) in t.iter().take(k).enumerate() {
                    let row = frac.row(o, s);
                    let mut sym = 0f32;
                    for &b in pair {
                        if shift == 0 {
                            sym += row[b];
                        } else if b > 0 {
                            let bb = (b as i64 + shift as i64).clamp(1, top) as usize;
                            sym += row[bb] + if bb + 1 <= N / 2 { row[bb + 1] } else { 0.0 };
                        }
                    }
                    acc += sym;
                }
                let sc = acc / k as f32;
                if sc > best.0 {
                    best = (sc, o);
                }
            }
            out.push(Score { score: best.0 as f64, name: j, offset: offsets[best.1], complete: *l <= m });
        }
    }
    out
}

/// Running sums of [`score_fractions`] kept between calls on one burst: per tone shift,
/// alignment and message, the share summed over its first 1, 2, ... symbols, in the order the
/// scores add them; filled as far as each call needs. Valid for one [`Book`] and one
/// [`Fractions`] whose rows are final once read (as [`Live`] fills them: a call for the first
/// m symbols over n alignments reads only rows already written).
#[derive(Clone, Debug)]
pub struct ScoreCache {
    n_off: usize,
    n_msg: usize,
    max_len: usize,
    /// Per shift: `sums[(off * n_msg + msg) * max_len + s]`, the sum over symbols 0..=s, and
    /// per alignment and message the symbols summed so far.
    shifts: HashMap<i32, (Vec<f32>, Vec<u8>)>,
    /// Per shift, message and symbols judged (`[msg * (max_len + 1) + symbols]`), the last best:
    /// (alignments looked at, score, alignment). Only the alignments added since are scored.
    best: HashMap<i32, Vec<(usize, f32, usize)>>,
}

impl ScoreCache {
    pub fn new(book: &Book, n_off: usize) -> ScoreCache {
        ScoreCache { n_off, n_msg: book.seqs.len(), max_len: book.max_len, shifts: HashMap::new(), best: HashMap::new() }
    }
}

/// A symbol's share of a message's tones (`shift` != 0: each tone `shift` bins up, over two
/// adjacent bins), summed as [`score_fractions`] sums it.
fn symbol_share(row: &[f32], pair: &[usize; 2], shift: i32) -> f32 {
    let top = (N / 2 - 1) as i64;
    let mut sym = 0f32;
    for &b in pair {
        if shift == 0 {
            sym += row[b];
        } else if b > 0 {
            let bb = (b as i64 + shift as i64).clamp(1, top) as usize;
            sym += row[bb] + if bb + 1 <= N / 2 { row[bb + 1] } else { 0.0 };
        }
    }
    sym
}

/// [`score_fractions`] through `cache`: the same scores, each message's sum at an alignment
/// extended by the symbols not yet added.
pub fn score_fractions_cached(book: &Book, frac: &Fractions, cache: &mut ScoreCache, offsets: &[i64], m: usize,
                              n_off: usize, shift: i32) -> Vec<Score> {
    if cache.n_msg != book.seqs.len() || cache.max_len != book.max_len || n_off > cache.n_off
        || book.max_len > u8::MAX as usize {
        return score_fractions(book, frac, offsets, m, n_off, shift);
    }
    let (n_msg, max_len, all) = (cache.n_msg, cache.max_len, cache.n_off);
    let (sums, done) = cache.shifts.entry(shift)
        .or_insert_with(|| (vec![0.0; all * n_msg * max_len], vec![0; all * n_msg]));
    let memo = cache.best.entry(shift).or_insert_with(|| vec![(0, f32::NEG_INFINITY, 0); n_msg * (max_len + 1)]);
    let mut out = Vec::new();
    for (l, idx) in &book.by_len {
        let k = (*l).min(m);
        for &j in idx {
            let t = &book.seqs[j];
            let mut best = (f32::NEG_INFINITY, 0usize);
            let mut from = 0;
            let (mn, ms, mo) = memo[j * (max_len + 1) + k];
            if mn <= n_off && mn > 0 {
                // the same symbols: the alignments judged before keep their scores
                best = (ms, mo);
                from = mn;
            }
            for o in from..n_off {
                let c = o * n_msg + j;
                let base = c * max_len;
                let mut have = done[c] as usize;
                if have < k {
                    let mut acc = if have == 0 { 0f32 } else { sums[base + have - 1] };
                    while have < k {
                        acc += symbol_share(frac.row(o, have), &t[have], shift);
                        sums[base + have] = acc;
                        have += 1;
                    }
                    done[c] = have as u8;
                }
                let sc = sums[base + k - 1] / k as f32;
                if sc > best.0 {
                    best = (sc, o);
                }
            }
            memo[j * (max_len + 1) + k] = (n_off, best.0, best.1);
            out.push(Score { score: best.0 as f64, name: j, offset: offsets[best.1], complete: *l <= m });
        }
    }
    out
}

/// The judging history: (symbols, alignments, best name, score, rival).
pub type History = Vec<(usize, usize, usize, f64, f64)>;

/// One burst being named as its audio arrives.
#[derive(Clone, Debug)]
pub struct Live {
    pub book: Book,
    pub shift: i32,
    pub onset: i64,
    pub offsets: Vec<i64>,
    /// alignments done per symbol (a prefix)
    pub filled: Vec<usize>,
    /// length -> alignments it was judged on
    pub judged: HashMap<usize, usize>,
    pub done: bool,
    pub result: Option<Decision>,
    pub history: History,
    /// The burst's shift is known: as it arrives each length is judged at `shift` only (not
    /// also on frequency), once all its alignments are in (two-bin tones name a misaligned
    /// burst too).
    pub fixed: bool,
    /// Only messages longer than this many symbols are judged or rival a decision (`reject`).
    pub longer_than: usize,
}

impl Live {
    /// `shift`: the link's last naming shift (the hint).
    pub fn new(book: Book, onset: i64, offsets: &[i64], shift: i32) -> Live {
        let mut offsets = offsets.to_vec();
        offsets.sort();
        let ml = book.max_len;
        Live { book, shift, onset, offsets, filled: vec![0; ml], judged: HashMap::new(), done: false, result: None,
               history: Vec::new(), fixed: false, longer_than: 0 }
    }

    /// Drop the decision and judge on as more alignments come in (a length is judged again
    /// only on more of them).
    pub fn undecide(&mut self) {
        self.result = None;
        self.done = false;
    }

    /// Drop the decision (the burst went on past the message's end): from now on only the
    /// messages longer than it are judged. False: there was none, or no message is longer.
    pub fn reject(&mut self) -> bool {
        let Some(d) = self.result else { return false };
        let l = self.book.length(d.name);
        if !self.book.lengths.iter().any(|&m| m > l) {
            return false;
        }
        self.longer_than = l;
        self.result = None;
        self.done = false;
        true
    }

    /// The (symbol, alignment-index range) spectra whose audio is now in the first `n_avail`
    /// samples and not yet taken; marks them taken. The caller computes each at start
    /// `onset + sym * N + offsets[o]` (a start before 0 is left at zero).
    pub fn advance(&mut self, n_avail: i64) -> Vec<(usize, Range<usize>)> {
        let mut jobs = Vec::new();
        for i in 0..self.book.max_len {
            let lim = n_avail - self.onset - ((i + 1) * N) as i64;
            let k = self.offsets.partition_point(|&o| o <= lim);
            if k <= self.filled[i] {
                if k == 0 {
                    break;
                }
                continue;
            }
            jobs.push((i, self.filled[i]..k));
            self.filled[i] = k;
        }
        jobs
    }

    fn cmp_score(&self, a: &Score, b: &Score) -> Ordering {
        a.score
            .partial_cmp(&b.score)
            .unwrap_or(Ordering::Equal)
            .then_with(|| self.book.names[a.name].cmp(&self.book.names[b.name]))
            .then_with(|| a.offset.cmp(&b.offset))
            .then_with(|| a.complete.cmp(&b.complete))
    }

    fn judge<F>(&mut self, l: usize, n_off: usize, shift: i32, scores: &mut F, hint: &mut i32) -> bool
    where
        F: FnMut(usize, usize, i32) -> Vec<Score>,
    {
        let sc = scores(l, n_off, shift);
        let comp = *sc
            .iter()
            .filter(|s| self.book.length(s.name) == l)
            .max_by(|a, b| self.cmp_score(a, b))
            .expect("a message of every judged length");
        let rival = sc.iter().filter(|s| s.name != comp.name && self.book.length(s.name) > self.longer_than).map(|s| s.score).fold(None, |m: Option<f64>, x| {
            Some(match m {
                Some(m) if m >= x => m,
                _ => x,
            })
        });
        let rival = rival.unwrap_or(0.0);
        self.history.push((l, n_off, comp.name, (comp.score * 1000.0).round() / 1000.0, (rival * 1000.0).round() / 1000.0));
        if comp.score >= THRESHOLD && comp.score >= rival + MARGIN {
            let start = self.onset + comp.offset;
            self.result = Some(Decision { name: comp.name, score: comp.score, start, end: start + (l * N) as i64 });
            self.done = true;
            *hint = shift;
            return true;
        }
        false
    }

    /// The settled burst once a message is decided, else None. `scores(m, n_off, shift)`
    /// scores every message (as [`score_fractions`]); `hint` is the link's naming shift,
    /// updated when a burst is named.
    pub fn decide<F>(&mut self, mut scores: F, hint: &mut i32) -> Option<Decision>
    where
        F: FnMut(usize, usize, i32) -> Vec<Score>,
    {
        if self.done {
            return self.result;
        }
        let lengths = self.book.lengths.clone();
        for &l in &lengths {
            let n_off = self.filled[l - 1];
            if n_off == 0 {
                break;
            }
            if l <= self.longer_than || self.judged.get(&l) == Some(&n_off) || (self.fixed && n_off < self.offsets.len()) {
                continue;
            }
            self.judged.insert(l, n_off);
            let sh = self.shift;
            if self.judge(l, n_off, sh, &mut scores, hint)
                || (sh != 0 && !self.fixed && self.judge(l, n_off, 0, &mut scores, hint))
            {
                return self.result;
            }
        }
        if self.filled.last().copied() == Some(self.offsets.len()) {
            // every alignment of the longest message seen and nothing named: the other shifts
            return self.other_shifts(&mut scores, hint);
        }
        None
    }

    /// [`Live::decide`], then, when nothing is named, the other shifts on the alignments that
    /// are in (as once every alignment of the longest message is in); the burst is done.
    pub fn finish<F>(&mut self, mut scores: F, hint: &mut i32) -> Option<Decision>
    where
        F: FnMut(usize, usize, i32) -> Vec<Score>,
    {
        if self.decide(&mut scores, hint).is_some() || self.done {
            return self.result;
        }
        self.other_shifts(&mut scores, hint)
    }

    fn other_shifts<F>(&mut self, scores: &mut F, hint: &mut i32) -> Option<Decision>
    where
        F: FnMut(usize, usize, i32) -> Vec<Score>,
    {
        let lengths = self.book.lengths.clone();
        let mut shifts: Vec<i32> = (-SHIFTS..=SHIFTS).collect();
        shifts.sort_by_key(|s| s.abs());
        for shift in shifts {
            if shift == self.shift {
                continue;
            }
            for &l in &lengths {
                let n_off = self.filled[l - 1];
                if n_off == 0 {
                    break;
                }
                if l <= self.longer_than {
                    continue;
                }
                if self.judge(l, n_off, shift, scores, hint) {
                    return self.result;
                }
            }
        }
        self.done = true;
        None
    }
}

// --- the spectra -----------------------------------------------------------------------------

/// A reusable transform for [`fractions`].
pub struct Spectra {
    /// The half-length complex FFT the real symbol is taken through.
    fft: std::sync::Arc<dyn rustfft::Fft<f64>>,
    buf: Vec<num_complex::Complex64>,
    scratch: Vec<num_complex::Complex64>,
    /// exp(-2 pi i k / N) for the counted bins.
    tw: Vec<num_complex::Complex64>,
}

impl Default for Spectra {
    fn default() -> Self {
        Spectra::new()
    }
}

impl Spectra {
    pub fn new() -> Spectra {
        let fft = rustfft::FftPlanner::<f64>::new().plan_fft_forward(N / 2);
        let scratch = vec![num_complex::Complex64::new(0.0, 0.0); fft.get_inplace_scratch_len()];
        let tw = (0..=TOP_BIN).map(|k| num_complex::Complex64::from_polar(1.0, -2.0 * std::f64::consts::PI * k as f64 / N as f64))
            .collect();
        Spectra { fft, buf: vec![num_complex::Complex64::new(0.0, 0.0); N / 2], scratch, tw }
    }

    /// Per-bin share of the power of the `N` samples from `x[start]` (bins 0..=N/2): bins
    /// below [`FLOOR_BIN`] and above [`TOP_BIN`] are not counted, the rest are divided by
    /// their sum (+1e-20), bin 0 (which stands for "no second tone") is 0. The real symbol's
    /// spectrum is taken as one complex FFT of half its length (even samples real, odd
    /// imaginary), the counted bins unpacked from it.
    pub fn fractions(&mut self, x: &[f64], start: usize, out: &mut [f64]) {
        for (b, p) in self.buf.iter_mut().zip(x[start..start + N].chunks_exact(2)) {
            *b = num_complex::Complex64::new(p[0], p[1]);
        }
        self.fft.process_with_scratch(&mut self.buf, &mut self.scratch);
        let h = N / 2;
        out.iter_mut().take(N / 2 + 1).for_each(|o| *o = 0.0);
        let mut sum = 0.0;
        for k in FLOOR_BIN..=TOP_BIN {
            let (z, zc) = (self.buf[k % h], self.buf[(h - k) % h].conj());
            let even = (z + zc) * 0.5;
            let odd = (z - zc) * num_complex::Complex64::new(0.0, -0.5);
            let v = (even + self.tw[k] * odd).norm_sqr();
            out[k] = v;
            sum += v;
        }
        let d = sum + 1e-20;
        for o in out[FLOOR_BIN..=TOP_BIN].iter_mut() {
            *o /= d;
        }
    }
}

/// Per-bin share of a symbol's power, one row of N/2 + 1 per start (see
/// [`Spectra::fractions`]).
pub fn fractions(x: &[f64], starts: &[usize]) -> Vec<Vec<f64>> {
    let mut sp = Spectra::new();
    starts
        .iter()
        .map(|&s| {
            let mut row = vec![0.0; N / 2 + 1];
            sp.fractions(x, s, &mut row);
            row
        })
        .collect()
}

impl Live {
    /// Take every (symbol, alignment) spectrum whose audio is now in `x[..n_avail]` into
    /// `frac` (`x` in the onset's coordinates; starts before 0 stay zero).
    pub fn update(&mut self, x: &[f64], n_avail: i64, frac: &mut Fractions, sp: &mut Spectra) {
        let mut row = vec![0.0; N / 2 + 1];
        for (sym, offs) in self.advance(n_avail) {
            for o in offs {
                let st = self.onset + (sym * N) as i64 + self.offsets[o];
                if st >= 0 {
                    sp.fractions(x, st as usize, &mut row);
                    for (d, &v) in frac.row_mut(o, sym).iter_mut().zip(&row) {
                        *d = v as f32;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book() -> Book {
        Book::new(vec![
            ("a".into(), vec![vec![10], vec![25]]),
            ("b".into(), vec![vec![11], vec![21]]),
            ("c".into(), vec![vec![10], vec![20], vec![30]]),
        ])
    }

    #[test]
    fn cached_scores_equal_the_direct_ones_as_the_audio_comes() {
        // symbols and alignments filled a prefix at a time, judged after each step at three
        // shifts: the cached scores are the direct ones
        let b = book();
        let offs: Vec<i64> = (0..6).map(|i| i * 32).collect();
        let mut fr = Fractions::new(offs.len(), b.max_len);
        let mut cache = ScoreCache::new(&b, offs.len());
        let mut x = 7u32;
        for m in 1..=b.max_len {
            for n_off in 1..=offs.len() {
                for o in 0..n_off {
                    for sym in 0..m {
                        if fr.row(o, sym).iter().all(|v| *v == 0.0) {
                            for v in fr.row_mut(o, sym).iter_mut() {
                                x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
                                *v = ((x >> 16) & 0x7fff) as f32 / 32768.0 / 64.0;
                            }
                        }
                    }
                }
                for shift in [0, 1, -1] {
                    assert_eq!(score_fractions_cached(&b, &fr, &mut cache, &offs, m, n_off, shift),
                               score_fractions(&b, &fr, &offs, m, n_off, shift), "m {m} n_off {n_off} shift {shift}");
                }
            }
        }
    }

    #[test]
    fn advance_is_a_prefix() {
        let mut lv = Live::new(book(), 0, &[0, 32, 64], 0);
        assert!(lv.advance(N as i64 - 1).is_empty());
        assert_eq!(lv.advance(N as i64 + 40), vec![(0, 0..2)]);
        assert_eq!(lv.advance(3 * N as i64 + 64), vec![(0, 2..3), (1, 0..3), (2, 0..3)]);
    }

    #[test]
    fn longer_prefix_holds_the_decision() {
        // a burst that is really "c": "a" and c's 2-symbol prefix tie, nothing named at 2
        let b = book();
        let offs = [0i64];
        let mut fr = Fractions::new(1, 3);
        fr.row_mut(0, 0)[10] = 1.0;
        fr.row_mut(0, 1)[20] = 1.0;
        let mut lv = Live::new(b.clone(), 0, &offs, 0);
        let mut hint = 0;
        lv.advance(2 * N as i64);
        let r = lv.decide(|m, n, s| score_fractions(&b, &fr, &offs, m, n, s), &mut hint);
        assert!(r.is_none(), "{:?} {:?}", r, lv.history);
        fr.row_mut(0, 2)[30] = 1.0;
        lv.advance(3 * N as i64);
        let r = lv.decide(|m, n, s| score_fractions(&b, &fr, &offs, m, n, s), &mut hint).unwrap();
        assert_eq!(b.names[r.name], "c");
        assert_eq!(r.end, 3 * N as i64);
    }

    #[test]
    fn a_rejected_decision_lets_the_longer_messages_decide() {
        // "a" decided on the first two symbols; the burst went on: "c" on three, "a" and "b"
        // no longer its rivals; nothing is longer than "c"
        let b = book();
        let offs = [0i64];
        let mut fr = Fractions::new(1, 3);
        fr.row_mut(0, 0)[10] = 1.0;
        fr.row_mut(0, 1)[25] = 1.0;
        let mut lv = Live::new(b.clone(), 0, &offs, 0);
        let mut hint = 0;
        lv.advance(2 * N as i64);
        let r = lv.decide(|m, n, s| score_fractions(&b, &fr, &offs, m, n, s), &mut hint).unwrap();
        assert_eq!(b.names[r.name], "a");
        // undecided: judged again only on more alignments
        lv.undecide();
        assert!(lv.decide(|m, n, s| score_fractions(&b, &fr, &offs, m, n, s), &mut hint).is_none());
        lv.result = Some(r);
        assert!(lv.reject());
        assert!(lv.decide(|m, n, s| score_fractions(&b, &fr, &offs, m, n, s), &mut hint).is_none());
        fr.row_mut(0, 2)[30] = 1.0;
        lv.advance(3 * N as i64);
        let r = lv.decide(|m, n, s| score_fractions(&b, &fr, &offs, m, n, s), &mut hint).unwrap();
        assert_eq!(b.names[r.name], "c");
        assert_eq!(r.end, 3 * N as i64);
        assert!(!lv.reject());
    }

    #[test]
    fn cached_scores_are_the_scores() {
        // random shares filled a prefix at a time, as a burst arrives: every call's scores equal
        let b = Book::new(vec![
            ("a".into(), vec![vec![10], vec![20, 30]]),
            ("b".into(), vec![vec![11], vec![21], vec![31, 41], vec![5]]),
            ("c".into(), vec![vec![12, 13], vec![22], vec![32], vec![42], vec![52], vec![62]]),
        ]);
        let offs: Vec<i64> = (0..9).map(|o| o * 32).collect();
        let mut fr = Fractions::new(offs.len(), b.max_len);
        let mut cache = ScoreCache::new(&b, offs.len());
        let mut seed = 1u32;
        let mut filled = vec![0usize; b.max_len];
        for step in 1..=offs.len() + b.max_len {
            for (sym, f) in filled.iter_mut().enumerate() {
                let want = step.saturating_sub(sym).min(offs.len());
                while *f < want {
                    for v in fr.row_mut(*f, sym).iter_mut() {
                        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                        *v = (seed >> 8) as f32 / (1u32 << 24) as f32 / 64.0;
                    }
                    *f += 1;
                }
            }
            for &l in &b.lengths {
                let n_off = filled[l - 1];
                if n_off == 0 {
                    continue;
                }
                // (as `Live::judge` asks: the first l symbols over the alignments they all have)
                let want = score_fractions(&b, &fr, &offs, l, n_off, 0);
                assert_eq!(score_fractions_cached(&b, &fr, &mut cache, &offs, l, n_off, 0), want, "{step} {l}");
                assert_eq!(score_fractions_cached(&b, &fr, &mut cache, &offs, l, n_off, 2),
                           score_fractions(&b, &fr, &offs, l, n_off, 2));
            }
        }
    }
}
