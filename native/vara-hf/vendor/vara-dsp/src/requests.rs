//! Connect requests found in a continuous stream by their tones, wherever they fall among
//! other signals on the channel.
//!
//! Every connect request, the first of a call and each repeat, ends with the prefix's last
//! symbol (tone [`SYNC_TONE`]) followed by the 31 single-tone message symbols. The finder
//! takes the power spectrum of each control symbol's worth of audio every [`HOP`] samples
//! and, where the sync tone stands out of the passband, reads the 31 symbols that follow:
//! each symbol's strongest tone among those the request's alphabet allows in each mode
//! ([`ca::request_alphabet`]). Where most of those symbols are keyed (the tone is about the
//! strongest in the passband and comes and goes with its symbol, [`MIN_FIT`]), the listener hashes they encode are searched ([`ca::listener_hashes`]);
//! a request is reported once a hash is found. Nothing depends on the request being alone
//! in the passband or on burst boundaries. The unconnected codebook's single-tone messages
//! (the lead-ins of CQ frames and KISS broadcasts) also read as requests to some hash: their
//! tones are passed over.
use crate::callsign_air as ca;
use crate::control::SYMBOL;
use crate::numeric::{abs2, fft_real_n};
use crate::table_set::TableSet;
use crate::tables::RATE;
use std::collections::VecDeque;

/// Samples between spectra (a quarter symbol).
pub const HOP: usize = SYMBOL / 4;
/// Message symbols after the sync.
pub const MESSAGE: usize = 31;
/// The tone of the prefix's last symbol, which every request carries.
pub const SYNC_TONE: usize = ca::REQUEST_PREFIX[9] as usize;
/// The passband the sync tone is compared with, bins.
const BAND: std::ops::Range<usize> = 20..100;
/// Bins kept per spectrum.
const BINS: usize = 128;
/// The sync bin is at least this share of the passband's strongest bin.
pub const SYNC_PEAK: f64 = 0.5;
/// The sync bin is at least this many times the passband's median.
pub const SYNC_OVER: f64 = 8.0;
/// A message symbol's tone is strong when it is at least this share of the passband's
/// strongest bin.
pub const TONE_PEAK: f64 = 0.5;
/// A keyed symbol's tone is this many times its bin's power in the symbols either side.
pub const KEYED: f64 = 4.0;
/// The share of keyed message symbols below which no hash is searched.
pub const MIN_FIT: f64 = 0.7;
/// Frequency offsets tried, bins.
const SHIFTS: [i64; 3] = [0, -1, 1];
/// Rows looked at together (one symbol): the best readings among them are searched.
const WINDOW: i64 = (SYMBOL / HOP) as i64;
/// Hash searches per [`WINDOW`] at most.
const SEARCHES: usize = 3;
/// Hash searches per second of audio on average (each takes ~40 ms of one core), and the
/// most that can run back to back: a channel full of keyed tones (FT8, RTTY) costs at most
/// that; past it the readings are not searched.
pub const SEARCH_RATE: f64 = 1.0;
pub const SEARCH_BURST: f64 = 6.0;
/// Rows between the sync and the message's last symbol.
const SPAN_ROWS: i64 = (MESSAGE * SYMBOL / HOP) as i64;

/// A connect request read from the stream.
#[derive(Clone, Debug, PartialEq)]
pub struct FoundRequest {
    /// The sync symbol's first sample, in samples taken.
    pub start: i64,
    /// The message's last sample.
    pub end: i64,
    /// The (bandwidth mode, listener hash) pairs the tones allow: a request in one mode can
    /// sound as one in another mode of the same alphabet to another hash (2300 and 2750 Hz).
    pub heard: Vec<(u32, i64)>,
    /// The frequency offset, bins (23.4375 Hz).
    pub shift: i64,
    /// The share of message symbols keyed as FSK (their tone stands out of the passband and
    /// of the symbols either side).
    pub fit: f64,
}

