//! A participant's frame receiver: one burst whose level and start are (nearly) known.
//!
//! A station in the link knows which level it commanded and roughly when the frame starts, so
//! the burst is cut out at the measured onset and end, brought to 12 kHz and offered to
//! [`vara_dsp::receiver::Receiver::decode_burst`] with only the detector classes of the levels
//! it can be, each class holding only those levels. The CRC decides; the receiver's passes
//! (no iterations, then turbo, then the timing retries) run in that order, under a time
//! budget, and can be split into a cheap stage and the rest ([`Stage`]).
//!
//! Also here: the in-band S/N of a burst against the noise before it ([`snr_db`]), and the S/N
//! reading of a decoded frame from its pilots ([`FrameRx::reading`], through
//! [`crate::snr::frame_reading`]).
use crate::cq;
use crate::snr;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use vara_dsp::demod;
use vara_dsp::numeric::{abs2, fft_real_n, pairwise, resample_rational};
use vara_dsp::receiver::{DetectClass, Receiver, Retry, RxFrame};
use vara_dsp::tables::{Family, LevelParams, Tables};
use vara_dsp::vara_tables;

/// Audio rate of the bursts handed in.
pub const RATE: usize = 48000;
/// In-band range for the S/N at 2300 Hz.
pub const BAND: (f64, f64) = (300.0, 2700.0);

/// The band a mode's carriers and tones occupy, with some margin.
pub fn band_of(bw: u32) -> (f64, f64) {
    match bw {
        500 => (1150.0, 1900.0),
        2750 => (100.0, 2950.0),
        _ => BAND,
    }
}

/// The highest level a mode's listener commands.
pub fn top_level(bw: u32) -> usize {
    crate::listen_sm::top_level(bw) as usize
}

/// The levels [`FrameRx::warm`] decodes once by default.
pub fn warm_levels(bw: u32) -> &'static [usize] {
    match bw {
        500 => &[3, 4, 5, 6, 7, 8, 12],
        2750 => &[4, 5, 6, 7, 8, 9, 12, 16],
        _ => &[4, 5, 6, 7, 8, 9, 10, 12, 15],
    }
}

/// Which of the receiver's passes a decode runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Stage {
    /// The detected placement only, without and with iterations.
    Cheap,
    /// Only the timing retries after those.
    Rest,
    /// Both.
    All,
}

/// What a decode reports beside the frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    /// Wall seconds the decode took.
    pub cpu: f64,
    /// The best candidate's detector score.
    pub score: f64,
    pub levels: Vec<usize>,
    pub level: Option<usize>,
    pub crc: Option<bool>,
    pub iterations: Option<usize>,
    /// The frame's frequency correction, Hz (2 decimals).
    pub df: Option<f64>,
    /// The S/N reading of a CRC-good frame (2 decimals).
    pub reading: Option<f64>,
}

/// The frame receiver of one bandwidth mode.
pub struct FrameRx {
    pub bw: u32,
    pub band: (f64, f64),
    pub rx: Receiver,
    pub all_classes: Vec<DetectClass>,
    pub tables: &'static Tables,
    /// Per level, the S/N reading's record terms ([`snr::level_snr_terms`]).
    pub snr_terms: HashMap<usize, (f64, f64)>,
    /// Per level, the frame length at 12 kHz.
    pub lengths: HashMap<usize, usize>,
    /// The monitor's readings: the CQ frame's [`crate::cq::cq_reading`], and broadcast L1/L2
    /// frames read on the receive stream's grid while [`FrameRx::grid_origin`] is set.
    pub monitor: bool,
    /// The receive stream's 12 kHz index of the audio being decoded, for a broadcast frame.
    pub grid_origin: Option<i64>,
    /// Keep each good frame's constellation (`last_points`).
    pub points_on: bool,
    /// The last good frame's constellation, while `points_on`.
    pub last_points: Option<crate::constellation::Constellation>,
    /// The last CRC-good frame's frequency correction, Hz (taken by the reader).
    pub last_df: Option<f64>,
    /// Time the decodes have taken so far, by part and by stage.
    pub spent: Spent,
    /// The threads a decode's candidates are tried on ([`FrameRx::set_parallel`]; None: the
    /// calling thread only).
    pool: Option<Arc<rayon::ThreadPool>>,
}

