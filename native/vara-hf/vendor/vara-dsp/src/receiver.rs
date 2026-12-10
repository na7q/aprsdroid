//! The burst receiver: one stretch of analytic audio believed to hold a frame, decoded at
//! whichever level the CRC accepts.
//!
//! A burst is offered to every *detector class* whose frame length could fit it; a class is a
//! set of levels that share one waveform (family, carriers, constellation, frame width), so
//! one score and one set of filtered basebands serve them all. Inside a class each level is
//! demodulated with its own pilot mask and decoded on its own; the CRC decides.
//!
//! [`Receiver::decode_burst`] spends its effort in passes: the class the burst's length names
//! first with no turbo iterations ([`Receiver::fit_first`]); every candidate with no
//! iterations; every candidate at full effort; the timing retries (a grid of shifts, then the
//! start scan's runners-up) without and then with iterations; and, when nothing decoded, a
//! wide search with relaxed length windows. [`Receiver::deadline`] bounds the retries,
//! [`Receiver::prefer`] puts predicted levels first, and a preamble gate
//! ([`crate::preamble::Gate`]) can keep classes out of a search.
use crate::demod;
use crate::fec::Trellis;
use crate::frames::{decode_frame, Frame};
use crate::numeric::C64;
use crate::preamble::Gate;
use crate::tables::{Family, LevelParams, Tables, RATE};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Levels that share one waveform, so one detector score covers them all.
#[derive(Clone, Debug, PartialEq)]
pub struct DetectClass {
    pub family: Family,
    /// Level numbers, in level order.
    pub levels: Vec<usize>,
}

impl DetectClass {
    /// The class's first level.
    pub fn p<'a>(&self, t: &'a Tables) -> &'a LevelParams {
        t.level(self.levels[0])
    }

    /// `"psk 3c 2b W=376 L[5]"`.
    pub fn describe(&self, t: &Tables) -> String {
        let p = self.p(t);
        let lv: Vec<String> = self.levels.iter().map(|l| l.to_string()).collect();
        format!("{} {}c {}b W={} L[{}]", self.family.as_str(), p.carriers, p.bits, p.width, lv.join(", "))
    }
}

/// A slice of the audio around one burst, shifted by `df` Hz. Positions inside it are relative
/// to its first sample, which is sample `origin` of the audio handed to the receiver.
#[derive(Clone, Debug)]
pub struct View {
    pub origin: usize,
    pub df: f64,
    pub z: Arc<Vec<C64>>,
    pub x: Arc<Vec<f64>>,
    pub b0: i64,
    pub b1: i64,
    /// The coarse stage's corrected view.
    pub coarse: bool,
}

/// What a candidate places: its view and the timing found in it (`start` for FSK and OFDM,
/// `off` into the basebands for PSK), the basebands and their first sample `lo` (PSK), and
/// the start scan's runners-up.
#[derive(Clone, Debug)]
pub struct Context {
    pub view: View,
    pub start: Option<i64>,
    pub off: Option<i64>,
    pub lo: i64,
    pub bands: Option<Arc<Vec<Vec<C64>>>>,
    pub alts: Vec<i64>,
}

impl Context {
    fn new(view: View) -> Self {
        Context { view, start: None, off: None, lo: 0, bands: None, alts: Vec::new() }
    }

    /// The frequency correction of the candidate's view, Hz.
    pub fn df(&self) -> f64 {
        self.view.df
    }
}

/// One detector class placed in one view of a burst.
#[derive(Clone, Debug)]
pub struct Candidate {
    /// Unique per candidate (the soft-value cache is keyed on it).
    pub id: usize,
    pub score: f64,
    pub cls: DetectClass,
    pub context: Context,
}

/// A decoded frame and where its candidate put it.
#[derive(Clone, Debug)]
pub struct RxFrame {
    pub frame: Frame,
    /// The sync point in the audio's coordinates: the first preamble symbol (FSK), grid column
    /// 0's sample (PSK) or symbol period (OFDM).
    pub sync: i64,
    /// The candidate's context, when [`Receiver::keep_view`] is set.
    pub view: Option<Context>,
}

/// Which spans pass 3 (the timing retries) runs in: here and in the wide fallback, here
/// only, or nowhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Retry {
    All,
    Own,
    None,
}

/// Decodes VARA HF transmissions of one bandwidth mode.
pub struct Receiver {
    pub tables: &'static Tables,
    pub trellis: &'static Trellis,
    pub max_iterations: usize,
    pub max_candidates: usize,
    pub afc: bool,
    /// An extra view at this offset, Hz.
    pub df_hint: Option<f64>,
    /// Where sample 0 of the audio handed in sits in the recording (the mixer's phase).
    pub origin: i64,
    /// The detector classes searched (all of the mode's by default).
    pub classes: Vec<DetectClass>,
    /// Keep each frame's candidate context (`RxFrame::view`).
    pub keep_view: bool,
    /// A time after which the retry passes stop and the burst counts as failed.
    pub deadline: Option<Instant>,
    /// Predicted levels, tried first.
    pub prefer: Vec<usize>,
    /// The preamble gate in force for a search, if any.
    pub gate: Option<Gate>,
    /// Try the class the burst's length names first.
    pub fit_first_on: bool,
    /// How much worse than the best fit a wide-search class may be, samples ([`WIDE_MARGIN`]
    /// by default; a search window sets its own length).
    pub wide_margin: i64,
    /// Every [`Receiver::decode_burst`] stops after pass 2, as `cheap` does.
    pub cheap_only: bool,
    /// The detector searches, pass 2 and the timing retries try their candidates on the
    /// current rayon pool's threads (the frame found is the same: the first CRC-good one in
    /// order; under a deadline, the first among those tried before it).
    pub parallel: bool,
    soft_cache: Mutex<HashMap<(usize, usize), Option<Arc<Vec<f64>>>>>,
    coarse: Arc<Mutex<HashMap<Vec<u64>, f64>>>,
    next_id: usize,
}

/// The detector floors of a clean signal, per family (informational; nothing is excluded on them).
pub const THRESHOLD: [(Family, f64); 3] = [(Family::Fsk, 0.70), (Family::Psk, 0.50), (Family::Ofdm, 0.50)];
/// A score bound for pass 3 (no pass applies it).
pub const EFFORT_SCORE: f64 = 0.50;
/// Signal kept either side of a burst in a view, samples.
pub const VIEW_MARGIN: usize = 16384;
/// How much worse than the best fit a wide-search class may be, samples.
pub const WIDE_MARGIN: i64 = (1.5 * RATE) as i64;
/// Samples a trimmed re-segmented piece is widened by on retry.
pub const RECUT_PAD: usize = 2048;
/// The same retry on recordings with a noise floor.
pub const NOISY_PAD: usize = 12288;
/// Percentiles of `demod::resegment`'s threshold.
pub const RESEG_PERCENTILES: (f64, f64) = (15.0, 85.0);

