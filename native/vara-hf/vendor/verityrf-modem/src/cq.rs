//! The HF modes' unconnected CQ / beacon frame (`CQFRAME <call>[-<ssid>] 500`): build it, find
//! its lead-in in the receive stream, read its S/N.
//!
//! The frame: a 32-symbol lead-in of single tones at the control-burst symbol length (the same
//! for every call), then one 500 Hz FSK frame of level 15 (k = 64, 3 bits a symbol), preamble
//! values (6, 6), carrying 8 bytes: the base call (up to 6 characters) in 6-bit codes (space 0,
//! A-Z 1-26, 0-9 27-36) packed MSB first into 5 bytes, one byte 16 x the bandwidth's code
//! (500 Hz 1, 2300 Hz 2, 2750 Hz 3) + SSID (0-19, added: SSIDs 16-19 carry into the code),
//! then the CRC-16. The frame itself is the same 500 Hz frame for every bandwidth.
//!
//! Lines: the sender says `BITRATE (1)  18 bps TX` when the lead-in ends; the receiver
//! `BITRATE (1)  18 bps RX` when it has heard the lead-in, then `SN x.x` and
//! `CQFRAME <call>[-<ssid>] <bw>` when the frame is read (SSID 0 is written as the bare call; a
//! code other than 1-3 leaves the bandwidth empty).

use vara_dsp::callsign_air::CALL_CHARS;
use num_complex::Complex64;
use rustfft::FftPlanner;
use vara_dsp::table_set::TableSet;
use vara_dsp::tables::{LevelParams, Tables};

use crate::snr;
use crate::tx;

/// A broadcast's KISS frame reaches the KISS client this long after the last frame's `SN`.
pub const KISS_AFTER_SN: f64 = 0.04;
/// The CQ lead-in's tones (FFT bins at 512 samples, 12 kHz) in [`TableSet::Pre2027`]: the sync
/// and message 48 of the unconnected codebook ([`lead_in_tones`]).
pub const LEAD_IN: [u16; 32] = [
    74, 52, 74, 58, 64, 76, 58, 74, 52, 52, 70, 72, 72, 54, 50, 58, 68, 52, 74, 70, 50, 64, 54, 60, 54, 60, 70, 62, 56, 56, 66, 60,
];
/// The frame's level in the 500 Hz table.
pub const CQ_LEVEL: usize = 15;
/// The frame's preamble values in [`TableSet::Pre2027`] ([`preamble`]).
pub const PREAMBLE: [u32; 2] = [6, 6];
/// The lead-in's length at 48 kHz.
pub const LEAD_SAMPLES: usize = 32 * 512 * 4;
pub const CQ_BW: u32 = 500;
/// The reading of a clean CQ, dB (the ratio is bounded to give this on clean audio).
pub const CLEAN_READING: f64 = 0.2;
/// The busy detector goes off this long after the `CQFRAME` line.
pub const BUSY_OFF_AFTER: f64 = 1.62;

/// The 6-bit code of a character ([`CALL_CHARS`]; 0 for anything else).
pub fn char6(ch: char) -> u8 {
    let up = ch.to_ascii_uppercase();
    CALL_CHARS.iter().position(|&c| c as char == up).map(|i| i as u8).unwrap_or(0)
}

/// The SSID's 4-bit field: the low four bits of its leading digits' value (0 for none, as for
/// `-T`).
fn ssid_of(s: &str) -> u8 {
    let d: String = s.trim().chars().take_while(|c| c.is_ascii_digit()).collect();
    (d.parse::<u32>().unwrap_or(0) & 0x0F) as u8
}

/// The bandwidth's code in the frame (0 for one the frame does not name).
pub fn bw_code(bw: u32) -> u8 {
    match bw {
        500 => 1,
        2300 => 2,
        2750 => 3,
        _ => 0,
    }
}

/// The bandwidth a code names (empty for codes other than 1-3).
pub fn bw_text(code: u8) -> &'static str {
    match code {
        1 => "500",
        2 => "2300",
        3 => "2750",
        _ => "",
    }
}

/// The frame's 6 data bytes for `CALL[-SSID]` at 500 Hz.
pub fn cq_body(call: &str) -> [u8; 6] {
    cq_body_bw(call, CQ_BW)
}

/// The frame's 6 data bytes for `CALL[-SSID]` naming bandwidth `bw`.
pub fn cq_body_bw(call: &str, bw: u32) -> [u8; 6] {
    let up = call.to_uppercase();
    let (base, ssid) = match up.split_once('-') {
        Some((b, s)) => (b.to_string(), s.to_string()),
        None => (up.clone(), String::new()),
    };
    let chars: Vec<char> = base.chars().chain(std::iter::repeat(' ')).take(6).collect();
    let mut bits: u64 = 0;
    for c in chars {
        bits = bits << 6 | char6(c) as u64;
    }
    bits <<= 4;
    let mut out = [0u8; 6];
    for i in 0..5 {
        out[i] = (bits >> (32 - 8 * i)) as u8;
    }
    out[5] = bw_code(bw) << 4 | ssid_of(&ssid);
    out
}