/// Finds connect requests in audio fed in pieces (12 kHz).
pub struct RequestFinder {
    modes: Vec<u32>,
    set: TableSet,
    /// Per mode, each message symbol's alphabet.
    alpha: Vec<(u32, Vec<Vec<u16>>)>,
    buf: Vec<f64>,
    /// The sample `buf[0]` is.
    buf0: i64,
    rows: VecDeque<Vec<f32>>,
    /// The row `rows[0]` is (row r covers samples r*HOP .. r*HOP + SYMBOL).
    row0: i64,
    /// The next row to look at as a sync.
    next: i64,
    /// Hash searches run.
    pub searches: usize,
    /// Searches that may run now ([`SEARCH_RATE`], at most [`SEARCH_BURST`]).
    budget: f64,
    /// The last [`TRIED`] (mode, tones) searched without a hash: the rows next to a sync read
    /// the same tones.
    tried: VecDeque<(u32, Vec<u16>)>,
    /// The single-tone messages of the unconnected codebook (the CQ and broadcast lead-ins
    /// among them): their tones can read as a request to some hash, and are none.
    unconnected: Vec<Vec<u16>>,
}

/// (mode, tones) searches remembered.
const TRIED: usize = 64;

impl RequestFinder {
    /// A finder for requests in `modes` (500, 2300, 2750) drawn in table set `set`.
    pub fn new(modes: &[u32], set: TableSet) -> RequestFinder {
        let alpha = modes.iter().map(|&m| (m, (0..MESSAGE).map(|k| ca::request_alphabet(m, k)).collect())).collect();
        let mut unconnected: Vec<Vec<u16>> = Vec::new();
        for &m in modes {
            let Some(mi) = ca::mode_index(m) else { continue };
            let t = ca::raw_codebook(0, None, ca::View::Caller, mi, &[], set);
            for ((_, family, _), tones) in t.iter() {
                if *family == 0 && tones.len() == MESSAGE {
                    let v: Vec<u16> = tones.iter().map(|p| p[0]).collect();
                    if !unconnected.contains(&v) {
                        unconnected.push(v);
                    }
                }
            }
        }
        RequestFinder { modes: modes.to_vec(), set, alpha, buf: Vec::new(), buf0: 0, rows: VecDeque::new(), row0: 0, next: 0, searches: 0, budget: SEARCH_BURST, tried: VecDeque::new(), unconnected }
    }

    /// The modes searched.
    pub fn modes(&self) -> &[u32] {
        &self.modes
    }

    /// Take the next piece; the requests whose message ended in it.
    pub fn feed(&mut self, x: &[f64]) -> Vec<FoundRequest> {
        self.buf.extend_from_slice(x);
        loop {
            let r = self.row0 + self.rows.len() as i64;
            let a = r * HOP as i64 - self.buf0;
            if a < 0 || a as usize + SYMBOL > self.buf.len() {
                break;
            }
            let f = fft_real_n(&self.buf[a as usize..a as usize + SYMBOL], SYMBOL);
            self.rows.push_back(f[..BINS].iter().map(|c| abs2(*c) as f32).collect());
        }
        let keep = (self.row0 + self.rows.len() as i64) * HOP as i64 - self.buf0;
        if keep > 0 {
            self.buf.drain(..keep as usize);
            self.buf0 += keep;
        }
        let mut out = Vec::new();
        let last = self.row0 + self.rows.len() as i64 - 1;
        while self.next + WINDOW - 1 + SPAN_ROWS <= last {
            match self.look(self.next) {
                Some(f) => {
                    self.next = f.start / HOP as i64 + SPAN_ROWS + 1;
                    out.push(f);
                }
                None => self.next += WINDOW,
            }
            self.budget = (self.budget + SEARCH_RATE * (WINDOW as usize * HOP) as f64 / RATE).min(SEARCH_BURST);
        }
        while self.row0 < self.next && !self.rows.is_empty() {
            self.rows.pop_front();
            self.row0 += 1;
        }
        out
    }

    fn row(&self, r: i64) -> &[f32] {
        &self.rows[(r - self.row0) as usize]
    }

    /// The sync shifts row `r` allows, strongest first.
    fn sync_shifts(&self, r: i64) -> Vec<i64> {
        let p = self.row(r);
        let mut band: Vec<f32> = p[BAND].to_vec();
        let max = band.iter().cloned().fold(0.0f32, f32::max) as f64;
        let mid = band.len() / 2;
        band.select_nth_unstable_by(mid, |a, b| a.total_cmp(b));
        let med = band[mid] as f64;
        let mut ok: Vec<(f64, i64)> = SHIFTS
            .iter()
            .filter_map(|&s| {
                let v = p[(SYNC_TONE as i64 + s) as usize] as f64;
                (v > 0.0 && v >= SYNC_PEAK * max && v >= SYNC_OVER * med).then_some((v, s))
            })
            .collect();
        ok.sort_by(|a, b| b.0.total_cmp(&a.0));
        ok.into_iter().map(|(_, s)| s).collect()
    }