impl Receiver {
    /// A pre-2027 receiver of mode `"500"`, `"2300"` or `"2750"` (12 turbo iterations, 32
    /// candidates).
    pub fn new(mode: &str) -> Result<Receiver, String> {
        Self::with_iterations(mode, 12)
    }

    /// A pre-2027 receiver with its own iteration limit.
    pub fn with_iterations(mode: &str, max_iterations: usize) -> Result<Receiver, String> {
        Self::with_set(mode, crate::table_set::TableSet::Pre2027, max_iterations)
    }

    /// A receiver of table set `set` with its own iteration limit.
    pub fn with_set(mode: &str, set: crate::table_set::TableSet, max_iterations: usize) -> Result<Receiver, String> {
        let tables = Tables::shared_in(mode, set)?;
        let mut r = Receiver {
            tables,
            trellis: Trellis::default_code(),
            max_iterations,
            max_candidates: 32,
            afc: true,
            df_hint: None,
            origin: 0,
            classes: Vec::new(),
            keep_view: false,
            deadline: None,
            prefer: Vec::new(),
            gate: None,
            fit_first_on: true,
            wide_margin: WIDE_MARGIN,
            cheap_only: false,
            parallel: false,
            soft_cache: Mutex::new(HashMap::new()),
            coarse: Arc::new(Mutex::new(HashMap::new())),
            next_id: 0,
        };
        r.classes = r.detector_classes();
        Ok(r)
    }

    /// The mode's detector classes, in order of their first level.
    pub fn detector_classes(&self) -> Vec<DetectClass> {
        let mut keys: Vec<Vec<i64>> = Vec::new();
        let mut out: Vec<DetectClass> = Vec::new();
        for p in self.tables.levels(None) {
            let mut key = vec![
                p.family as i64,
                p.bits as i64,
                p.carriers as i64,
                p.width as i64,
                p.data_syms as i64,
                p.n as i64,
                p.sps() as i64,
                p.pre as i64,
                p.base as i64,
                p.span as i64,
                p.spacing as i64,
            ];
            key.extend(p.freqs.iter().map(|f| (f * 1000.0).round_ties_even() as i64));
            match keys.iter().position(|k| *k == key) {
                Some(i) => out[i].levels.push(p.level),
                None => {
                    keys.push(key);
                    out.push(DetectClass { family: p.family, levels: vec![p.level] });
                }
            }
        }
        out
    }

    /// The mode's classes that hold any of `levels`, each cut down to those levels.
    pub fn classes_for(&self, levels: &[usize]) -> Vec<DetectClass> {
        self.detector_classes()
            .into_iter()
            .filter_map(|c| {
                let keep: Vec<usize> = c.levels.iter().copied().filter(|l| levels.contains(l)).collect();
                (!keep.is_empty()).then_some(DetectClass { family: c.family, levels: keep })
            })
            .collect()
    }

    fn id(&mut self) -> usize {
        self.next_id += 1;
        self.next_id
    }

    /// Timing shifts pass 3 retries, nearest first (`step` = symbol period): sub-symbol
    /// fractions (`divisions` per symbol, half a symbol either way) and whole symbols ±1, ±2.
    pub fn retry_offsets(step: usize, divisions: usize) -> Vec<i64> {
        let unit = (step / divisions).max(1) as i64;
        let reach = (divisions / 2) as i64;
        let step = step as i64;
        let mut out = Vec::new();
        for k in 1..=reach {
            for sign in [1, -1] {
                out.push(sign * k * unit);
            }
        }
        out.extend([step, -step, 2 * step, -2 * step]);
        out.sort_by_key(|v| v.abs());
        let mut seen = Vec::new();
        out.into_iter()
            .filter(|&k| {
                if k == 0 || seen.contains(&k) {
                    false
                } else {
                    seen.push(k);
                    true
                }
            })
            .collect()
    }

    /// The start scan's other well-separated maxima, best first: at most `keep`, each at least
    /// `apart` from the chosen one and from each other.
    pub fn scan_peaks(offs: &[i64], scores: &[f64], chosen: usize, apart: i64, keep: usize) -> Vec<i64> {
        let mut order: Vec<usize> = (0..scores.len()).collect();
        order.sort_by(|&a, &b| (-scores[a]).partial_cmp(&-scores[b]).unwrap_or(std::cmp::Ordering::Equal));
        let mut out = Vec::new();
        let mut taken = vec![offs[chosen]];
        for j in order {
            let v = offs[j];
            if taken.iter().all(|t| (v - t).abs() >= apart) {
                out.push(v);
                taken.push(v);
                if out.len() >= keep {
                    break;
                }
            }
        }
        out
    }

    // --- detection ---------------------------------------------------------------------------

    fn shifted(&self, z: &[C64], lo: usize, hi: usize, df: f64, b0: usize, b1: usize) -> View {
        let zc = demod::shift(&z[lo..hi], df, lo as i64 + self.origin);
        let x = demod::real(&zc);
        View {
            origin: lo,
            df,
            z: Arc::new(zc),
            x: Arc::new(x),
            b0: b0 as i64 - lo as i64,
            b1: b1 as i64 - lo as i64,
            coarse: false,
        }
    }

    fn reshift(&self, z: &[C64], v: &View, df: f64, b0: usize, b1: usize) -> View {
        self.shifted(z, v.origin, v.origin + v.z.len(), df, b0, b1)
    }

    fn span_of(&self, z: &[C64], b0: usize, b1: usize) -> (usize, usize) {
        (b0.saturating_sub(VIEW_MARGIN), (b1 + VIEW_MARGIN).min(z.len()))
    }