/// `CALL-SSID` from a CQ frame's data bytes (`CALL` for SSID 0), or None if they are not one.
pub fn parse_body(body: &[u8]) -> Option<String> {
    parse_frame(body).map(|(call, _)| call)
}

/// The call and the bandwidth text (`500`, `2300`, `2750` or empty) of a CQ frame's data bytes.
pub fn parse_frame(body: &[u8]) -> Option<(String, &'static str)> {
    if body.len() < 6 {
        return None;
    }
    let mut bits: u64 = 0;
    for &b in &body[..5] {
        bits = bits << 8 | b as u64;
    }
    if bits & 0xF != 0 {
        return None;
    }
    let mut s = String::new();
    for i in 0..6 {
        let c = ((bits >> (34 - 6 * i)) & 0x3F) as usize;
        if c >= CALL_CHARS.len() {
            return None;
        }
        s.push(CALL_CHARS[c] as char);
    }
    let base = s.trim();
    if base.is_empty() || base.contains(' ') {
        return None;
    }
    let call = match body[5] & 0x0F {
        0 => base.to_string(),
        ssid => format!("{base}-{ssid}"),
    };
    Some((call, bw_text(body[5] >> 4)))
}

/// The 500 Hz tables of table set `set`.
pub fn tables(set: TableSet) -> &'static Tables {
    Tables::shared_in("500", set).expect("500 Hz tables")
}

/// The CQ lead-in's tones in table set `set`: the sync, then message 48 of the unconnected
/// codebook (its caller pass, family 0).
pub fn lead_in_tones(set: TableSet) -> Vec<u16> {
    let t = vara_dsp::callsign_air::raw_codebook(0, None, vara_dsp::callsign_air::View::Caller, 1, &[], set);
    let mut v = vec![LEAD_IN[0]];
    v.extend(t[&(vara_dsp::callsign_air::sender_index(vara_dsp::callsign_air::Sender::Caller), 0, 48)].iter().map(|p| p[0]));
    v
}

/// The frame's preamble values in table set `set`: the first draws after the unconnected
/// codebook's ([`crate::kiss_bcast::unconnected_state`]).
pub fn preamble(set: TableSet) -> Vec<u32> {
    let p = tables(set).level(CQ_LEVEL);
    crate::link::PreambleStream::with_state(crate::kiss_bcast::unconnected_state(set)).peek(p.pre, p.bits as u32, 0)
}

/// The whole burst (lead-in + frame) at `rate`, peak `amp`, naming 500 Hz, in table set `set`.
pub fn cq_audio(call: &str, rate: usize, amp: f64, set: TableSet) -> Vec<f64> {
    cq_audio_bw(call, CQ_BW, rate, amp, set)
}

/// The whole burst (lead-in + frame) naming bandwidth `bw`, at `rate`, peak `amp`, in table set
/// `set`.
pub fn cq_audio_bw(call: &str, bw: u32, rate: usize, amp: f64, set: TableSet) -> Vec<f64> {
    let t = tables(set);
    let p = t.level(CQ_LEVEL);
    let frame = tx::frame_bytes(&cq_body_bw(call, bw), p).expect("CQ body fits");
    let lead: Vec<[u16; 1]> = lead_in_tones(set).iter().map(|&k| [k]).collect();
    let mut a = tx::control_audio(&lead, rate, amp);
    a.extend(tx::fsk_audio(&frame, p, t, &preamble(set), rate, amp).expect("CQ frame"));
    a
}

/// The burst's length, s (the same in both table sets).
pub fn cq_seconds() -> f64 {
    let p = tables(TableSet::Pre2027).level(CQ_LEVEL);
    (LEAD_SAMPLES + p.fsk_symbols() * p.sps() * 4) as f64 / tx::RATE as f64
}

/// The share of a 32-symbol lead-in's tones found (the strongest bin 30-99 of each
/// 2048-sample symbol at 48 kHz, within one bin), at the best of the alignments `step` apart
/// over the first `span` samples of `x`. `tones`: another lead-in (a broadcast's), the CQ's
/// if None.
pub fn lead_in_match(x: &[f64], step: usize, span: usize, tones: Option<&[u16]>) -> f64 {
    Peaks::new(x).lead_in_match(step, span, tones)
}

/// (share, offset): [`lead_in_match`]'s best single alignment over the first `span` samples of
/// `x`, `step` apart, and where it is.
pub fn lead_in_find(x: &[f64], step: usize, span: usize, tones: Option<&[u16]>) -> (f64, usize) {
    Peaks::new(x).lead_in_find(step, span, tones)
}