    /// The message read after a sync at row `r` in alphabet `alpha` shifted by `s`: (the
    /// share of symbols keyed as FSK, tones unshifted). A symbol is keyed when its tone is
    /// within [`TONE_PEAK`] of the passband's strongest bin and [`KEYED`] times stronger than
    /// the same bin in the symbols either side that sound another tone.
    fn read(&self, r: i64, alpha: &[Vec<u16>], s: i64) -> (f64, Vec<u16>) {
        let step = (SYMBOL / HOP) as i64;
        let bin = |t: u16| (t as i64 + s).clamp(0, BINS as i64 - 1) as usize;
        let mut tones = Vec::with_capacity(MESSAGE);
        let mut power = Vec::with_capacity(MESSAGE);
        for (k, a) in alpha.iter().enumerate() {
            let p = self.row(r + step * (k as i64 + 1));
            let best = *a.iter().max_by(|x, y| p[bin(**x)].total_cmp(&p[bin(**y)])).unwrap_or(&a[0]);
            tones.push(best);
            power.push(p[bin(best)] as f64);
        }
        let mut keyed = 0usize;
        for k in 0..MESSAGE {
            let p = self.row(r + step * (k as i64 + 1));
            let max = p[BAND].iter().cloned().fold(0.0f32, f32::max) as f64;
            let v = power[k];
            if !(v > 0.0 && v >= TONE_PEAK * max) {
                continue;
            }
            let b = bin(tones[k]);
            let mut ok = true;
            for nb in [k as i64 - 1, k as i64 + 1] {
                // the sync symbol before the first; nothing is compared after the last
                if nb >= MESSAGE as i64 || (nb >= 0 && tones[nb as usize] == tones[k]) || (nb < 0 && tones[k] as usize == SYNC_TONE) {
                    continue;
                }
                let q = self.row(r + step * (nb + 1));
                if q[b] as f64 * KEYED > v {
                    ok = false;
                }
            }
            keyed += usize::from(ok);
        }
        (keyed as f64 / MESSAGE as f64, tones)
    }