/// Threads in the decode pool at most.
pub const POOL_MAX: usize = 8;

/// The threads a parallel [`FrameRx`]'s decodes run on (1: the calling thread only).
pub fn decode_threads() -> usize {
    decode_pool().map_or(1, |p| p.current_num_threads())
}

/// The decode pool shared by every parallel [`FrameRx`]: one thread per core up to
/// [`POOL_MAX`]; None on a single core.
fn decode_pool() -> Option<Arc<rayon::ThreadPool>> {
    static POOL: OnceLock<Option<Arc<rayon::ThreadPool>>> = OnceLock::new();
    POOL.get_or_init(|| {
        let n = std::thread::available_parallelism().map_or(1, |n| n.get()).min(POOL_MAX);
        if n < 2 {
            return None;
        }
        rayon::ThreadPoolBuilder::new()
            .num_threads(n)
            .thread_name(|i| format!("verityrf-decode-{i}"))
            .start_handler(|_| crate::perf_hint::register_thread())
            .build()
            .ok()
            .map(Arc::new)
    })
    .clone()
}

/// Seconds the decodes of a [`FrameRx`] have taken, summed: bringing the audio to 12 kHz and
/// its analytic signal, the receiver's passes, the S/N reading and constellation; and per
/// [`Stage`] (cheap, rest, all) the whole decode's seconds and count.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Spent {
    pub prep: f64,
    pub burst: f64,
    pub reading: f64,
    pub stages: [(f64, u64); 3],
}

impl Spent {
    /// Every decode's seconds.
    pub fn total(&self) -> f64 {
        self.stages.iter().map(|s| s.0).sum()
    }
}

impl FrameRx {
    /// A receiver of `bw` (500, 2300 or 2750 Hz) in table set `set` with `max_iterations`
    /// turbo iterations.
    pub fn new(bw: u32, max_iterations: usize, set: vara_dsp::table_set::TableSet) -> Result<FrameRx, String> {
        let mode = bw.to_string();
        let mut rx = Receiver::with_set(&mode, set, max_iterations)?;
        rx.keep_view = true;
        let tables = rx.tables;
        let mi = vara_tables::mode_index(&mode).ok_or("mode")?;
        let snr_terms = vara_tables::level_records(mi)
            .iter()
            .enumerate()
            .map(|(i, r)| (i + 1, snr::level_snr_terms(r)))
            .collect();
        let lengths = tables.levels(None).iter().map(|p| (p.level, frame_samples(p))).collect();
        Ok(FrameRx {
            bw,
            band: band_of(bw),
            all_classes: rx.classes.clone(),
            rx,
            tables,
            snr_terms,
            lengths,
            monitor: false,
            grid_origin: None,
            points_on: false,
            last_points: None,
            last_df: None,
            spent: Spent::default(),
            pool: None,
        })
    }

    /// Try each decode's candidates on the shared decode pool's threads (`on`) or on the
    /// calling thread. The frames decoded are the same either way; a decode under a time
    /// limit gets through more of its retries in that time on the pool.
    pub fn set_parallel(&mut self, on: bool) {
        self.pool = if on { decode_pool() } else { None };
        self.rx.parallel = self.pool.is_some();
    }

    /// The threads a decode runs on (1: the calling thread only).
    pub fn threads(&self) -> usize {
        self.pool.as_ref().map_or(1, |p| p.current_num_threads())
    }

    /// A level's frame length, seconds.
    pub fn frame_seconds(&self, level: usize) -> f64 {
        self.lengths[&level] as f64 / 12000.0
    }

    /// The detector classes holding any of `levels`, each cut down to those levels.
    pub fn classes_for(&self, levels: &[usize]) -> Vec<DetectClass> {
        self.all_classes
            .iter()
            .filter_map(|c| {
                let keep: Vec<usize> = c.levels.iter().copied().filter(|l| levels.contains(l)).collect();
                (!keep.is_empty()).then_some(DetectClass { family: c.family, levels: keep })
            })
            .collect()
    }