/// The 2048-sample FFT the lead-in matches take, planned once.
fn lead_fft() -> std::sync::Arc<dyn rustfft::Fft<f64>> {
    static FFT: std::sync::OnceLock<std::sync::Arc<dyn rustfft::Fft<f64>>> = std::sync::OnceLock::new();
    FFT.get_or_init(|| FftPlanner::<f64>::new().plan_fft_forward(2048)).clone()
}

/// The strongest bin (30-99) of 2048-sample windows of `x`, each window's spectrum taken once
/// however many alignments and lead-ins look at it.
struct Peaks<'a> {
    x: &'a [f64],
    fft: std::sync::Arc<dyn rustfft::Fft<f64>>,
    buf: Vec<Complex64>,
    scratch: Vec<Complex64>,
    memo: std::collections::HashMap<usize, usize>,
}

impl<'a> Peaks<'a> {
    fn new(x: &'a [f64]) -> Peaks<'a> {
        let fft = lead_fft();
        let scratch = vec![Complex64::new(0.0, 0.0); fft.get_inplace_scratch_len()];
        Peaks { x, fft, buf: vec![Complex64::new(0.0, 0.0); 2048], scratch, memo: Default::default() }
    }

    /// The window from `x[a]`'s strongest bin; None past the end of `x`.
    fn at(&mut self, a: usize) -> Option<usize> {
        let sym = 2048;
        if a + sym > self.x.len() {
            return None;
        }
        if let Some(&k) = self.memo.get(&a) {
            return Some(k);
        }
        for (b, &v) in self.buf.iter_mut().zip(&self.x[a..a + sym]) {
            *b = Complex64::new(v, 0.0);
        }
        self.fft.process_with_scratch(&mut self.buf, &mut self.scratch);
        let mut k = 30;
        let mut m = f64::NEG_INFINITY;
        for (j, z) in self.buf[30..100].iter().enumerate() {
            let v = z.norm();
            if v > m {
                m = v;
                k = 30 + j;
            }
        }
        self.memo.insert(a, k);
        Some(k)
    }

    /// [`lead_in_match`] on the samples from `x[from]`.
    fn match_from(&mut self, from: usize, step: usize, span: usize, tones: &[u16]) -> f64 {
        let sym = 2048;
        let mut best = 0;
        let mut off = 0;
        while off <= span {
            let mut hit = 0;
            for (i, &want) in tones.iter().enumerate() {
                let Some(k) = self.at(from + off + i * sym) else { break };
                if (k as i64 - want as i64).abs() <= 1 {
                    hit += 1;
                }
            }
            best = best.max(hit);
            off += step;
        }
        best as f64 / tones.len() as f64
    }

    fn lead_in_match(&mut self, step: usize, span: usize, tones: Option<&[u16]>) -> f64 {
        self.match_from(0, step, span, tones.unwrap_or(&LEAD_IN))
    }

    fn lead_in_find(&mut self, step: usize, span: usize, tones: Option<&[u16]>) -> (f64, usize) {
        let tones = tones.unwrap_or(&LEAD_IN);
        let (mut best, mut at) = (0.0, 0);
        let mut off = 0;
        while off <= span {
            let sh = self.match_from(off.min(self.x.len()), step, 0, tones);
            if sh > best {
                best = sh;
                at = off;
            }
            off += step;
        }
        (best, at)
    }
}

/// `x` rounded to 2 decimals, correctly rounded from its exact binary value (ties to even).
pub fn round2(x: f64) -> f64 {
    format!("{x:.2}").parse().unwrap()
}

/// The S/N line for a decoded CQ frame whose first preamble symbol is at `x[start]` (12 kHz
/// real samples): the FSK reading with the pilot-over-other-bins ratio bounded so a clean
/// frame reads [`CLEAN_READING`], rounded to 0.01 dB; None when the frame does not fit.
pub fn cq_reading(x: &[f64], start: i64, p: &LevelParams, shift: f64) -> Option<f64> {
    if start < 0 || start as usize + p.fsk_symbols() * p.sps() > x.len() {
        return None;
    }
    let power = snr::fsk_powers(x, start as usize, p);
    let carriers = p.carriers.max(1);
    let offset = snr::db10(carriers as f64) + snr::db10(64.0 / p.inner as f64) - snr::family_const(vara_dsp::tables::Family::Fsk) - (snr::LEVEL_REF - shift);
    let ceiling = 10f64.powf((CLEAN_READING - offset) / 10.0);
    let m = 1i64 << p.bits;
    let bin = |j: usize, v: i64| ((p.hop[j] + p.spacing as i64 * v - p.base as i64).rem_euclid(p.span as i64) + p.base as i64) as usize;
    let mut ratios = Vec::new();
    for j in 0..p.data_syms + p.fsk_pilots() {
        if p.pilot_flags[j] == 0 {
            continue;
        }
        let row = &power[p.pre + j];
        let sig = row[bin(j, p.pilot_values[j])];
        let s: f64 = (0..m).map(|v| row[bin(j, v)]).sum();
        let noise = (s - sig) / (m - 1) as f64;
        if sig <= 0.0 {
            ratios.push(0.0);
            continue;
        }
        ratios.push(1.0 / (noise.max(0.0) / sig + 1.0 / ceiling));
    }
    if ratios.is_empty() {
        return None;
    }
    Some(round2(snr::db10(snr::median(&ratios)) + offset))
}

// --- the idle monitor ------------------------------------------------------------------------------

/// Samples per input block (10 ms at 48 kHz).
pub const BLOCK: i64 = 480;
/// A broadcast frame is looked for this far (s) either side of its nominal place.
pub const FRAME_SEARCH: f64 = 0.12;

/// The parts of the receive input the monitor reads (48 kHz stream indices).
pub trait Ear {
    /// Samples in so far.
    fn n(&self) -> i64;
    /// The first burst start at or after `since`.
    fn onset(&self, since: i64) -> Option<i64>;
    /// Samples `a..b`, clipped to what is in.
    fn audio(&self, a: i64, b: i64) -> Vec<f64>;
    /// The busy threshold on block levels.
    fn threshold(&self) -> f64;
    /// Block RMS levels `b0..b1` (block indices), clipped to what is in.
    fn rms(&self, b0: i64, b1: i64) -> Vec<f64>;
    /// Whether a wait for sample `target`, begun at `started`, has run out (`timeout` s).
    fn timed_out(&self, _target: i64, started: std::time::Instant, timeout: f64) -> bool {
        started.elapsed().as_secs_f64() >= timeout
    }
}

/// A frame the decoder read.
#[derive(Clone, Debug, PartialEq)]
pub struct Read {
    pub crc_ok: bool,
    pub data: Vec<u8>,
    /// The S/N line's value (the CQ's [`cq_reading`], a broadcast frame's
    /// `snr::fsk_grid_reading` on the stream's grid, else the frame reading), if the decoder
    /// has one.
    pub reading: Option<f64>,
}

/// The receiver as the monitor uses it (500 Hz mode).
pub trait FrameDecoder {
    /// Decode the burst `x[b0..b1]` (48 kHz, audio either side) as a frame of `level`.
    /// `origin`: for a broadcast frame, the receive stream's 12 kHz index of `x[0]` (its FSK
    /// frames are read on the stream's grid); None for the CQ frame.
    fn decode(&mut self, x: &[f64], b0: usize, b1: usize, level: usize, origin: Option<i64>) -> Option<Read>;
    /// The energy S/N of `x[b0..b1]` against the stretch before it, when a read frame has no
    /// reading.
    fn snr_db(&mut self, x: &[f64], b0: usize, b1: usize) -> f64;
}

/// What the monitor reports.
#[derive(Clone, Debug, PartialEq)]
pub enum MonitorEvent {
    /// The busy detector: on at a burst's onset, off [`BUSY_OFF_AFTER`] s after the last
    /// burst it watched.
    Busy(bool),
    /// Receiver lines for the host.
    Lines(Vec<String>),
    /// A broadcast's KISS content (type byte + payload), due [`KISS_AFTER_SN`] s after the
    /// `SN` line before it.
    Kiss(Vec<u8>),
}

/// The lead-ins the monitor looks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Cq,
    /// A KISS broadcast with frames of this level.
    Broadcast(usize),
}