    /// A request whose sync is one of rows `r..r + WINDOW`, if one is there: the rows'
    /// readings in order of their share of keyed symbols, at most [`SEARCHES`] of them
    /// searched.
    fn look(&mut self, r: i64) -> Option<FoundRequest> {
        let mut tries: Vec<(f64, i64, u32, i64, Vec<u16>)> = Vec::new();
        for row in r..r + WINDOW {
            for s in self.sync_shifts(row) {
                for (m, alpha) in &self.alpha {
                    let (fit, tones) = self.read(row, alpha, s);
                    if fit >= MIN_FIT {
                        tries.push((fit, row, *m, s, tones));
                    }
                }
            }
        }
        tries.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut searched = 0;
        for (fit, row, bw, shift, tones) in tries {
            if searched == SEARCHES || self.budget < 1.0 {
                break;
            }
            if self.tried.iter().any(|(m, t)| *m == bw && *t == tones) {
                continue;
            }
            if self.unconnected.iter().any(|u| u.iter().zip(&tones).filter(|(a, b)| (**a as i64 - **b as i64).abs() > 1).count() <= 2) {
                // a CQ or broadcast lead-in
                continue;
            }
            searched += 1;
            self.searches += 1;
            self.budget -= 1.0;
            let hashes = ca::listener_hashes(&tones, bw, 1, self.set).unwrap_or_default();
            if hashes.is_empty() {
                if self.tried.len() == TRIED {
                    self.tried.pop_front();
                }
                self.tried.push_back((bw, tones));
            } else {
                let mut heard: Vec<(u32, i64)> = hashes.iter().map(|&h| (bw, h)).collect();
                for &(m, ref alpha) in &self.alpha {
                    if m != bw && alpha == &self.alpha.iter().find(|a| a.0 == bw).unwrap().1 {
                        heard.extend(ca::listener_hashes(&tones, m, 1, self.set).unwrap_or_default().into_iter().map(|h| (m, h)));
                    }
                }
                let start = row * HOP as i64;
                return Some(FoundRequest { start, end: start + ((MESSAGE + 1) * SYMBOL) as i64, heard, shift, fit });
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Single-tone symbols at 12 kHz.
    fn tones_audio(tones: &[u16], amp: f64) -> Vec<f64> {
        let mut x = Vec::with_capacity(tones.len() * SYMBOL);
        for &t in tones {
            let f = t as f64 * 12000.0 / SYMBOL as f64;
            for _ in 0..SYMBOL {
                let i = x.len() as f64;
                x.push(amp * (2.0 * std::f64::consts::PI * f * i / 12000.0).sin());
            }
        }
        x
    }

    fn noise(n: usize, amp: f64, seed: &mut u64) -> Vec<f64> {
        (0..n)
            .map(|_| {
                *seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                ((*seed >> 11) as f64 / (1u64 << 53) as f64 - 0.5) * 2.0 * amp
            })
            .collect()
    }

    #[test]
    fn alphabets_hold_the_request_tones() {
        for bw in [500, 2300, 2750] {
            let t = ca::connect_request("N1CALL", bw, TableSet::Pre2027).unwrap();
            for (k, &v) in t[10..].iter().enumerate() {
                assert!(ca::request_alphabet(bw, k).contains(&v), "{bw} {k} {v}");
            }
        }
    }

    #[test]
    fn finds_a_request_and_a_repeat_in_noise() {
        let mut seed = 3;
        for bw in [500, 2300, 2750] {
            let t = ca::connect_request("N1CALL", bw, TableSet::Pre2027).unwrap();
            let mut x = noise(7000, 0.05, &mut seed);
            x.extend(tones_audio(&t, 0.1));
            x.extend(noise(9000, 0.05, &mut seed));
            x.extend(tones_audio(&t[9..], 0.1));
            x.extend(noise(9000, 0.05, &mut seed));
            let n = x.len();
            let z = noise(n, 0.05, &mut seed);
            x.iter_mut().zip(z).for_each(|(a, b)| *a += b);
            let mut f = RequestFinder::new(&[500, 2300, 2750], TableSet::Pre2027);
            let mut got = Vec::new();
            for p in x.chunks(1000) {
                got.extend(f.feed(p));
            }
            let h = ca::call_hash("N1CALL").unwrap() as i64;
            assert_eq!(got.len(), 2, "{bw}: {got:?}");
            for g in &got {
                assert!(g.heard.contains(&(bw, h)), "{bw}: {:?}", g.heard);
            }
            let first_sync = 7000 + 9 * SYMBOL as i64;
            assert!((got[0].start - first_sync).abs() <= HOP as i64, "{}", got[0].start);
        }
    }

    #[test]
    fn unconnected_lead_ins_are_not_requests() {
        // the unconnected codebook's single-tone messages (a CQ frame's lead-in is message 48)
        // after the sync tone, clean: no request
        let t = ca::raw_codebook(0, None, ca::View::Caller, 1, &[], TableSet::Pre2027);
        let mut seed = 5;
        let mut x = noise(6000, 0.01, &mut seed);
        for ((_, family, _), tones) in t.iter().filter(|(k, _)| k.1 == 0).take(6) {
            assert_eq!(*family, 0);
            let mut v = vec![SYNC_TONE as u16];
            v.extend(tones.iter().map(|p| p[0]));
            x.extend(tones_audio(&v, 0.1));
            x.extend(noise(6000, 0.01, &mut seed));
        }
        let mut f = RequestFinder::new(&[500, 2300, 2750], TableSet::Pre2027);
        let got: Vec<FoundRequest> = x.chunks(1000).flat_map(|p| f.feed(p)).collect();
        assert!(got.is_empty(), "{got:?}");
    }

    #[test]
    fn noise_finds_nothing() {
        let mut seed = 11;
        let x = noise(12000 * 30, 0.1, &mut seed);
        let mut f = RequestFinder::new(&[500, 2300, 2750], TableSet::Pre2027);
        let got: Vec<FoundRequest> = x.chunks(1200).flat_map(|p| f.feed(p)).collect();
        assert!(got.is_empty(), "{got:?}");
    }
}