    /// Decode the burst `x48[b0..b1]` (48 kHz, with some audio either side) as one of
    /// `levels`. `iterations` sets the turbo limit from now on; `limit` is the seconds after
    /// which the retries stop and the burst counts as failed.
    #[allow(clippy::too_many_arguments)]
    pub fn decode(
        &mut self,
        x48: &[f64],
        b0: usize,
        b1: usize,
        levels: &[usize],
        iterations: Option<usize>,
        stage: Stage,
        limit: Option<f64>,
    ) -> (Option<RxFrame>, Info) {
        let t0 = Instant::now();
        if let Some(it) = iterations {
            self.rx.max_iterations = it;
        }
        let classes = self.classes_for(levels);
        let rx = &mut self.rx;
        let run = move || burst(rx, classes, x48, b0, b1, stage, limit, t0);
        let (frame, score, t_prep) = match &self.pool {
            Some(p) => {
                crate::perf_hint::work_coming();
                p.install(run)
            }
            None => run(),
        };
        self.rx.classes = self.all_classes.clone();
        self.rx.deadline = None;
        let t_burst = t0.elapsed().as_secs_f64();
        self.finish(frame, score, levels, stage, t_prep, t_burst)
    }

    /// Decode `jobs` ahead of their turn, at once on the decode pool (one after another
    /// without it), each as [`FrameRx::decode`] decodes it with one level and the turbo limit
    /// as set, on a fork of the receiver; a job after a CRC-good one is left out (None). Each
    /// result is handed out by [`FrameRx::take`] at its turn.
    pub fn decode_ahead(&mut self, jobs: &[Job]) -> Vec<Option<Ahead>> {
        use rayon::prelude::*;
        let good = AtomicUsize::new(usize::MAX);
        let me = &*self;
        let one = |(i, j): (usize, &Job)| {
            if good.load(Ordering::Relaxed) < i {
                return None;
            }
            let t0 = Instant::now();
            let mut rx = me.rx.fork();
            let (frame, score, t_prep) = burst(&mut rx, me.classes_for(&[j.level]), j.x48, j.b0, j.b1, j.stage, j.limit, t0);
            if frame.as_ref().is_some_and(|f| f.frame.crc_ok) {
                good.fetch_min(i, Ordering::Relaxed);
            }
            Some(Ahead { frame, score, t_prep, t_burst: t0.elapsed().as_secs_f64(), level: j.level, stage: j.stage })
        };
        match &self.pool {
            Some(p) => {
                crate::perf_hint::work_coming();
                p.install(|| jobs.par_iter().enumerate().with_max_len(1).map(one).collect())
            }
            None => jobs.iter().enumerate().map(one).collect(),
        }
    }

    /// The OFDM cyclic guard's correlation over the burst `x48[b0..b1]` (48 kHz), 0..1:
    /// [`vara_dsp::demod::guard_corr`] on its analytic signal at 12 kHz.
    pub fn guard_corr(x48: &[f64], b0: usize, b1: usize) -> f64 {
        let b1 = b1.min(x48.len());
        if b1 <= b0 + 4 * 1024 {
            return 0.0;
        }
        let mut x12 = resample_rational(&x48[b0..b1], 1, 4);
        let n = x12.len();
        x12.resize(vara_dsp::numeric::fast_len(n), 0.0);
        let z = demod::analytic(&x12);
        let pad = 64.min(n / 4);
        demod::guard_corr(&z, pad, n - pad, 256, vara_dsp::tables::OFDM_GUARD)
    }

    /// A decode made ahead, handed out as [`FrameRx::decode`] hands out its own.
    pub fn take(&mut self, a: Ahead) -> (Option<RxFrame>, Info) {
        self.finish(a.frame, a.score, &[a.level], a.stage, a.t_prep, a.t_burst)
    }