#[derive(Clone, Debug)]
struct EndWatch {
    limit: i64,
    last_loud: i64,
    pos: i64,
}

#[derive(Clone, Debug)]
struct Bcast {
    level: usize,
    on: i64,
    refined: bool,
    flen: i64,
    r: crate::kiss_bcast::Reassembler,
    k: usize,
    pos: i64,
    starts: Option<Vec<i64>>,
    si: usize,
    b0: i64,
    b1: i64,
}

#[derive(Clone, Debug)]
enum St {
    Idle,
    Lead { on: i64, stage: u8, share: f64, kind: Option<Kind> },
    CqSpan { on: i64, end: i64 },
    CqEnd { on: i64, w: EndWatch },
    OtherEnd { on: i64, w: EndWatch },
    Bcast(Box<Bcast>),
}

enum Wait {
    Ready,
    Pending,
    TimedOut,
}

/// Watches the idle receive stream for CQ bursts (and, with `kiss`, KISS broadcasts) and
/// reports the receiver lines: `BITRATE (1)  18 bps RX` once the lead-in's tones are heard,
/// then `SN x.x` and `CQFRAME <call> 500` once the frame's CRC holds; for a broadcast
/// `BITRATE (L)  N bps RX`, `SN x.x` per frame and the KISS content once the message is whole.
///
/// Poll-driven: [`Monitor::poll`] runs as far as the input allows and returns; a step that
/// needs more audio waits for it (or gives up after the step's timeout, as the ear says).
pub struct Monitor {
    since: Option<i64>,
    st: St,
    bursts: u64,
    busy_off: Option<(std::time::Instant, u64)>,
    wait_started: Option<std::time::Instant>,
    /// Whether the busy detector's events are reported.
    pub busy: bool,
    /// Whether KISS broadcasts are watched for.
    pub kiss: bool,
    /// The table set of the lead-ins listened for.
    pub set: TableSet,
    length: i64,
}