    /// The coarse stage's offset for a PSK or OFDM level over b0..b1 (0 inside the deadband),
    /// kept per span and carrier set.
    pub fn coarse_offset(&mut self, z: &[C64], b0: usize, b1: usize, p: &LevelParams) -> f64 {
        let mut key = vec![
            b0 as u64,
            b1 as u64,
            z.len() as u64,
            z[b0].re.to_bits(),
            z[b0].im.to_bits(),
            z[b1 - 1].re.to_bits(),
            z[b1 - 1].im.to_bits(),
            p.family as u64,
            p.sps() as u64,
            p.period() as u64,
            p.carriers as u64,
        ];
        if p.family == Family::Psk {
            key.extend(p.freqs[..p.carriers.min(p.freqs.len())].iter().map(|f| (f * 1000.0).round_ties_even() as u64));
        } else {
            key.push(p.rows[0] as u64);
            key.push(p.rows[p.rows.len() - 1] as u64);
        }
        if let Some(&v) = self.coarse.lock().unwrap().get(&key) {
            return v;
        }
        let df = if p.family == Family::Psk { demod::psk_coarse(z, b0, b1, p) } else { demod::ofdm_coarse(z, b0, b1, p) };
        let v = if df.abs() >= demod::AFC_DEADBAND { df } else { 0.0 };
        let mut c = self.coarse.lock().unwrap();
        if c.len() > 4096 {
            c.clear();
        }
        c.insert(key, v);
        v
    }

    /// The burst corrected by its coarse offset for level `p`.
    pub fn view(&mut self, z: &[C64], b0: usize, b1: usize, p: &LevelParams) -> View {
        let (lo, hi) = self.span_of(z, b0, b1);
        let df = if self.afc { self.coarse_offset(z, b0, b1, p) } else { 0.0 };
        self.shifted(z, lo, hi, df, b0, b1)
    }

    /// The views of one burst worth scoring: uncorrected, coarse-corrected (when the coarse
    /// stage reads an offset) and at [`Receiver::df_hint`].
    pub fn views(&mut self, z: &[C64], b0: usize, b1: usize, p: &LevelParams) -> Vec<View> {
        let (lo, hi) = self.span_of(z, b0, b1);
        let plain = self.shifted(z, lo, hi, 0.0, b0, b1);
        if !self.afc {
            return vec![plain];
        }
        let mut corrected = self.view(z, b0, b1, p);
        let mut out = vec![plain];
        if corrected.df != 0.0 {
            corrected.coarse = true;
            out.push(corrected);
        }
        if let Some(h) = self.df_hint {
            out.push(self.shifted(z, lo, hi, h, b0, b1));
        }
        out
    }

    fn admit(&mut self, cls: &DetectClass, lo: i64, hi: i64) -> bool {
        let origin = self.origin;
        let levels = cls.levels.clone();
        let p = cls.p(self.tables);
        match self.gate.as_mut() {
            None => true,
            Some(g) => g.admit(p, &levels, lo + origin, hi + origin),
        }
    }

    fn fsk_candidates(
        &mut self,
        z: &[C64],
        b0: usize,
        b1: usize,
        wide: bool,
        budget: Option<i64>,
        classes: &[DetectClass],
    ) -> Vec<Candidate> {
        let mut out = Vec::new();
        let span = b1 as i64 - b0 as i64;
        for cls in classes.iter().filter(|c| c.family == Family::Fsk) {
            let p = cls.p(self.tables);
            let sps = p.sps() as i64;
            let n = (p.fsk_symbols() * p.sps()) as i64;
            if wide {
                if !(0 <= span - n && span - n <= budget.unwrap_or(0)) {
                    continue;
                }
            } else if !(-3 * sps <= span - n && span - n <= 12 * sps) {
                continue;
            }
            let mut dfs = vec![0.0];
            let mut mine: Vec<Candidate> = Vec::new();
            let mut di = 0;
            while di < dfs.len() {
                let df = dfs[di];
                di += 1;
                let (lo, hi) = self.span_of(z, b0, b1);
                let mut v = self.shifted(z, lo, hi, df, b0, b1);
                let (s0, s1) = (v.b0, v.b1);
                let excess = 0.max((s1 - s0) - n);
                let slack = if wide { excess.max(12 * sps) } else { excess.min(4 * sps) };
                let sts: Vec<i64> = (0.max(s0 - sps)..s0 + slack + 2 * sps).step_by(8).collect();
                if sts.is_empty() {
                    continue;
                }
                let sc = demod::fsk_conc_scan(&v.x, &sts, p);
                let (mut conc, mut start) = (sc[0], sts[0]);
                for (&c, &st) in sc.iter().zip(sts.iter()).skip(1) {
                    if c > conc || (c == conc && st > start) {
                        conc = c;
                        start = st;
                    }
                }
                let am = argmax(&sc);
                let alts = Self::scan_peaks(&sts, &sc, am, sps / 2, 6);
                let fine_st: Vec<i64> = (0.max(start - 8)..start + 9).collect();
                for (st, c) in fine_st.iter().zip(demod::fsk_conc_scan(&v.x, &fine_st, p)) {
                    if c > conc {
                        conc = c;
                        start = *st;
                    }
                }
                if self.afc {
                    let fine = demod::fsk_offset(&v.x, start, p);
                    if fine.abs() > 0.05 {
                        let trial = self.reshift(z, &v, v.df + fine, b0, b1);
                        let fine_st: Vec<i64> = (0.max(start - 8)..start + 9).collect();
                        let tsc = demod::fsk_conc_scan(&trial.x, &fine_st, p);
                        let (mut tc, mut tstart) = (tsc[0], fine_st[0]);
                        for (&c, &st) in tsc.iter().zip(fine_st.iter()).skip(1) {
                            if c > tc || (c == tc && st > tstart) {
                                tc = c;
                                tstart = st;
                            }
                        }
                        if tc > conc {
                            v = trial;
                            start = tstart;
                        }
                    }
                }
                let score = demod::fsk_score(&v.x, start, p, &self.tables.symbol_map);
                let rel = if self.afc && df == 0.0 { Some(demod::fsk_coarse(&v.z, start, p)) } else { None };
                let vdf = v.df;
                let mut ctx = Context::new(v);
                ctx.start = Some(start);
                ctx.alts = alts;
                let id = self.id();
                mine.insert(0, Candidate { id, score, cls: cls.clone(), context: ctx });
                if let Some(rel) = rel {
                    if rel.abs().min((vdf + rel).abs()) >= demod::AFC_DEADBAND {
                        dfs.push(vdf + rel);
                    }
                }
            }
            out.extend(mine);
        }
        out
    }

    #[allow(clippy::type_complexity)]
    fn psk_search(&self, v: &View, p: &LevelParams, wide: bool) -> PskGot {
        let sps = p.sps() as i64;
        let (s0, s1) = (v.b0, v.b1);
        let excess = 0.max((s1 - s0) - (p.frame_symbols() * p.sps()) as i64);
        let slack = if wide { excess.max(40 * sps) } else { excess.min(4 * sps) };
        let lo = 0.max(s0 - 4 * sps);
        let hi = (v.x.len() as i64).min(s0 + (p.width as i64 + 32) * sps + slack);
        let bands = demod::psk_bands(&v.x, lo as usize, hi.max(lo) as usize, p);
        let offs: Vec<i64> = (5 * sps..14 * sps + slack).map(|o| o + (s0 - lo)).collect();
        let scores = demod::psk_scan(&bands, &offs, p, &self.tables.scr13);
        let i = argmax(&scores);
        PskGot { score: scores[i], i, offs, scores, bands: Arc::new(bands), lo }
    }