    /// The decode's report and the frame as handed out (its reading taken, its constellation
    /// kept, its view dropped), the time counted.
    #[allow(clippy::too_many_arguments)]
    fn finish(&mut self, frame: Option<RxFrame>, score: f64, levels: &[usize], stage: Stage, t_prep: f64, t_burst: f64)
              -> (Option<RxFrame>, Info) {
        let t_fin = Instant::now();
        let mut info = Info {
            cpu: (t_burst * 1000.0).round() / 1000.0,
            score: (score * 1000.0).round() / 1000.0,
            levels: levels.to_vec(),
            level: None,
            crc: None,
            iterations: None,
            df: None,
            reading: None,
        };
        let frame = frame.map(|mut f| {
            info.level = Some(f.frame.level);
            info.crc = Some(f.frame.crc_ok);
            info.iterations = Some(f.frame.iterations);
            info.df = Some((f.frame.offset_hz * 100.0).round() / 100.0);
            if f.frame.crc_ok {
                self.last_df = info.df;
                info.reading = self.reading(&f);
                if self.points_on {
                    self.last_points = crate::constellation::of_frame(self.tables, &f, crate::constellation::MAX_POINTS);
                }
            }
            f.view = None;
            f
        });
        let all = t_burst + t_fin.elapsed().as_secs_f64();
        self.spent.prep += t_prep;
        self.spent.burst += t_burst - t_prep;
        self.spent.reading += all - t_burst;
        let k = match stage {
            Stage::Cheap => 0,
            Stage::Rest => 1,
            Stage::All => 2,
        };
        self.spent.stages[k].0 += all;
        self.spent.stages[k].1 += 1;
        (frame, info)
    }

    /// The S/N reading of a decoded frame (before the per-link smoothing), from the view it
    /// was decoded on.
    pub fn reading(&self, f: &RxFrame) -> Option<f64> {
        let c = f.view.as_ref()?;
        let p = self.tables.level(f.frame.level);
        let &(shift, bias) = self.snr_terms.get(&f.frame.level)?;
        if self.monitor {
            if f.frame.level == cq::CQ_LEVEL {
                return cq::cq_reading(&c.view.x, c.start?, p, shift);
            }
            if let (Some(origin), 1 | 2) = (self.grid_origin, f.frame.level) {
                if let Some(start) = c.start {
                    if let Some(v) = snr::fsk_grid_reading(&c.view.x, start, p, shift, origin, 0) {
                        return Some((v * 100.0).round() / 100.0);
                    }
                    return None;
                }
            }
        }
        let v = match p.family {
            Family::Fsk => snr::frame_reading(&snr::FrameView::Fsk { x: &c.view.x, start: c.start? }, p, self.tables, shift, bias),
            Family::Psk => {
                let bands = c.bands.as_ref()?;
                snr::frame_reading(&snr::FrameView::Psk { bands, off: c.off? }, p, self.tables, shift, bias)
            }
            Family::Ofdm => {
                let cells = demod::ofdm_cells(&c.view.z, c.start?, p, None)?;
                let scr = self.tables.ofdm_scrambling(p);
                let comb = if p.bits >= 4 { Some(self.tables.comb_reference(p)) } else { None };
                let (est, ok) = demod::ofdm_est(&cells, p, &scr, comb.as_deref());
                snr::frame_reading(&snr::FrameView::Ofdm { est: &est, ok: &ok }, p, self.tables, shift, bias)
            }
        }?;
        Some((v * 100.0).round() / 100.0)
    }

    /// Decode one frame per level once (default [`warm_levels`]), so the first real frame
    /// does not pay for building tables and plans. `render(p)` gives a level's frame audio at
    /// 48 kHz. Returns (level, decoded CRC-good, seconds).
    pub fn warm<F: FnMut(&LevelParams) -> Vec<f64>>(&mut self, levels: Option<&[usize]>, mut render: F) -> Vec<(usize, bool, f64)> {
        let levels: Vec<usize> = levels.unwrap_or(warm_levels(self.bw)).to_vec();
        let mut out = Vec::new();
        for l in levels {
            let p = self.tables.level(l);
            let a = render(p);
            let pad = RATE / 2;
            let mut x = vec![0.0; pad];
            x.extend_from_slice(&a);
            x.extend(std::iter::repeat_n(0.0, pad));
            let t = Instant::now();
            let (f, _) = self.decode(&x, pad, pad + a.len(), &[l], None, Stage::All, None);
            out.push((l, f.is_some_and(|f| f.frame.crc_ok), (t.elapsed().as_secs_f64() * 1000.0).round() / 1000.0));
        }
        out
    }
}