impl Monitor {
    /// A monitor starting at stream index `since` (None: wherever the stream is at the first
    /// poll); lead-ins of table set `set`.
    pub fn new(since: Option<i64>, busy: bool, kiss: bool, set: TableSet) -> Monitor {
        // the burst's length in samples: `cq_seconds() * RATE` truncated toward zero
        let length = (cq_seconds() * tx::RATE as f64) as i64;
        Monitor { since, st: St::Idle, bursts: 0, busy_off: None, wait_started: None, busy, kiss, set, length }
    }

    /// Whether no burst is being watched.
    pub fn idle(&self) -> bool {
        matches!(self.st, St::Idle)
    }

    fn kinds(&self, cq_wanted: bool) -> Vec<(Kind, Vec<u16>)> {
        let mut out = Vec::new();
        if cq_wanted {
            out.push((Kind::Cq, lead_in_tones(self.set)));
        }
        if self.kiss {
            for (lv, _) in crate::kiss_bcast::LEAD_MESSAGE {
                out.push((Kind::Broadcast(lv), crate::kiss_bcast::lead_in(lv, self.set).expect("lead-in")));
            }
        }
        out
    }

    fn best_match(x: &[f64], span: usize, kinds: &[(Kind, Vec<u16>)]) -> (f64, Option<Kind>) {
        let (mut best, mut kind) = (0.0, None);
        let mut peaks = Peaks::new(x);
        for (k, tones) in kinds {
            let sh = peaks.lead_in_match(128, span, Some(tones));
            if sh > best {
                best = sh;
                kind = Some(*k);
            }
        }
        (best, kind)
    }

    fn wait<E: Ear>(&mut self, ear: &E, target: i64, timeout: f64) -> Wait {
        if ear.n() >= target {
            self.wait_started = None;
            return Wait::Ready;
        }
        let started = *self.wait_started.get_or_insert_with(std::time::Instant::now);
        if ear.timed_out(target, started, timeout) {
            self.wait_started = None;
            return Wait::TimedOut;
        }
        Wait::Pending
    }

    fn end_watch(&self, on: i64) -> EndWatch {
        EndWatch { limit: on + self.length + tx::RATE as i64, last_loud: on, pos: on }
    }

    /// One step of waiting for a burst's end (0.06 s below the threshold): Some(Some(end)),
    /// Some(None) when it runs past the CQ's length by more than a second (or the input
    /// stops with the monitor inactive), None while pending.
    fn step_end<E: Ear>(&mut self, ear: &E, w: &mut EndWatch, active: &dyn Fn() -> bool) -> Option<Option<i64>> {
        let quiet = (0.06 * tx::RATE as f64) as i64;
        loop {
            match self.wait(ear, w.pos + 1920, 1.0) {
                Wait::Pending => return None,
                Wait::TimedOut => {
                    if !active() {
                        return Some(None);
                    }
                    continue;
                }
                Wait::Ready => {}
            }
            let thr = ear.threshold();
            let b = w.pos.div_euclid(BLOCK);
            let levels = ear.rms(b, i64::MAX);
            for (i, &r) in levels.iter().enumerate() {
                if r >= thr {
                    w.last_loud = (b + i as i64 + 1) * BLOCK;
                }
            }
            w.pos = (b + levels.len() as i64) * BLOCK;
            if w.pos - w.last_loud >= quiet {
                return Some(Some(w.last_loud));
            }
            if w.pos > w.limit {
                return Some(None);
            }
        }
    }

    /// Look at the input: `active` says whether the monitor may start on a new burst (no
    /// link, no burst of this station's); `cq_wanted` whether CQ frames are reported.
    pub fn poll<E: Ear, D: FrameDecoder>(&mut self, ear: &E, dec: &mut D, active: &dyn Fn() -> bool, cq_wanted: bool) -> Vec<MonitorEvent> {
        let mut ev = Vec::new();
        if let Some((due, g)) = self.busy_off {
            if std::time::Instant::now() >= due {
                self.busy_off = None;
                if g == self.bursts && self.busy {
                    ev.push(MonitorEvent::Busy(false));
                }
            }
        }
        loop {
            let st = std::mem::replace(&mut self.st, St::Idle);
            match self.step(st, ear, dec, active, cq_wanted, &mut ev) {
                Some(next) => {
                    let idle = matches!(next, St::Idle);
                    self.st = next;
                    if idle {
                        // a burst finished: look for the next at once
                        continue;
                    }
                }
                None => return ev,
            }
        }
    }