    fn psk_hyps(&mut self, z: &[C64], b0: usize, b1: usize, p: &LevelParams, got: &PskGot, v: &View) -> Vec<(f64, Context)> {
        let sps = p.sps() as i64;
        let off = got.offs[got.i];
        let mut c0 = Context::new(v.clone());
        c0.bands = Some(got.bands.clone());
        c0.off = Some(off);
        c0.lo = got.lo;
        c0.alts = Self::scan_peaks(&got.offs, &got.scores, got.i, sps / 2, 6);
        let hyps = vec![(got.scores[got.i], c0)];
        if !self.afc {
            return hyps;
        }
        let fine = demod::psk_offset(&got.bands, off, p, &self.tables.scr13);
        if fine.abs() <= 0.05 {
            return hyps;
        }
        let step = RATE / p.sps() as f64 / p.points.len() as f64;
        let mut dfs = vec![fine];
        if v.coarse && fine.abs() > step / 4.0 {
            dfs.push(fine - fine.signum() * step);
        }
        let me = &*self;
        let trial_at = |f: &f64| {
            let trial = me.reshift(z, v, v.df + f, b0, b1);
            let hi = got.lo as usize + got.bands[0].len();
            let tbands = demod::psk_bands(&trial.x, got.lo as usize, hi, p);
            let tscores = demod::psk_scan(&tbands, &got.offs, p, &me.tables.scr13);
            (trial, tbands, tscores)
        };
        let made: Vec<(View, Vec<Vec<C64>>, Vec<f64>)> = if self.parallel && dfs.len() > 1 && crate::numeric::on_pool() {
            use rayon::prelude::*;
            dfs.par_iter().with_max_len(1).map(trial_at).collect()
        } else {
            dfs.iter().map(trial_at).collect()
        };
        let mut trials = Vec::new();
        for (trial, tbands, tscores) in made {
            let j = argmax(&tscores);
            if v.coarse || tscores[j] > got.scores[got.i] {
                let alts = Self::scan_peaks(&got.offs, &tscores, j, sps / 2, 6);
                let mut c = Context::new(trial);
                c.bands = Some(Arc::new(tbands));
                c.off = Some(got.offs[j]);
                c.lo = got.lo;
                c.alts = alts;
                trials.push((tscores[j], c));
            }
        }
        trials.extend(hyps);
        trials
    }