/// One burst for [`FrameRx::decode_ahead`]: `x48[b0..b1]` as `level`, with `stage`'s passes
/// and `limit` as in [`FrameRx::decode`].
pub struct Job<'a> {
    pub x48: &'a [f64],
    pub b0: usize,
    pub b1: usize,
    pub level: usize,
    pub stage: Stage,
    pub limit: Option<f64>,
}

/// A decode made ahead of its turn ([`FrameRx::decode_ahead`]), before its report.
pub struct Ahead {
    frame: Option<RxFrame>,
    score: f64,
    t_prep: f64,
    t_burst: f64,
    level: usize,
    stage: Stage,
}

/// `x48[b0..b1]` brought to 12 kHz and its analytic signal decoded by `rx` with `classes`
/// (`limit` s from `t0`): (frame, score, s the 12 kHz signal took).
#[allow(clippy::too_many_arguments)]
fn burst(rx: &mut Receiver, classes: Vec<DetectClass>, x48: &[f64], b0: usize, b1: usize, stage: Stage, limit: Option<f64>,
         t0: Instant) -> (Option<RxFrame>, f64, f64) {
    let lo = b0.saturating_sub(4 * 4096);
    let hi = (b1 + 4 * 4096).min(x48.len());
    let x12 = resample_rational(&x48[lo..hi], 1, 4);
    let z = demod::analytic(&x12);
    let t_prep = t0.elapsed().as_secs_f64();
    let (c0, c1) = ((b0 - lo) / 4, (b1 - lo) / 4);
    rx.classes = classes;
    rx.deadline = limit.map(|s| t0 + Duration::from_secs_f64(s));
    let (frame, score) = rx.decode_burst(&z, c0, c1, false, true, stage == Stage::Cheap, stage == Stage::Rest, Retry::All);
    (frame, score, t_prep)
}

/// A level's frame length at 12 kHz, as the receiver's length windows measure it.
pub fn frame_samples(p: &LevelParams) -> usize {
    match p.family {
        Family::Fsk => p.fsk_symbols() * p.sps(),
        Family::Psk => (p.pre + p.width - 1) * p.sps() + p.delays().into_iter().max().unwrap_or(0),
        Family::Ofdm => (p.pre + p.width - 1) * p.period(),
    }
}

/// In-band power of `x` (`rate` Hz) over `band`: the squared magnitudes of its spectrum's bins in
/// the band, summed, over n².
pub fn band_power(x: &[f64], rate: f64, band: (f64, f64)) -> f64 {
    let n = x.len();
    if n < 64 {
        return 0.0;
    }
    let spec = fft_real_n(x, n);
    let val = 1.0 / (n as f64 * (1.0 / rate));
    let inband: Vec<f64> = (0..n / 2 + 1)
        .filter(|&k| {
            let f = k as f64 * val;
            f >= band.0 && f <= band.1
        })
        .map(|k| abs2(spec[k]))
        .collect();
    pairwise(&inband) / (n as f64 * n as f64)
}

/// In-band S/N of `x48[b0..b1]` against the noise before it (up to 0.4 s, ending 30 ms
/// before b0, or from `noise_from`), dB, capped at `cap`.
pub fn snr_db(x48: &[f64], b0: usize, b1: usize, noise_from: Option<usize>, cap: f64, band: (f64, f64)) -> f64 {
    let n1 = b0 as i64 - (0.03 * RATE as f64) as i64;
    let n0 = match noise_from {
        None => 0.max(n1 - (0.4 * RATE as f64) as i64),
        Some(v) => v as i64,
    };
    if n1 - n0 < (0.05 * RATE as f64) as i64 {
        return cap;
    }
    let pn = band_power(&x48[n0 as usize..n1 as usize], RATE as f64, band);
    let ps = band_power(&x48[b0..b1], RATE as f64, band);
    if pn <= 0.0 {
        return cap;
    }
    let r = ps / pn - 1.0;
    cap.min(10.0 * r.max(1e-3).log10())
}

/// Audio past a frame's length that a decode at a known start includes (0.05 s at 48 kHz).
pub const FRAME_TAIL: usize = RATE / 20;
/// Input block length of the energy envelope (10 ms at 48 kHz).
pub const BLOCK: usize = 480;

impl FrameRx {
    /// A level's frame length at 48 kHz.
    pub fn length48(&self, level: usize) -> usize {
        4 * self.lengths[&level]
    }