    fn finish(&mut self, since: i64) -> Option<St> {
        self.since = Some(since);
        self.busy_off = Some((std::time::Instant::now() + std::time::Duration::from_secs_f64(BUSY_OFF_AFTER), self.bursts));
        Some(St::Idle)
    }

    /// Advance from `st`; Some(next) to go on, None to return from the poll (state kept).
    fn step<E: Ear, D: FrameDecoder>(&mut self, st: St, ear: &E, dec: &mut D, active: &dyn Fn() -> bool, cq_wanted: bool, ev: &mut Vec<MonitorEvent>) -> Option<St> {
        let rate = tx::RATE as i64;
        let lead_n = LEAD_SAMPLES as i64;
        match st {
            St::Idle => {
                let since = *self.since.get_or_insert(ear.n());
                if !active() {
                    self.since = Some(ear.n());
                    self.st = St::Idle;
                    return None;
                }
                let Some(on) = ear.onset(since) else {
                    self.st = St::Idle;
                    return None;
                };
                self.bursts += 1;
                if self.busy {
                    ev.push(MonitorEvent::Busy(true));
                }
                Some(St::Lead { on, stage: 0, share: 0.0, kind: None })
            }
            St::Lead { mut on, stage, mut share, mut kind } => {
                let kinds = self.kinds(cq_wanted);
                let mut lead = share >= 0.75;
                let mut stage = stage;
                if stage == 0 {
                    match self.wait(ear, on + lead_n + 512, 3.0) {
                        Wait::Pending => {
                            self.st = St::Lead { on, stage, share, kind };
                            return None;
                        }
                        Wait::Ready => {
                            (share, kind) = Self::best_match(&ear.audio(on - 2048, on + lead_n + 512), 2560, &kinds);
                            lead = share >= 0.75;
                        }
                        Wait::TimedOut => {}
                    }
                    stage = 1;
                }
                if stage == 1 {
                    if !lead {
                        match self.wait(ear, on + lead_n + 6144, 3.0) {
                            Wait::Pending => {
                                self.st = St::Lead { on, stage, share, kind };
                                return None;
                            }
                            Wait::Ready => {
                                (share, kind) = Self::best_match(&ear.audio(on - 2048, on + lead_n + 6144), 6144, &kinds);
                                lead = share >= 0.75;
                            }
                            Wait::TimedOut => {}
                        }
                    }
                    stage = 2;
                }
                if stage == 2 && !lead && on > rate {
                    match self.wait(ear, on + lead_n + 6144, 3.0) {
                        Wait::Pending => {
                            self.st = St::Lead { on, stage, share, kind };
                            return None;
                        }
                        Wait::Ready => {
                            // a fade over the burst's start puts the onset up to a second into
                            // the lead-in
                            let x = ear.audio(on - rate, on + lead_n + 6144);
                            let mut at = on;
                            let mut peaks = Peaks::new(&x);
                            for (k, tones) in &kinds {
                                let (sh, off) = peaks.lead_in_find(512, (rate + 6144) as usize, Some(tones));
                                if sh >= 0.6 && sh > share {
                                    share = sh;
                                    lead = true;
                                    kind = Some(*k);
                                    at = on - rate + off as i64;
                                }
                            }
                            if lead {
                                on = at;
                            }
                        }
                        Wait::TimedOut => {}
                    }
                }
                if lead {
                    if let Some(Kind::Broadcast(level)) = kind {
                        let b = Bcast {
                            level,
                            on,
                            refined: false,
                            flen: crate::kiss_bcast::frame_samples(level, tx::RATE) as i64,
                            r: crate::kiss_bcast::Reassembler::new(),
                            k: 0,
                            pos: 0,
                            starts: None,
                            si: 0,
                            b0: 0,
                            b1: 0,
                        };
                        ev.push(MonitorEvent::Lines(vec![format!(
                            "BITRATE ({level})  {} bps RX",
                            crate::kiss_bcast::bps(level).unwrap_or(0)
                        )]));
                        return Some(St::Bcast(Box::new(b)));
                    }
                }
                if !lead && !kinds.iter().any(|(k, _)| *k == Kind::Cq) {
                    let w = self.end_watch(on);
                    return Some(St::OtherEnd { on, w });
                }
                if lead {
                    ev.push(MonitorEvent::Lines(vec!["BITRATE (1)  18 bps RX".into()]));
                    Some(St::CqSpan { on, end: on + self.length })
                } else {
                    let w = self.end_watch(on);
                    Some(St::CqEnd { on, w })
                }
            }
            St::OtherEnd { on, mut w } => match self.step_end(ear, &mut w, active) {
                None => {
                    self.st = St::OtherEnd { on, w };
                    None
                }
                Some(end) => {
                    let next = end.unwrap_or_else(|| (on + 1).max(ear.n() - self.length));
                    self.finish(next)
                }
            },
            St::CqSpan { on, end } => match self.wait(ear, end + (0.03 * rate as f64) as i64, 8.0) {
                Wait::Pending => {
                    self.st = St::CqSpan { on, end };
                    None
                }
                Wait::TimedOut => {
                    let next = (on + 1).max(ear.n() - self.length);
                    self.finish(next)
                }
                Wait::Ready => {
                    let next = self.read_cq(ear, dec, on, end, true, ev);
                    self.finish(next)
                }
            },
            St::CqEnd { on, mut w } => match self.step_end(ear, &mut w, active) {
                None => {
                    self.st = St::CqEnd { on, w };
                    None
                }
                Some(None) => {
                    let next = (on + 1).max(ear.n() - self.length);
                    self.finish(next)
                }
                Some(Some(end)) => {
                    let next = self.read_cq(ear, dec, on, end, false, ev);
                    self.finish(next)
                }
            },
            St::Bcast(mut b) => match self.step_bcast(ear, dec, &mut b, ev) {
                None => {
                    self.st = St::Bcast(b);
                    None
                }
                Some(next) => self.finish(next),
            },
        }
    }