    fn psk_candidates(
        &mut self,
        z: &[C64],
        b0: usize,
        b1: usize,
        wide: bool,
        budget: Option<i64>,
        classes: &[DetectClass],
    ) -> Vec<Candidate> {
        let mut out = Vec::new();
        let span = b1 as i64 - b0 as i64;
        for cls in classes.iter().filter(|c| c.family == Family::Psk) {
            let p = cls.p(self.tables);
            let sps = p.sps() as i64;
            let n = (p.frame_symbols() * p.sps()) as i64;
            let w = p.width as i64;
            if wide {
                if !(0 <= span - n && span - n <= budget.unwrap_or(0)) {
                    continue;
                }
            } else if !(w - 25 <= span.div_euclid(sps) && span.div_euclid(sps) <= w + 40) {
                continue;
            }
            if self.gate.is_some() {
                let excess = 0.max(span - n);
                let slack = if wide { excess.max(40 * sps) } else { excess.min(4 * sps) };
                if !self.admit(cls, b0 as i64 + 5 * sps, b0 as i64 + 14 * sps + slack) {
                    continue;
                }
            }
            let views = self.views(z, b0, b1, p);
            let seen: Vec<PskGot> = if self.parallel && views.len() > 1 && crate::numeric::on_pool() {
                use rayon::prelude::*;
                let me = &*self;
                views.par_iter().with_max_len(1).map(|v| me.psk_search(v, p, wide)).collect()
            } else {
                views.iter().map(|v| self.psk_search(v, p, wide)).collect()
            };
            let mut bi = 0;
            for i in 1..seen.len() {
                if seen[i].score > seen[bi].score {
                    bi = i;
                }
            }
            let mut hyps = self.psk_hyps(z, b0, b1, p, &seen[bi], &views[bi]);
            for (i, (got, v0)) in seen.iter().zip(views.iter()).enumerate() {
                if v0.coarse && i != bi && hyps.iter().all(|(_, c)| (c.view.df - v0.df).abs() >= 1.0) {
                    let more = self.psk_hyps(z, b0, b1, p, got, v0);
                    hyps.extend(more);
                }
            }
            for (s, c) in hyps {
                let id = self.id();
                out.push(Candidate { id, score: s, cls: cls.clone(), context: c });
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn ofdm_fine(
        &mut self,
        z: &[C64],
        b0: usize,
        b1: usize,
        p: &LevelParams,
        cls: &DetectClass,
        mut score: f64,
        start: i64,
        mut v: View,
    ) -> Candidate {
        let scr = self.tables.ofdm_scrambling(p);
        let comb = if p.bits >= 4 { Some(self.tables.comb_reference(p)) } else { None };
        if self.afc {
            let fine = demod::ofdm_offset(&v.z, start, p, &scr, comb.as_deref());
            let step = RATE / p.period() as f64 / (if p.bits < 4 { p.points.len() } else { 8 }) as f64;
            let ks: &[i64] = if v.coarse { &[0] } else { &[0, 1, -1, 2, -2] };
            for &k in ks {
                let df = fine + k as f64 * step;
                if k == 0 && df.abs() < 0.02 {
                    continue;
                }
                let trial = self.reshift(z, &v, v.df + df, b0, b1);
                let ts = demod::ofdm_score(&trial.z, start, p, &scr, comb.as_deref());
                if ts > score {
                    v = trial;
                    score = ts;
                }
            }
        }
        let mut ctx = Context::new(v);
        ctx.start = Some(start);
        let id = self.id();
        Candidate { id, score, cls: cls.clone(), context: ctx }
    }

    fn ofdm_search(&self, v: &View, p: &LevelParams, wide: bool) -> Option<(f64, i64)> {
        let per = p.period() as i64;
        let scr = self.tables.ofdm_scrambling(p);
        let comb = if p.bits >= 4 { Some(self.tables.comb_reference(p)) } else { None };
        let (s0, s1) = (v.b0, v.b1);
        let excess = 0.max((s1 - s0) - (p.frame_symbols() * p.period()) as i64);
        let slack = if wide { excess.max(10 * per) } else { excess.min(4 * per) };
        let centre = demod::ofdm_frame_start(s0, p);
        let starts: Vec<i64> = (centre - 4 * per..centre + 4 * per + slack).step_by(12).collect();
        if starts.is_empty() {
            return None;
        }
        let scores = demod::ofdm_scan(&v.z, &starts, p, &scr, comb.as_deref(), 40);
        // the later start wins a tie
        let mut i = scores.len() - 1;
        for j in (0..scores.len()).rev() {
            if scores[j] > scores[i] {
                i = j;
            }
        }
        let (mut sbest, mut start) = (scores[i], starts[i]);
        let fine: Vec<i64> = (start - 12..start + 13).step_by(2).collect();
        let fs = demod::ofdm_scan(&v.z, &fine, p, &scr, comb.as_deref(), 40);
        for (&st, &sc) in fine.iter().zip(fs.iter()) {
            if sc > sbest {
                sbest = sc;
                start = st;
            }
        }
        Some((sbest, start))
    }

    fn ofdm_candidates(
        &mut self,
        z: &[C64],
        b0: usize,
        b1: usize,
        wide: bool,
        budget: Option<i64>,
        classes: &[DetectClass],
    ) -> Vec<Candidate> {
        let mut out = Vec::new();
        for cls in classes.iter().filter(|c| c.family == Family::Ofdm) {
            let p = cls.p(self.tables);
            let per = p.period() as i64;
            let span = (b1 as i64 - b0 as i64) - (p.frame_symbols() * p.period()) as i64;
            if wide {
                if !(0 <= span && span <= budget.unwrap_or(0)) {
                    continue;
                }
            } else if !(-2 * per <= span && span <= 10 * per) {
                continue;
            }
            if self.gate.is_some() {
                let slack = if wide { span.max(10 * per) } else { 0.max(span).min(4 * per) };
                let c0 = demod::ofdm_frame_start(b0 as i64, p);
                if !self.admit(cls, c0 - 4 * per - 12, c0 + 4 * per + slack + 12) {
                    continue;
                }
            }
            let views = self.views(z, b0, b1, p);
            let found: Vec<Option<(f64, i64)>> = if self.parallel && views.len() > 1 && crate::numeric::on_pool() {
                use rayon::prelude::*;
                let me = &*self;
                views.par_iter().with_max_len(1).map(|v| me.ofdm_search(v, p, wide)).collect()
            } else {
                views.iter().map(|v| self.ofdm_search(v, p, wide)).collect()
            };
            let seen: Vec<(f64, i64, View)> = found.into_iter().zip(views)
                .filter_map(|(f, v0)| f.map(|(s, st)| (s, st, v0))).collect();
            if seen.is_empty() {
                continue;
            }
            let mut bi = 0;
            for i in 1..seen.len() {
                if seen[i].0 > seen[bi].0 {
                    bi = i;
                }
            }
            let (s, st, v) = seen[bi].clone();
            let first = self.ofdm_fine(z, b0, b1, p, cls, s, st, v);
            let fdf = first.context.view.df;
            out.push(first);
            for (i, (s, st, v)) in seen.into_iter().enumerate() {
                if v.coarse && i != bi && (v.df - fdf).abs() >= 1.0 {
                    let c = self.ofdm_fine(z, b0, b1, p, cls, s, st, v);
                    out.push(c);
                }
            }
        }
        out
    }

    /// Every detector class that could explain the burst `z[b0..b1]`, best score first.
    pub fn candidates(&mut self, z: &[C64], b0: usize, b1: usize, wide: bool) -> Vec<Candidate> {
        let budget = if wide { self.wide_budget(b1 as i64 - b0 as i64) } else { None };
        let classes = self.classes.clone();
        let mut found = if self.split_classes(classes.len()) {
            let mut order: Vec<DetectClass> = Vec::new();
            for fam in [Family::Fsk, Family::Psk, Family::Ofdm] {
                order.extend(classes.iter().filter(|c| c.family == fam).cloned());
            }
            self.classes_candidates(&order, z, b0, b1, wide, budget).into_iter().flatten().collect()
        } else {
            let mut found = self.fsk_candidates(z, b0, b1, wide, budget, &classes);
            found.extend(self.psk_candidates(z, b0, b1, wide, budget, &classes));
            found.extend(self.ofdm_candidates(z, b0, b1, wide, budget, &classes));
            found
        };
        sort_by_score(&mut found);
        found
    }

    fn class_candidates(&mut self, cls: &DetectClass, z: &[C64], b0: usize, b1: usize) -> Vec<Candidate> {
        self.class_search(cls, z, b0, b1, false, None)
    }

    fn class_search(&mut self, cls: &DetectClass, z: &[C64], b0: usize, b1: usize, wide: bool, budget: Option<i64>) -> Vec<Candidate> {
        let one = [cls.clone()];
        match cls.family {
            Family::Fsk => self.fsk_candidates(z, b0, b1, wide, budget, &one),
            Family::Psk => self.psk_candidates(z, b0, b1, wide, budget, &one),
            Family::Ofdm => self.ofdm_candidates(z, b0, b1, wide, budget, &one),
        }
    }

    /// Whether the classes' searches are spread over the current pool: `parallel` set and
    /// running on a pool thread.
    fn split_classes(&self, n: usize) -> bool {
        self.parallel && n > 1 && crate::numeric::on_pool()
    }

    /// A receiver with this one's settings, sharing its cache of coarse offsets (its gate a
    /// copy with an empty log): it decodes as this one does.
    pub fn fork(&self) -> Receiver {
        Receiver {
            tables: self.tables,
            trellis: self.trellis,
            max_iterations: self.max_iterations,
            max_candidates: self.max_candidates,
            afc: self.afc,
            df_hint: self.df_hint,
            origin: self.origin,
            classes: self.classes.clone(),
            keep_view: self.keep_view,
            deadline: self.deadline,
            prefer: self.prefer.clone(),
            gate: self.gate.as_ref().map(|g| {
                let mut g = g.clone();
                g.seen.clear();
                g.cpu = 0.0;
                g
            }),
            fit_first_on: self.fit_first_on,
            wide_margin: self.wide_margin,
            cheap_only: self.cheap_only,
            parallel: self.parallel,
            soft_cache: Mutex::new(HashMap::new()),
            coarse: self.coarse.clone(),
            next_id: 0,
        }
    }

    /// Each class's candidates, in the order given: the classes searched on the pool's
    /// threads, each candidate then numbered here and each gate admission logged here in that
    /// order.
    fn classes_candidates(
        &mut self,
        classes: &[DetectClass],
        z: &[C64],
        b0: usize,
        b1: usize,
        wide: bool,
        budget: Option<i64>,
    ) -> Vec<Vec<Candidate>> {
        use rayon::prelude::*;
        let me = &*self;
        let got: Vec<(Vec<Candidate>, Option<Gate>)> = classes
            .par_iter()
            .with_max_len(1)
            .map(|cls| {
                let mut h = me.fork();
                let cs = h.class_search(cls, z, b0, b1, wide, budget);
                (cs, h.gate)
            })
            .collect();
        let mut out = Vec::with_capacity(got.len());
        for (mut cs, hg) in got {
            for c in cs.iter_mut() {
                c.id = self.id();
            }
            if let (Some(g), Some(h)) = (self.gate.as_mut(), hg) {
                g.seen.extend(h.seen);
                g.cpu += h.cpu;
            }
            out.push(cs);
        }
        out
    }

    // --- demodulation and decoding -------------------------------------------------------

    /// Soft transmit bits for one candidate at level `p` (its own pilot mask).
    pub fn soft_bits(&self, cand: &Candidate, p: &LevelParams) -> Option<Vec<f64>> {
        let c = &cand.context;
        match p.family {
            Family::Fsk => demod::fsk_soft(&c.view.x, c.start?, p, &self.tables.symbol_map),
            Family::Psk => Some(demod::psk_soft(c.bands.as_ref()?, c.off?, p, &self.tables.scr13)),
            Family::Ofdm => {
                let scr = self.tables.ofdm_scrambling(p);
                let comb = if p.bits >= 4 { Some(self.tables.comb_reference(p)) } else { None };
                demod::ofdm_soft(&c.view.z, c.start?, p, &scr, comb.as_deref())
            }
        }
    }

    fn attempt(&self, cand: &Candidate, level: usize, b0: usize, iterations: usize) -> Option<RxFrame> {
        let p = self.tables.level(level);
        let key = (cand.id, level);
        let cached = self.soft_cache.lock().unwrap().get(&key).cloned();
        let soft = match cached {
            Some(s) => s,
            None => {
                let s = self.soft_bits(cand, p).map(Arc::new);
                self.soft_cache.lock().unwrap().entry(key).or_insert(s).clone()
            }
        }?;
        let d = decode_frame(&soft, p, self.tables, self.trellis, iterations);
        let frame = Frame {
            level,
            family: p.family.as_str().to_string(),
            start: b0 as i64,
            score: cand.score,
            crc_ok: d.crc_ok,
            iterations: d.iterations,
            data: d.data,
            offset_hz: cand.context.view.df,
            header: Vec::new(),
            pair_second: false,
        };
        Some(RxFrame {
            frame,
            sync: self.sync_point(cand),
            view: if self.keep_view { Some(cand.context.clone()) } else { None },
        })
    }

    /// Where a candidate puts its frame, in this audio's coordinates.
    pub fn sync_point(&self, cand: &Candidate) -> i64 {
        let c = &cand.context;
        if cand.cls.family == Family::Psk {
            c.view.origin as i64 + c.lo + c.off.unwrap_or(0)
        } else {
            c.view.origin as i64 + c.start.unwrap_or(0)
        }
    }

    /// A candidate class's levels, the predicted ones first.
    pub fn levels_of(&self, cand: &Candidate) -> Vec<usize> {
        let mut lv = cand.cls.levels.clone();
        if !self.prefer.is_empty() {
            lv.sort_by_key(|l| !self.prefer.contains(l));
        }
        lv
    }

    fn past_deadline(&self) -> bool {
        self.deadline.is_some_and(|d| Instant::now() > d)
    }

    /// The first of `items` (candidate, level) whose attempt without iterations is CRC-good,
    /// else (None, the first attempt that gave a frame), as trying them in order gives it.
    fn first_good(&self, items: &[(&Candidate, usize)], b0: usize) -> (Option<RxFrame>, Option<RxFrame>) {
        if self.parallel && items.len() > 1 {
            use rayon::prelude::*;
            let slots: Vec<Mutex<Option<RxFrame>>> = items.iter().map(|_| Mutex::new(None)).collect();
            let good = items.par_iter().enumerate().with_max_len(1).find_map_first(|(i, (c, l))| {
                let f = self.attempt(c, *l, b0, 0)?;
                if f.frame.crc_ok {
                    return Some(f);
                }
                *slots[i].lock().unwrap() = Some(f);
                None
            });
            if good.is_some() {
                return (good, None);
            }
            // none good: every item was tried
            let first = slots.into_iter().find_map(|s| s.into_inner().unwrap());
            return (None, first);
        }
        let mut first = None;
        for (c, l) in items {
            let Some(f) = self.attempt(c, *l, b0, 0) else { continue };
            if f.frame.crc_ok {
                return (Some(f), None);
            }
            if first.is_none() {
                first = Some(f);
            }
        }
        (None, first)
    }

    fn first_ok(&mut self, tasks: &[(Candidate, usize, usize, usize)]) -> Option<RxFrame> {
        if self.parallel && tasks.len() > 1 {
            use rayon::prelude::*;
            let me = &*self;
            return tasks.par_iter().with_max_len(1).find_map_first(|(c, l, b0, it)| {
                if me.past_deadline() {
                    return None;
                }
                me.attempt(c, *l, *b0, *it).filter(|f| f.frame.crc_ok)
            });
        }
        for (c, l, b0, it) in tasks {
            if self.past_deadline() {
                return None;
            }
            if let Some(f) = self.attempt(c, *l, *b0, *it) {
                if f.frame.crc_ok {
                    return Some(f);
                }
            }
        }
        None
    }

    /// The candidates `decode_burst` tries, in order: every class's (`per` holds those already
    /// searched), best score first, the preferred levels' ahead.
    fn ranked(&mut self, per: Option<Vec<(DetectClass, Vec<Candidate>)>>, z: &[C64], b0: usize, b1: usize, wide: bool) -> Vec<Candidate> {
        let mut cands = match per {
            None => {
                let mut c = self.candidates(z, b0, b1, wide);
                c.truncate(self.max_candidates);
                c
            }
            Some(mut per) => {
                let classes = self.classes.clone();
                let missing: Vec<DetectClass> = classes.iter().filter(|cls| !per.iter().any(|(c, _)| c == *cls)).cloned().collect();
                if self.split_classes(missing.len()) {
                    let got = self.classes_candidates(&missing, z, b0, b1, false, None);
                    per.extend(missing.into_iter().zip(got));
                } else {
                    for cls in missing {
                        let cs = self.class_candidates(&cls, z, b0, b1);
                        per.push((cls, cs));
                    }
                }
                let mut found = Vec::new();
                for fam in [Family::Fsk, Family::Psk, Family::Ofdm] {
                    for cls in classes.iter().filter(|c| c.family == fam) {
                        if let Some((_, cs)) = per.iter().find(|(c, _)| c == cls) {
                            found.extend(cs.iter().cloned());
                        }
                    }
                }
                sort_by_score(&mut found);
                found.truncate(self.max_candidates);
                found
            }
        };
        if !self.prefer.is_empty() {
            let prefer = self.prefer.clone();
            cands.sort_by_key(|c| !c.cls.levels.iter().any(|l| prefer.contains(l)));
        }
        cands
    }

    /// The score [`Receiver::decode`] reports for `z[b0..b1]` when no candidate decodes: the
    /// best candidate's, found without decoding any.
    pub fn best_score(&mut self, z: &[C64], b0: usize, b1: usize) -> f64 {
        let mut per = None;
        if self.fit_first_on {
            if let Some(cls0) = self.fit_first(b1 as i64 - b0 as i64) {
                let cands = self.class_candidates(&cls0, z, b0, b1);
                per = Some(vec![(cls0, cands)]);
            }
        }
        self.ranked(per, z, b0, b1, false).first().map_or(0.0, |c| c.score)
    }

    /// Decode the burst `z[b0..b1]` (`z` analytic). `wide` relaxes the length windows,
    /// `nudge` = false leaves pass 3's shift grid out, `cheap` stops after pass 2, `rest`
    /// starts after it, `retry` scopes pass 3. Returns the frame (CRC-good, else the first
    /// failed one) and the best candidate's score.
    #[allow(clippy::too_many_arguments)]
    pub fn decode_burst(
        &mut self,
        z: &[C64],
        b0: usize,
        b1: usize,
        wide: bool,
        nudge: bool,
        cheap: bool,
        rest: bool,
        retry: Retry,
    ) -> (Option<RxFrame>, f64) {
        let cheap = cheap || self.cheap_only;
        self.soft_cache.lock().unwrap().clear();
        let mut per: Option<Vec<(DetectClass, Vec<Candidate>)>> = None;
        if self.fit_first_on && !wide && !rest {
            if let Some(cls0) = self.fit_first(b1 as i64 - b0 as i64) {
                let cands = self.class_candidates(&cls0, z, b0, b1);
                let mut ranked = cands.clone();
                sort_by_score(&mut ranked);
                let items: Vec<(&Candidate, usize)> = ranked.iter().flat_map(|c| self.levels_of(c).into_iter().map(move |l| (c, l))).collect();
                if let Some(f) = self.first_good(&items, b0).0 {
                    let s = f.frame.score;
                    return (Some(f), s);
                }
                per = Some(vec![(cls0, cands)]);
            }
        }
        let cands = self.ranked(per, z, b0, b1, wide);
        let best_score = cands.first().map_or(0.0, |c| c.score);
        let mut first: Option<RxFrame> = None;
        if !rest {
            let items: Vec<(&Candidate, usize)> = cands.iter().flat_map(|c| self.levels_of(c).into_iter().map(move |l| (c, l))).collect();
            let (ok, f) = self.first_good(&items, b0);
            if ok.is_some() {
                return (ok, best_score);
            }
            first = f;
        }
        let frame = if rest {
            None
        } else {
            let mut tasks = Vec::new();
            for cand in &cands {
                for l in self.levels_of(cand) {
                    tasks.push((cand.clone(), l, b0, self.max_iterations));
                }
            }
            self.first_ok(&tasks)
        };
        if frame.is_some() || cheap {
            return (frame.or(first), best_score);
        }
        // pass 3: the timing retries
        let mut shifted: Vec<(Candidate, Vec<usize>)> = Vec::new();
        if retry != Retry::None {
            for cand in &cands {
                let p0 = cand.cls.p(self.tables);
                let ofdm = cand.cls.family == Family::Ofdm;
                let psk = cand.cls.family == Family::Psk;
                let step = if ofdm { p0.period() } else { p0.sps() };
                let base = if psk { cand.context.off } else { cand.context.start };
                let Some(base) = base else { continue };
                let mut values: Vec<i64> = if nudge {
                    Self::retry_offsets(step, if ofdm { 24 } else { 12 }).iter().map(|k| base + k).collect()
                } else {
                    Vec::new()
                };
                let alts: Vec<i64> = cand.context.alts.iter().copied().filter(|v| !values.contains(v)).collect();
                values.extend(alts);
                let levels = self.levels_of(cand);
                for val in values {
                    let mut ctx = cand.context.clone();
                    if psk {
                        ctx.off = Some(val);
                    } else {
                        ctx.start = Some(val);
                    }
                    let id = self.id();
                    shifted.push((Candidate { id, score: cand.score, cls: cand.cls.clone(), context: ctx }, levels.clone()));
                }
            }
        }
        let mut tasks = Vec::new();
        for it in [0, self.max_iterations] {
            for (s, levels) in &shifted {
                for &l in levels {
                    tasks.push((s.clone(), l, b0, it));
                }
            }
        }
        if let Some(f) = self.first_ok(&tasks) {
            return (Some(f), best_score);
        }
        if self.past_deadline() {
            return (first, best_score);
        }
        if !wide && self.fits_a_level(b1 as i64 - b0 as i64, true) {
            let r = if retry == Retry::All { Retry::All } else { Retry::None };
            let (grown, gscore) = self.decode_burst(z, b0, b1, true, nudge, false, false, r);
            if let Some(g) = grown {
                if g.frame.crc_ok {
                    return (Some(g), gscore);
                }
            }
        }
        (first, best_score)
    }

    /// [`Receiver::decode_burst`] with every pass and retry (the defaults).
    pub fn decode(&mut self, z: &[C64], b0: usize, b1: usize) -> (Option<RxFrame>, f64) {
        self.decode_burst(z, b0, b1, false, true, false, false, Retry::All)
    }

    /// The class to try first on a burst `span` samples long: one holding a preferred level,
    /// else the one whose frame length is nearest the span, among those whose own length test
    /// admits it.
    pub fn fit_first(&self, span: i64) -> Option<DetectClass> {
        let mut best: Option<(DetectClass, (bool, i64))> = None;
        for cls in &self.classes {
            let p = cls.p(self.tables);
            let (sps, per) = (p.sps() as i64, p.period() as i64);
            let (n, ok) = match cls.family {
                Family::Fsk => {
                    let n = (p.fsk_symbols() * p.sps()) as i64;
                    (n, -3 * sps <= span - n && span - n <= 12 * sps)
                }
                Family::Psk => {
                    let n = (p.frame_symbols() * p.sps()) as i64;
                    let w = p.width as i64;
                    (n, w - 25 <= span.div_euclid(sps) && span.div_euclid(sps) <= w + 40)
                }
                Family::Ofdm => {
                    let n = (p.frame_symbols() * p.period()) as i64;
                    (n, -2 * per <= span - n && span - n <= 10 * per)
                }
            };
            if !ok {
                continue;
            }
            let k = (!cls.levels.iter().any(|l| self.prefer.contains(l)), (span - n).abs());
            if best.as_ref().is_none_or(|(_, bk)| k < *bk) {
                best = Some((cls.clone(), k));
            }
        }
        best.map(|b| b.0)
    }

    /// Candidate splits of a burst longer than the mode's longest frame: at each frame
    /// length, overlapping `(l0, l1, r0, r1)` piece bounds.
    pub fn split_burst(&self, b0: i64, b1: i64) -> Vec<(i64, i64, i64, i64)> {
        let lengths = self.frame_lengths();
        if b1 - b0 <= *lengths.last().unwrap() + 12 * 288 {
            return Vec::new();
        }
        let pad = 2048;
        let mut out = Vec::new();
        for n in lengths {
            let cut = b0 + n;
            if cut - b0 >= 15000 && b1 - cut >= 15000 {
                out.push((b0, (cut + pad).min(b1), (cut - pad).max(b0), b1));
            }
        }
        out
    }

    /// The largest excess a wide-search class may have: the best fit's plus
    /// [`Receiver::wide_margin`].
    pub fn wide_budget(&self, span: i64) -> Option<i64> {
        self.frame_lengths().iter().map(|n| span - n).filter(|&e| e >= 0).min().map(|m| m + self.wide_margin)
    }

    /// Whether a burst of `span` samples could be offered to any level (`wide`: the relaxed
    /// windows).
    pub fn fits_a_level(&self, span: i64, wide: bool) -> bool {
        for p in self.tables.levels(None) {
            let (sps, per) = (p.sps() as i64, p.period() as i64);
            match p.family {
                Family::Fsk => {
                    let n = (p.fsk_symbols() * p.sps()) as i64;
                    if -3 * sps <= span - n && span - n <= if wide { 2 * n } else { 12 * sps } {
                        return true;
                    }
                }
                Family::Psk => {
                    let w = p.width as i64;
                    let q = span.div_euclid(sps);
                    if w - 25 <= q && q <= if wide { 3 * w } else { w + 40 } {
                        return true;
                    }
                }
                Family::Ofdm => {
                    let n = (p.frame_symbols() * p.period()) as i64;
                    if -2 * per <= span - n && span - n <= if wide { 2 * n } else { 10 * per } {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Spans to retry by joining runs of consecutive bursts (indices into `found`) that each
    /// produced no frame: `(first index, (first, last), (start, end))`, widest first.
    #[allow(clippy::type_complexity)]
    pub fn join_bursts(&self, found: &[(i64, i64)], failed: &[usize]) -> Vec<(usize, (usize, usize), (i64, i64))> {
        let mut runs = Vec::new();
        let mut i = 0;
        while i < failed.len() {
            let mut j = i;
            while j + 1 < failed.len() && failed[j + 1] == failed[j] + 1 {
                j += 1;
            }
            if j > i {
                runs.push(&failed[i..=j]);
            }
            i = j + 1;
        }
        let mut out = Vec::new();
        for run in runs {
            for n in (2..=run.len()).rev() {
                for s in 0..=run.len() - n {
                    let idx = &run[s..s + n];
                    let span = (found[idx[0]].0, found[idx[n - 1]].1);
                    if self.fits_a_level(span.1 - span.0, false) {
                        out.push((idx[0], (idx[0], idx[n - 1]), span));
                    }
                }
            }
        }
        out
    }

    /// Every frame length the mode defines, samples, ascending.
    pub fn frame_lengths(&self) -> Vec<i64> {
        let mut v: Vec<i64> = self
            .tables
            .levels(None)
            .iter()
            .map(|p| {
                if p.family == Family::Ofdm {
                    (p.frame_symbols() * p.period()) as i64
                } else {
                    (p.fsk_symbols() * p.sps()) as i64
                }
            })
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// The recording's bursts with any burst over three times the longest frame re-cut
    /// relative to itself: (start, end, re-cut).
    pub fn segment_detail(&self, x: &[f64], stream: bool) -> Vec<(usize, usize, bool)> {
        let longest = *self.frame_lengths().last().unwrap() as usize;
        let spans = if stream { demod::stream_bursts(x, 1200).0 } else { demod::bursts_default(x) };
        let mut out = Vec::new();
        for (b0, b1) in spans {
            let pieces = if b1 - b0 > 3 * longest {
                demod::resegment(x, b0, b1, 256, 5, RESEG_PERCENTILES.0, RESEG_PERCENTILES.1, 6, 12000, 0)
            } else {
                Vec::new()
            };
            if pieces.is_empty() {
                out.push((b0, b1, false));
            } else {
                out.extend(pieces.into_iter().map(|(a, b)| (a, b, true)));
            }
        }
        out
    }
}

struct PskGot {
    score: f64,
    i: usize,
    offs: Vec<i64>,
    scores: Vec<f64>,
    bands: Arc<Vec<Vec<C64>>>,
    lo: i64,
}

/// Index of the first maximum.
fn argmax(v: &[f64]) -> usize {
    let mut i = 0;
    for j in 1..v.len() {
        if v[j] > v[i] {
            i = j;
        }
    }
    i
}

/// Best score first; equal scores keep their order.
fn sort_by_score(c: &mut [Candidate]) {
    c.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_grid() {
        assert_eq!(Receiver::retry_offsets(128, 12)[..4], [10, -10, 20, -20]);
        let v = Receiver::retry_offsets(288, 24);
        assert_eq!(v.len(), 28);
        assert_eq!(v[v.len() - 1], -576);
    }

    #[test]
    fn classes() {
        let r = Receiver::new("2300").unwrap();
        let n: usize = r.classes.iter().map(|c| c.levels.len()).sum();
        assert_eq!(n, 17);
    }
}