    /// Decode a frame of `level` whose burst starts at `st` (48 kHz) and runs its length plus
    /// [`FRAME_TAIL`]: the length-driven (early) decode, before the energy has ended.
    pub fn decode_at(&mut self, buf: &[f64], st: usize, level: usize, stage: Stage, limit: Option<f64>) -> (Option<RxFrame>, Info) {
        let b1 = st + self.length48(level) + FRAME_TAIL;
        self.decode(buf, st, b1, &[level], None, stage, limit)
    }

    /// Where the second frame of a pair whose first burst starts at `b0` can start: right
    /// after the first frame's last sent column (PSK), or at the same place and one frame on
    /// (OFDM, FSK).
    pub fn second_starts(&self, b0: usize, level: usize) -> Vec<usize> {
        let p = self.tables.level(level);
        let len = self.length48(level);
        if p.family == Family::Psk {
            vec![b0 + 4 * (p.width - 1) * p.sps()]
        } else {
            vec![(b0 + len).saturating_sub(4 * p.pre * p.period()), b0 + len]
        }
    }

    /// The second frame of a pair (no preamble of its own): at the first frame's level when
    /// that decoded, else each of `order`, at [`FrameRx::second_starts`] whose frame ends by
    /// `end` + 0.3 s; the cheap stage. Returns (frame, info, start) of the first CRC-good one,
    /// else of the last frame decoded at all.
    pub fn decode_second(
        &mut self,
        buf: &[f64],
        b0: usize,
        end: usize,
        first: Option<&RxFrame>,
        order: &[usize],
    ) -> Option<(RxFrame, Info, usize)> {
        let levels: Vec<usize> = match first {
            Some(f) if f.frame.crc_ok => vec![f.frame.level],
            _ => order.to_vec(),
        };
        let mut best: Option<(RxFrame, Info, usize)> = None;
        for l in levels {
            for st in self.second_starts(b0, l) {
                if st + self.length48(l) > end + (0.3 * RATE as f64) as usize {
                    continue;
                }
                let (f, info) = self.decode_at(buf, st, l, Stage::Cheap, None);
                if let Some(f) = f {
                    let ok = f.frame.crc_ok;
                    if best.is_none() || ok {
                        best = Some((f, info, st));
                    }
                    if ok {
                        return best;
                    }
                }
            }
        }
        best
    }
}

/// End (sample) of the last block of `rms` (per [`BLOCK`]) at or over `thr` in [a, b); `a`
/// when there is none.
pub fn last_loud(rms: &[f64], thr: f64, a: usize, b: usize) -> usize {
    let hi = (b / BLOCK).min(rms.len());
    (a / BLOCK..hi).rev().find(|&k| rms[k] >= thr).map_or(a, |k| (k + 1) * BLOCK)
}

/// Share of the blocks in [a, b) at or over `thr`.
pub fn loud_frac(rms: &[f64], thr: f64, a: usize, b: usize) -> f64 {
    let (k0, k1) = (a / BLOCK, (b / BLOCK).min(rms.len()));
    let n = k1.saturating_sub(k0);
    (k0..k1).filter(|&k| rms[k] >= thr).count() as f64 / n.max(1) as f64
}

/// Blocks of quiet at the end of `rms`, counting back to sample `from`.
pub fn quiet_blocks(rms: &[f64], thr: f64, from: usize) -> usize {
    (from / BLOCK..rms.len()).rev().take_while(|&k| rms[k] < thr).count()
}

/// The receiver as the CQ / broadcast monitor uses it (set [`FrameRx::monitor`]).
impl cq::FrameDecoder for FrameRx {
    fn decode(&mut self, x: &[f64], b0: usize, b1: usize, level: usize, origin: Option<i64>) -> Option<cq::Read> {
        self.grid_origin = origin;
        let (f, info) = FrameRx::decode(self, x, b0, b1, &[level], None, Stage::All, None);
        self.grid_origin = None;
        f.map(|f| cq::Read { crc_ok: f.frame.crc_ok, data: f.frame.data, reading: info.reading })
    }

    fn snr_db(&mut self, x: &[f64], b0: usize, b1: usize) -> f64 {
        snr_db(x, b0, b1, None, 45.0, BAND)
    }
}