    fn read_cq<E: Ear, D: FrameDecoder>(&mut self, ear: &E, dec: &mut D, on: i64, end: i64, lead: bool, ev: &mut Vec<MonitorEvent>) -> i64 {
        let n = end - on;
        let len = self.length as f64;
        if !(0.93 * len <= n as f64 && n as f64 <= 1.08 * len) {
            return end;
        }
        if !lead {
            ev.push(MonitorEvent::Lines(vec!["BITRATE (1)  18 bps RX".into()]));
        }
        let pad = 4 * 4096i64;
        let mut x = ear.audio(on - pad, end + pad);
        let b0 = on.min(pad) + LEAD_SAMPLES as i64;
        let b1 = on.min(pad) + n;
        // only a little past the frame is in yet: the rest of the margin is silence
        let short = (b1 + pad) - x.len() as i64;
        if short > 0 {
            x.extend(std::iter::repeat_n(0.0, short as usize));
        }
        let Some(fr) = dec.decode(&x, b0 as usize, b1 as usize, CQ_LEVEL, None) else {
            return end;
        };
        let heard = if fr.crc_ok { parse_frame(&fr.data) } else { None };
        if let Some((call, bw)) = heard {
            let sn = match fr.reading {
                Some(v) => v,
                None => dec.snr_db(&x, (b0 - LEAD_SAMPLES as i64) as usize, b1 as usize),
            };
            ev.push(MonitorEvent::Lines(vec![format!("SN {}", fmt1(sn)), format!("CQFRAME {call} {bw}")]));
        }
        end
    }

    /// Where a broadcast frame expected at `pos` starts: the first sound after a quiet gap from
    /// `pos - gap` on, if it lies within [`FRAME_SEARCH`] of `pos`.
    fn frame_start<E: Ear>(ear: &E, pos: i64, gap: i64) -> Option<i64> {
        let search = FRAME_SEARCH * tx::RATE as f64;
        let (lo, hi) = (pos - gap, pos + search as i64);
        let thr = ear.threshold();
        let b0 = lo.div_euclid(BLOCK).max(0);
        let rms = ear.rms(b0, hi.div_euclid(BLOCK) + 1);
        let mut quiet: Option<i64> = None;
        for (i, &r) in rms.iter().enumerate() {
            if r < thr {
                quiet = Some(i as i64);
            } else if let Some(q) = quiet {
                let at = ear.onset((b0 + q + 1) * BLOCK);
                return at.filter(|&a| ((a - pos).abs() as f64) <= search);
            }
        }
        None
    }

    fn step_bcast<E: Ear, D: FrameDecoder>(&mut self, ear: &E, dec: &mut D, b: &mut Bcast, ev: &mut Vec<MonitorEvent>) -> Option<i64> {
        use crate::kiss_bcast as kb;
        let lead_n = kb::LEAD_SAMPLES as i64;
        let pad = 4 * 4096i64;
        let tail = (0.03 * tx::RATE as f64) as i64;
        let gap0 = (kb::LEAD_GAP * tx::RATE / 48000) as i64;
        let gap = (kb::FRAME_GAP * tx::RATE / 48000) as i64;
        if !b.refined {
            // the onset can sit up to a symbol either side of the lead-in's start: fix it on
            // the tones
            match self.wait(ear, b.on + lead_n + 2048, 3.0) {
                Wait::Pending => return None,
                Wait::Ready => {
                    let tones = kb::lead_in(b.level, self.set).expect("lead-in");
                    let x = ear.audio(b.on - 2048, b.on + lead_n + 2048);
                    let (mut best, mut at) = (0.0, b.on);
                    for off in (0..=4096usize).step_by(128) {
                        let sh = lead_in_match(&x[off.min(x.len())..], 128, 0, Some(&tones));
                        if sh > best {
                            best = sh;
                            at = b.on - 2048 + off as i64;
                        }
                    }
                    b.on = at;
                }
                Wait::TimedOut => {}
            }
            b.refined = true;
            b.pos = b.on + lead_n + gap0;
        }
        while b.k < kb::MAX_FRAMES {
            if b.starts.is_none() {
                match self.wait(ear, b.pos + b.flen + tail, 8.0) {
                    Wait::Pending => return None,
                    Wait::TimedOut => return Some((b.on + 1).max(ear.n() - b.flen)),
                    Wait::Ready => {}
                }
                let at = Self::frame_start(ear, b.pos, gap);
                b.starts = Some(match at {
                    Some(a) if (a - b.pos).abs() >= 32 => vec![a, b.pos],
                    _ => vec![b.pos],
                });
                b.si = 0;
            }
            let starts = b.starts.clone().unwrap();
            let mut got: Option<(Read, Vec<f64>, i64)> = None;
            while b.si < starts.len() {
                b.b0 = starts[b.si];
                b.b1 = b.b0 + b.flen;
                match self.wait(ear, b.b1 + tail, 8.0) {
                    Wait::Pending => return None,
                    Wait::TimedOut => return Some((b.on + 1).max(ear.n() - b.flen)),
                    Wait::Ready => {}
                }
                b.si += 1;
                let mut x = ear.audio(b.b0 - pad, b.b1 + pad);
                let c0 = b.b0.min(pad);
                let short = (c0 + b.flen + pad) - x.len() as i64;
                if short > 0 {
                    x.extend(std::iter::repeat_n(0.0, short as usize));
                }
                let origin = (b.b0 - pad).max(0) / 4;
                let fr = dec.decode(&x, c0 as usize, (c0 + b.flen) as usize, b.level, Some(origin));
                if let Some(fr) = fr {
                    if fr.crc_ok {
                        got = Some((fr, x, c0));
                        break;
                    }
                }
            }
            b.starts = None;
            match got {
                Some((fr, x, c0)) => {
                    let sn = match fr.reading {
                        Some(v) => v,
                        None => dec.snr_db(&x, c0 as usize, (c0 + b.flen) as usize),
                    };
                    ev.push(MonitorEvent::Lines(vec![format!("SN {}", fmt1(sn))]));
                    if let Ok(Some(content)) = b.r.feed(&fr.data) {
                        if self.kiss {
                            ev.push(MonitorEvent::Kiss(content));
                        }
                    }
                    if fr.data.first().is_some_and(|&h| h & kb::MORE == 0) {
                        return Some(b.b1 + gap);
                    }
                }
                None => {
                    let thr = ear.threshold();
                    let levels = ear.rms(b.b0.div_euclid(BLOCK), b.b1.div_euclid(BLOCK));
                    let loud = levels.iter().filter(|&&r| r >= thr).count();
                    if levels.is_empty() || (loud as f64) / (levels.len() as f64) < 0.5 {
                        return Some(b.b1);
                    }
                }
            }
            b.pos = b.b1 + gap;
            b.k += 1;
        }
        Some(b.pos)
    }
}

/// `x` with one decimal, correctly rounded from its exact binary value.
pub fn fmt1(x: f64) -> String {
    format!("{x:.1}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lead_in_and_preamble_per_set() {
        assert_eq!(lead_in_tones(TableSet::Pre2027), LEAD_IN.to_vec());
        assert_eq!(preamble(TableSet::Pre2027), PREAMBLE.to_vec());
        assert_ne!(lead_in_tones(TableSet::Y2027), LEAD_IN.to_vec());
    }

    #[test]
    fn body_round_trip() {
        assert_eq!(parse_body(&cq_body("n1call-3")), Some("N1CALL-3".into()));
        assert_eq!(parse_body(&cq_body("N2CALL")), Some("N2CALL".into()));
        assert_eq!(parse_body(&cq_body("N2CALL-15")), Some("N2CALL-15".into()));
        assert_eq!(parse_body(&[0, 0, 0, 0, 0, 0x10]), None);
        // the receiver lines for a `CQFRAME <call> <bw>` frame of each call and bandwidth
        for (call, bw, line) in [
            ("N0CALL", 500, "N0CALL 500"),
            ("N2CALL-15", 500, "N2CALL-15 500"),
            ("N1CALL-1", 2300, "N1CALL-1 2300"),
            ("N1CALL-2", 2750, "N1CALL-2 2750"),
            ("N1CALL-16", 500, "N1CALL 500"),
            ("N1CALL-17", 500, "N1CALL-1 500"),
            ("N1CALL-19", 2750, "N1CALL-3 2750"),
            ("N1CALL-T", 500, "N1CALL 500"),
            ("N1CALL-01", 500, "N1CALL-1 500"),
        ] {
            let (c, b) = parse_frame(&cq_body_bw(call, bw)).unwrap();
            assert_eq!(format!("{c} {b}"), line, "{call} {bw}");
        }
    }
}
