//! Control bursts: the waveform a station sends outside the data chain, and its reading.
//!
//! A control burst has no framing, CRC or FEC. Its symbols are 512 samples at 12 kHz
//! (23.4375 Bd), each sounding one or two tones on the 512-point FFT bin grid, phase 0 at
//! every symbol start. Shapes ([`ControlBurst::family`]):
//!
//! * `sync4` / `sync1` — listener link-control codewords: [`SYNC`] (all four symbols, or the
//!   first) then 7 two-tone payload symbols;
//! * `req41`, `resp23`, `single32`, `single16` — one tone per symbol: the connect request
//!   (41), the connect response (23), and the 32- and 16-symbol bursts;
//! * `cwid` — a Morse ID as two-tone FSK, one symbol per Morse unit, mark on bin
//!   [`CW_MARK`], space on bin [`CW_SPACE`].
//!
//! Two ways in: [`read`] reads a burst's tones exactly (anchoring on the sync), and the
//! template correlator ([`detect`], [`recognise`], [`is_control`]) scores the audio against
//! every catalogued sequence ([`templates`]) and reports the best fit with its margin over
//! the best other identity. [`cwid`] reads a Morse ID; [`classes`] groups uncatalogued
//! codewords by shape.
//!
//! Spectral arithmetic follows a fixed recipe so results are reproducible: symbol power
//! spectra in double precision, scores stored and accumulated in single precision.

use crate::numeric::pairwise;
use crate::callsign_air::{self, Sender};
use crate::table_set::TableSet;
use crate::tables::RATE;
use num_complex::Complex64;
use rustfft::{Fft, FftPlanner};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

/// Samples per control symbol (23.4375 Bd at 12 kHz).
pub const SYMBOL: usize = 512;
/// Tones sounding at once in a link-control symbol.
pub const TONES: usize = 2;
/// The listener codewords' sync symbols.
pub const SYNC: [[u16; 2]; 4] = [[64, 67], [56, 74], [64, 69], [68, 78]];
/// Payload symbols of a link-control codeword.
pub const PAYLOAD_SYMBOLS: usize = 7;
/// Payload lengths of the long sync-anchored reads (connect response, disconnect).
pub const LONG_SYMBOLS: std::ops::Range<usize> = 18..24;

/// The connect request's mode-independent first ten tones.
pub const CONNECT_PREFIX: [u16; 10] = [74, 68, 70, 60, 60, 77, 50, 76, 78, 74];
/// The connect response's first eight tones, the same in every mode and link.
pub const CONNECT_RESPONSE_PREFIX: [u16; 8] = [62, 67, 55, 66, 59, 72, 68, 55];

pub const FRAME_ACK: &str = "frame ack";
pub const RATE_UP: &str = "rate up";
pub const RATE_HOLD: &str = "rate hold";
pub const RATE_DOWN: &str = "rate down";
pub const REPEAT_REQUEST: &str = "repeat request";
pub const CONNECT_REQUEST: &str = "connect request";
pub const CONNECT_RESPONSE: &str = "connect response";
pub const DISCONNECT: &str = "disconnect";
pub const CW_ID: &str = "cw id";

// Link names of the catalogue.
/// The registered link of the catalogue. Its calls are not built in: a user that needs them
/// supplies them with [`set_registered_link`] (vara-observer: `--registered-link
/// CALLER>LISTENER`).
pub const REGISTERED: &str = "registered";
/// The unregistered link of the catalogue.
pub const N1CALL: &str = "N1CALL>N0CALL";
const SHARED: &str = "any";

/// What a catalogued burst is in its link's codebook ([`callsign_air::link_codebook`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Message {
    /// A listener family-2 codeword after `sync` sync symbols.
    Codeword { sync: usize, msg: u8 },
    /// A one-tone-per-symbol message (family 0 or 1) after its sync tone.
    Single { sender: Sender, family: usize, msg: u8 },
    /// The caller's connect request.
    Request,
    /// The listener's connect response.
    Response,
}

/// A catalogued control burst: (mode, link, message, label).
pub type CatalogueRow = (u32, &'static str, Message, Option<&'static str>);

/// The control bursts the template correlator knows, per link and mode, in catalogue order.
/// Their tones come from the link's codebook in [`TableSet::Pre2027`]; the [`REGISTERED`]
/// link's rows only once its calls are set ([`set_registered_link`]).
#[rustfmt::skip]
pub const CATALOGUE: &[CatalogueRow] = &[
    (2300, REGISTERED, Message::Codeword { sync: 4, msg: 49 }, Some(FRAME_ACK)),
    (2300, REGISTERED, Message::Codeword { sync: 4, msg: 50 }, Some(FRAME_ACK)),
    (2300, REGISTERED, Message::Codeword { sync: 4, msg: 14 }, Some(RATE_HOLD)),
    (2300, REGISTERED, Message::Codeword { sync: 1, msg: 1 }, Some(RATE_HOLD)),
    (2300, REGISTERED, Message::Codeword { sync: 1, msg: 6 }, Some(RATE_DOWN)),
    (2300, REGISTERED, Message::Codeword { sync: 1, msg: 7 }, Some(RATE_UP)),
    (2300, REGISTERED, Message::Codeword { sync: 1, msg: 9 }, Some(RATE_UP)),
    (2300, REGISTERED, Message::Codeword { sync: 1, msg: 5 }, Some(RATE_UP)),
    (2300, REGISTERED, Message::Codeword { sync: 1, msg: 8 }, Some(RATE_UP)),
    (2300, REGISTERED, Message::Codeword { sync: 1, msg: 2 }, Some(REPEAT_REQUEST)),
    (2300, N1CALL, Message::Codeword { sync: 4, msg: 49 }, None),
    (2300, N1CALL, Message::Codeword { sync: 4, msg: 50 }, None),
    (2300, N1CALL, Message::Codeword { sync: 4, msg: 14 }, None),
    (2300, N1CALL, Message::Codeword { sync: 1, msg: 6 }, None),
    (500, REGISTERED, Message::Codeword { sync: 1, msg: 1 }, Some(RATE_HOLD)),
    (500, REGISTERED, Message::Codeword { sync: 4, msg: 14 }, Some(RATE_HOLD)),
    (500, REGISTERED, Message::Codeword { sync: 1, msg: 6 }, Some(RATE_DOWN)),
    (500, REGISTERED, Message::Codeword { sync: 1, msg: 7 }, Some(RATE_UP)),
    (500, REGISTERED, Message::Codeword { sync: 1, msg: 9 }, Some(RATE_UP)),
    (500, REGISTERED, Message::Codeword { sync: 1, msg: 5 }, Some(RATE_UP)),
    (500, REGISTERED, Message::Codeword { sync: 4, msg: 49 }, None),
    (500, REGISTERED, Message::Codeword { sync: 1, msg: 2 }, None),
    (500, REGISTERED, Message::Codeword { sync: 4, msg: 50 }, None),
    (2750, REGISTERED, Message::Codeword { sync: 1, msg: 6 }, Some(RATE_DOWN)),
    (2750, REGISTERED, Message::Codeword { sync: 1, msg: 7 }, Some(RATE_UP)),
    (2750, REGISTERED, Message::Codeword { sync: 1, msg: 9 }, Some(RATE_UP)),
    (2750, REGISTERED, Message::Codeword { sync: 1, msg: 8 }, Some(RATE_UP)),
    (2750, REGISTERED, Message::Codeword { sync: 1, msg: 1 }, Some(RATE_HOLD)),
    (2750, REGISTERED, Message::Codeword { sync: 4, msg: 14 }, Some(RATE_HOLD)),
    (2750, REGISTERED, Message::Codeword { sync: 4, msg: 49 }, None),
    (2750, REGISTERED, Message::Codeword { sync: 1, msg: 5 }, None),
    (2750, REGISTERED, Message::Codeword { sync: 4, msg: 50 }, None),
    (2300, REGISTERED, Message::Request, Some(CONNECT_REQUEST)),
    (2300, REGISTERED, Message::Single { sender: Sender::Caller, family: 0, msg: 46 }, Some(DISCONNECT)),
    (2300, REGISTERED, Message::Single { sender: Sender::Caller, family: 0, msg: 49 }, Some("caller control a")),
    (2300, REGISTERED, Message::Single { sender: Sender::Caller, family: 0, msg: 56 }, Some("caller control b")),
    (2300, REGISTERED, Message::Single { sender: Sender::Caller, family: 0, msg: 55 }, None),
    (2300, REGISTERED, Message::Single { sender: Sender::Caller, family: 0, msg: 12 }, None),
    (2300, REGISTERED, Message::Single { sender: Sender::Caller, family: 0, msg: 13 }, None),
    (2300, REGISTERED, Message::Single { sender: Sender::Caller, family: 0, msg: 14 }, None),
    (2300, REGISTERED, Message::Single { sender: Sender::Caller, family: 0, msg: 21 }, None),
    (2300, REGISTERED, Message::Single { sender: Sender::Caller, family: 1, msg: 55 }, None),
    (2300, REGISTERED, Message::Single { sender: Sender::Caller, family: 1, msg: 56 }, None),
    (2300, REGISTERED, Message::Single { sender: Sender::Caller, family: 1, msg: 13 }, None),
    (2300, REGISTERED, Message::Response, Some(CONNECT_RESPONSE)),
    (2300, REGISTERED, Message::Single { sender: Sender::Listener, family: 1, msg: 19 }, None),
    (2300, REGISTERED, Message::Single { sender: Sender::Listener, family: 1, msg: 2 }, None),
    (2300, REGISTERED, Message::Single { sender: Sender::Listener, family: 0, msg: 19 }, None),
    (2300, N1CALL, Message::Request, Some(CONNECT_REQUEST)),
    (2300, N1CALL, Message::Single { sender: Sender::Caller, family: 0, msg: 3 }, Some(DISCONNECT)),
    (2300, N1CALL, Message::Single { sender: Sender::Caller, family: 0, msg: 54 }, None),
    (2300, N1CALL, Message::Single { sender: Sender::Caller, family: 0, msg: 49 }, None),
    (2300, N1CALL, Message::Single { sender: Sender::Caller, family: 1, msg: 54 }, None),
    (2300, N1CALL, Message::Response, Some(CONNECT_RESPONSE)),
    (500, REGISTERED, Message::Request, Some(CONNECT_REQUEST)),
    (500, REGISTERED, Message::Single { sender: Sender::Caller, family: 0, msg: 13 }, None),
    (500, REGISTERED, Message::Single { sender: Sender::Caller, family: 0, msg: 49 }, None),
    (500, REGISTERED, Message::Response, Some(CONNECT_RESPONSE)),
    (500, REGISTERED, Message::Single { sender: Sender::Listener, family: 0, msg: 9 }, None),
    (500, REGISTERED, Message::Single { sender: Sender::Listener, family: 0, msg: 19 }, None),
    (2750, REGISTERED, Message::Request, Some(CONNECT_REQUEST)),
    (2750, REGISTERED, Message::Single { sender: Sender::Caller, family: 0, msg: 49 }, None),
    (2750, REGISTERED, Message::Single { sender: Sender::Caller, family: 0, msg: 56 }, None),
    (2750, REGISTERED, Message::Single { sender: Sender::Caller, family: 1, msg: 56 }, None),
    (2750, REGISTERED, Message::Response, Some(CONNECT_RESPONSE)),
    (2750, REGISTERED, Message::Single { sender: Sender::Listener, family: 0, msg: 1 }, None),
];

static REGISTERED_CALLS: OnceLock<(String, String)> = OnceLock::new();

/// Names the calls of the [`REGISTERED`] link. The templates are built at their first use, so
/// this is called before it; a second call with other calls is an error.
pub fn set_registered_link(caller: &str, listener: &str) -> Result<(), String> {
    let got = REGISTERED_CALLS.get_or_init(|| (caller.to_string(), listener.to_string()));
    if (got.0.as_str(), got.1.as_str()) != (caller, listener) {
        return Err(format!("registered link already set to {}>{}", got.0, got.1));
    }
    Ok(())
}

/// The calls of catalogue link `link`, if known.
fn link_calls(link: &str) -> Option<(&str, &str)> {
    match link {
        REGISTERED => REGISTERED_CALLS.get().map(|(c, l)| (c.as_str(), l.as_str())),
        N1CALL => Some(("N1CALL", "N0CALL")),
        _ => None,
    }
}

/// The tones of a catalogued burst on the link `caller -> listener`: the payload pairs of a
/// codeword, or every symbol (sync included) of a one-tone burst.
fn message_tones(caller: &str, listener: &str, mode: u32, m: Message) -> Vec<Sym> {
    let set = TableSet::Pre2027;
    let one = |v: Vec<u16>| -> Vec<Sym> { v.into_iter().map(|t| vec![t]).collect() };
    match m {
        Message::Codeword { msg, .. } => {
            let cb = callsign_air::link_codebook(caller, listener, mode, set).expect("catalogue calls");
            cb[&(Sender::Listener, 2, msg)].iter().map(|p| p.to_vec()).collect()
        }
        Message::Single { sender, family, msg } => {
            one(callsign_air::single_tone(caller, listener, mode, sender, family, msg, set).expect("catalogue message"))
        }
        Message::Request => one(callsign_air::connect_request(listener, mode, set).expect("catalogue calls")),
        Message::Response => one(callsign_air::connect_response(listener, mode, set).expect("catalogue calls")),
    }
}

/// A symbol's tones (one or two FFT bins at 512).
pub type Sym = Vec<u16>;

/// Parse "a/b c/d ..." into symbols.
pub fn pairs(text: &str) -> Vec<Sym> {
    text.split_whitespace().map(|s| s.split('/').map(|t| t.parse().unwrap()).collect()).collect()
}

/// Named listener codewords by payload tones.
pub fn codebook() -> &'static HashMap<Vec<Sym>, &'static str> {
    static C: OnceLock<HashMap<Vec<Sym>, &'static str>> = OnceLock::new();
    C.get_or_init(|| {
        all_templates()
            .iter()
            .filter(|t| t.sync > 0)
            .filter_map(|t| t.label.map(|l| (t.payload().to_vec(), l)))
            .collect()
    })
}

// --- the template correlator ----------------------------------------------------------------

/// FFT length of the zero-padded symbol spectra (half-bin resolution).
pub const PAD: usize = 1024;
/// Half-bin shifts searched either way.
pub const SHIFTS: usize = 4;
/// Unpadded bins below this are ignored.
pub const FLOOR_BIN: usize = 8;
/// Score threshold per mode.
pub fn threshold(mode: u32) -> f64 {
    if mode == 500 { 0.55 } else { 0.4 }
}
/// The sliding search's step, and the refinement step (samples).
pub const COARSE_HOP: usize = 32;
pub const FINE_HOP: usize = 8;

pub const SYNC4: &str = "sync4";
pub const SYNC1: &str = "sync1";
pub const RESP23: &str = "resp23";
pub const REQ41: &str = "req41";
pub const SINGLE16: &str = "single16";
pub const SINGLE32: &str = "single32";
pub const CWID: &str = "cwid";

/// One catalogued sequence the correlator looks for.
#[derive(Clone, Debug, PartialEq)]
pub struct Template {
    /// Unique, e.g. `sync4 2300 30/62 37/87`.
    pub name: String,
    /// The bandwidth it belongs to; `None` = every mode.
    pub mode: Option<u32>,
    pub family: &'static str,
    /// Every symbol scored, sync included.
    pub sequence: Vec<Sym>,
    /// Symbols in the whole burst (more than `sequence` for a prefix).
    pub length: usize,
    /// Sync symbols at the head of `sequence`.
    pub sync: usize,
    pub label: Option<&'static str>,
    pub link: &'static str,
    /// `caller` or `listener`.
    pub sender: &'static str,
}

impl Template {
    /// What a match is reported as; templates sharing it do not compete for the margin.
    pub fn identity(&self) -> &str {
        self.label.unwrap_or(&self.name)
    }
    pub fn payload(&self) -> &[Sym] {
        &self.sequence[self.sync..]
    }
}

fn single_family(n: usize) -> &'static str {
    match n {
        16 => SINGLE16,
        23 => RESP23,
        32 => SINGLE32,
        _ => REQ41,
    }
}

/// Every template, in catalogue order.
pub fn all_templates() -> &'static [Template] {
    static T: OnceLock<Vec<Template>> = OnceLock::new();
    T.get_or_init(|| {
        let mut out = vec![
            Template {
                name: format!("{REQ41} prefix"),
                mode: None,
                family: REQ41,
                sequence: CONNECT_PREFIX.iter().map(|&t| vec![t]).collect(),
                length: 41,
                sync: 0,
                label: Some(CONNECT_REQUEST),
                link: SHARED,
                sender: "caller",
            },
            Template {
                name: format!("{RESP23} prefix"),
                mode: None,
                family: RESP23,
                sequence: CONNECT_RESPONSE_PREFIX.iter().map(|&t| vec![t]).collect(),
                length: 23,
                sync: 0,
                label: Some(CONNECT_RESPONSE),
                link: SHARED,
                sender: "listener",
            },
        ];
        for &(mode, link, m, label) in CATALOGUE {
            let Some((caller, listener)) = link_calls(link) else { continue };
            let tones = message_tones(caller, listener, mode, m);
            let suffix = if link == REGISTERED { "" } else { " N1CALL" };
            match m {
                Message::Codeword { sync, .. } => {
                    let head: Vec<String> = tones[..2].iter().map(|p| format!("{}/{}", p[0], p[1])).collect();
                    let mut seq: Vec<Sym> = SYNC[..sync].iter().map(|s| s.to_vec()).collect();
                    seq.extend(tones.iter().cloned());
                    out.push(Template {
                        name: format!("sync{sync} {mode} {}{suffix}", head.join(" ")),
                        mode: Some(mode),
                        family: if sync == 4 { SYNC4 } else { SYNC1 },
                        length: seq.len(),
                        sequence: seq,
                        sync,
                        label,
                        link,
                        sender: "listener",
                    });
                }
                _ => {
                    let family = single_family(tones.len());
                    let sender = match m {
                        Message::Single { sender, .. } => sender.as_str(),
                        Message::Request => "caller",
                        _ => "listener",
                    };
                    out.push(Template {
                        name: format!(
                            "{family} {mode} {}{suffix}",
                            tones[..3].iter().map(|v| v[0].to_string()).collect::<Vec<_>>().join("/")
                        ),
                        mode: Some(mode),
                        family,
                        length: tones.len(),
                        sequence: tones,
                        sync: 0,
                        label,
                        link,
                        sender,
                    });
                }
            }
        }
        out
    })
}

/// A bandwidth given as `2300`, `"2300"` or `"BW2300"`.
pub fn mode_of(mode: &str) -> Result<u32, String> {
    let s = mode.trim().to_uppercase();
    let m: u32 = s.strip_prefix("BW").unwrap_or(&s).parse().map_err(|_| format!("unknown mode {mode:?}"))?;
    if [500, 2300, 2750].contains(&m) { Ok(m) } else { Err(format!("unknown mode {mode:?}; expected one of [500, 2300, 2750]")) }
}

/// The templates a station listening in `mode` can hear.
pub fn templates(mode: u32) -> Vec<&'static Template> {
    all_templates().iter().filter(|t| t.mode.is_none_or(|m| m == mode)).collect()
}

/// One burst that is not a data frame.
///
/// [`read`] fills `start`, `end`, `sync`, `tones`, `fit`, `single`. The correlator fills the
/// rest: `start` is the first symbol carrying the template's tones, `end` the template's full
/// length after where it would have begun, `tones` the template's payload, `fit` = `score`,
/// and `cut` counts the template's leading symbols missing from the audio.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ControlBurst {
    pub start: i64,
    pub end: i64,
    /// Sync symbols matched (1 or 4; 0 none).
    pub sync: usize,
    /// The payload symbols' tones.
    pub tones: Vec<Sym>,
    /// Mean fraction of each symbol's energy in its strongest `TONES` bins.
    pub fit: f64,
    /// ... and in its strongest bin alone.
    pub single: f64,
    /// Correlator: the best template's score.
    pub score: f64,
    /// ... less the best other identity's.
    pub margin: f64,
    /// ... the template's name.
    pub template: String,
    /// ... the mode searched.
    pub mode: u32,
    /// sync4, sync1, resp23, req41, single16/32, cwid.
    pub family: String,
    /// The meaning, where catalogued.
    pub label: Option<String>,
    /// Tone offset found, half-bins (11.7 Hz).
    pub shift: i64,
    /// The CW ID's text.
    pub text: String,
    /// Template symbols before `start` missing from the audio.
    pub cut: usize,
}

impl ControlBurst {
    pub fn seconds(&self) -> f64 {
        (self.end - self.start) as f64 / RATE
    }

    /// What this burst means, where known: the template's label, else the codebook entry
    /// of its payload tones.
    pub fn says(&self) -> Option<&str> {
        if let Some(l) = &self.label {
            return Some(l);
        }
        codebook().get(&self.tones).copied()
    }

    /// What shape this burst is, named by its meaning where known.
    pub fn kind(&self) -> &str {
        if let Some(s) = self.says() {
            return s;
        }
        if !self.template.is_empty() {
            return if self.family == SYNC4 || self.family == SYNC1 { "link control" } else { "tone sequence" };
        }
        if self.sync != 0 {
            if self.tones.len() == PAYLOAD_SYMBOLS {
                return "link control";
            }
            if LONG_SYMBOLS.contains(&self.tones.len()) {
                return "link setup";
            }
            return "control";
        }
        if self.single >= 0.55 {
            return "tone sequence";
        }
        if self.fit >= 0.70 {
            return "control (no sync)";
        }
        "unexplained"
    }
}

impl std::fmt::Display for ControlBurst {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let t0 = self.start as f64 / RATE;
        if !self.template.is_empty() {
            let what = if self.family == CWID { &self.text } else { &self.template };
            return write!(
                f,
                "{t0:8.3}s  {:5.3}s  {:<16} score {:.2} margin {:+.2}  {what}",
                self.seconds(),
                self.kind(),
                self.score,
                self.margin
            );
        }
        let shown: Vec<String> =
            self.tones.iter().take(7).map(|p| p.iter().map(|t| t.to_string()).collect::<Vec<_>>().join("/")).collect();
        write!(
            f,
            "{t0:8.3}s  {:5.3}s  {:<14} sync {} + {:2} symbols  fit {:.2}  {}",
            self.seconds(),
            self.kind(),
            self.sync,
            self.tones.len(),
            self.fit,
            shown.join(" ")
        )
    }
}

// --- numeric helpers ------------------------------------------------------------------------

/// The first element plus the [`pairwise`] sum of the rest (0 when empty).
fn first_plus_pairwise<T: Copy + std::ops::Add<Output = T> + Default>(a: &[T]) -> T {
    match a.len() {
        0 => T::default(),
        _ => a[0] + pairwise(&a[1..]),
    }
}

fn median(v: &mut [f64]) -> f64 {
    let n = v.len();
    let (below, mid, _) = v.select_nth_unstable_by(n / 2, |a, b| a.partial_cmp(b).unwrap());
    let m = *mid;
    if n % 2 == 1 { m } else { (below.iter().cloned().fold(f64::NEG_INFINITY, f64::max) + m) / 2.0 }
}

fn fft(n: usize) -> Arc<dyn Fft<f64>> {
    static P: OnceLock<std::sync::Mutex<FftPlanner<f64>>> = OnceLock::new();
    P.get_or_init(|| std::sync::Mutex::new(FftPlanner::new())).lock().unwrap().plan_fft_forward(n)
}

/// The power spectrum of `seg` zero-padded to `n` points: |X[k]|^2 for bins 0..=n/2.
pub fn rfft_power(seg: &[f64], n: usize) -> Vec<f64> {
    let f = fft(n);
    let mut buf: Vec<Complex64> = (0..n).map(|i| Complex64::new(seg.get(i).copied().unwrap_or(0.0), 0.0)).collect();
    f.process(&mut buf);
    buf[..n / 2 + 1].iter().map(|c| c.norm_sqr()).collect()
}

/// A (rows x cols) single-precision matrix, row-major.
#[derive(Clone, Debug)]
pub struct Mat {
    pub rows: usize,
    pub cols: usize,
    pub data: Vec<f32>,
}

impl Mat {
    fn zeros(rows: usize, cols: usize) -> Mat {
        Mat { rows, cols, data: vec![0.0; rows * cols] }
    }
    #[inline]
    pub fn at(&self, r: usize, c: usize) -> f32 {
        self.data[r * self.cols + c]
    }
    #[inline]
    fn row(&self, r: usize) -> &[f32] {
        &self.data[r * self.cols..(r + 1) * self.cols]
    }
}

/// The `tones` strongest FFT bins of each of `count` symbols from `start` (bins below 8
/// ignored), ascending. Equal powers rank by bin, higher bin first.
pub fn symbol_tones(x: &[f64], start: i64, count: usize, n: usize, tones: usize) -> Vec<Sym> {
    let mut out = Vec::new();
    for i in 0..count {
        let a = start + (i * n) as i64;
        if a < 0 || a as usize + n > x.len() {
            break;
        }
        let mut p = rfft_power(&x[a as usize..a as usize + n], n);
        p[..8].fill(0.0);
        let mut idx: Vec<usize> = (0..p.len()).collect();
        idx.sort_by(|&i, &j| p[i].partial_cmp(&p[j]).unwrap().then(i.cmp(&j)));
        let mut pick: Vec<u16> = idx[idx.len() - tones..].iter().map(|&i| i as u16).collect();
        pick.sort();
        out.push(pick);
    }
    out
}

fn fit(x: &[f64], start: i64, count: usize, n: usize, tones: usize) -> f64 {
    let mut score = 0.0;
    for i in 0..count {
        let a = start + (i * n) as i64;
        if a < 0 || a as usize + n > x.len() {
            break;
        }
        let mut p = rfft_power(&x[a as usize..a as usize + n], n);
        p[..8].fill(0.0);
        let total = first_plus_pairwise(&p);
        if total > 0.0 {
            let mut s = p.clone();
            s.sort_by(|a, b| a.partial_cmp(b).unwrap());
            score += first_plus_pairwise(&s[s.len() - tones..]) / total;
        }
    }
    score / count.max(1) as f64
}

/// Read one burst as a control burst, anchoring on its sync: starts from one symbol before
/// `b0` to two after, in 8-sample steps; the longest sync match wins, then the best fit.
pub fn read(x: &[f64], b0: i64, b1: i64) -> ControlBurst {
    let mut best = ControlBurst { start: b0, end: b1, ..Default::default() };
    let mut start = (b0 - SYMBOL as i64).max(0);
    while start < b0 + 2 * SYMBOL as i64 {
        let head = symbol_tones(x, start, SYNC.len(), SYMBOL, TONES);
        let mut matched = 0;
        for k in 0..SYNC.len().min(head.len()) {
            if head[k] == SYNC[k] {
                matched = k + 1;
            } else {
                break;
            }
        }
        if matched != 0 {
            let count = ((b1 - start).div_euclid(SYMBOL as i64)).max(1) as usize;
            let ft = fit(x, start, count, SYMBOL, TONES);
            if (matched, ft) > (best.sync, best.fit) {
                let payload = start + (matched * SYMBOL) as i64;
                let n = (b1 - payload).div_euclid(SYMBOL as i64).max(0) as usize;
                best = ControlBurst { start: b0, end: b1, sync: matched, tones: symbol_tones(x, payload, n, SYMBOL, TONES), fit: ft, ..Default::default() };
            }
        }
        start += 8;
    }
    if best.sync != 0 {
        return best;
    }
    let count = ((b1 - b0).div_euclid(SYMBOL as i64)).max(1) as usize;
    ControlBurst {
        start: b0,
        end: b1,
        tones: symbol_tones(x, b0, count, SYMBOL, TONES),
        fit: fit(x, b0, count, SYMBOL, TONES),
        single: fit(x, b0, count, SYMBOL, 1),
        ..Default::default()
    }
}

/// Read every burst as a control burst, in order.
pub fn read_all(x: &[f64], bursts: &[(i64, i64)]) -> Vec<ControlBurst> {
    bursts.iter().map(|&(a, b)| read(x, a, b)).collect()
}

/// Power spectra (zero-padded to PAD) of the 512-sample symbols starting at lo, lo + hop,
/// ... below hi, half-bins below 2 * FLOOR_BIN zeroed: (first start, rows).
fn power(x: &[f64], lo: i64, hi: i64, hop: usize) -> (i64, Vec<Vec<f64>>) {
    let lo = lo.max(0);
    let top = hi.min(x.len() as i64 - SYMBOL as i64 + 1);
    let mut rows = Vec::new();
    let mut s = lo;
    while s < top {
        let mut p = rfft_power(&x[s as usize..s as usize + SYMBOL], PAD);
        p[..2 * FLOOR_BIN].fill(0.0);
        rows.push(p);
        s += hop as i64;
    }
    (lo, rows)
}

/// Each symbol's spectrum as fractions of its whole (unpadded-bin) energy, (half-bin, start).
fn fractions(p: &[Vec<f64>]) -> Mat {
    let mut m = Mat::zeros(PAD / 2 + 1, p.len());
    for (c, row) in p.iter().enumerate() {
        let even: Vec<f64> = row.iter().step_by(2).copied().collect();
        let tot = first_plus_pairwise(&even) + 1e-20;
        for (r, &v) in row.iter().enumerate() {
            m.data[r * m.cols + c] = (v / tot) as f32;
        }
    }
    m
}

/// Bins of the noise-floor reference per symbol.
pub const NOISE_BINS: f64 = 32.0;
/// Energy above this multiple of the noise mean counts toward a symbol's reference.
pub const LEAK_FLOOR: f64 = 4.0;

fn band_of(temps: &[&Template]) -> (usize, usize) {
    let tones = temps.iter().flat_map(|t| t.sequence.iter().flatten().copied());
    let (mut lo, mut hi) = (u16::MAX, 0u16);
    for t in tones {
        lo = lo.min(t);
        hi = hi.max(t);
    }
    (FLOOR_BIN.max(lo as usize - SHIFTS), hi as usize + SHIFTS)
}

/// The tone band (unpadded bins) a station in mode `m` can hear control bursts in: the mode's
/// message tones ([`callsign_air::mode_tones`]), the sync and connect-prefix tones and every
/// template's, widened by [`SHIFTS`] either way.
pub fn mode_band(m: u32) -> (usize, usize) {
    let (lo, hi) = band_of(&templates(m));
    let fixed = SYNC.iter().flatten().chain(CONNECT_PREFIX.iter()).chain(CONNECT_RESPONSE_PREFIX.iter());
    let (mut a, mut b) = callsign_air::mode_tones(m).unwrap_or((u16::MAX, 0));
    for &t in fixed {
        a = a.min(t);
        b = b.max(t);
    }
    (lo.min(FLOOR_BIN.max(a as usize - SHIFTS)), hi.max(b as usize + SHIFTS))
}

/// Each symbol's spectrum against its exact-symbol reference, (half-bin, start): the
/// symbol's two strongest bins (integer or half-bin grid, whichever holds more) plus the
/// energy elsewhere standing clear of the noise, plus NOISE_BINS bins of the noise floor
/// (the median over `band`).
fn referenced(p: &[Vec<f64>], band: (usize, usize)) -> Mat {
    let mut m = Mat::zeros(PAD / 2 + 1, p.len());
    let (lo, hi) = band;
    let ln2 = std::f64::consts::LN_2;
    for (c, row) in p.iter().enumerate() {
        let even: Vec<f64> = row.iter().step_by(2).copied().collect();
        let odd: Vec<f64> = row.iter().skip(1).step_by(2).copied().collect();
        let mut b = even[lo..=hi].to_vec();
        let floor = median(&mut b);
        let above = LEAK_FLOOR * floor / ln2;
        let refs: Vec<(f64, f64)> = [&even, &odd]
            .iter()
            .map(|g| {
                // the two largest (t2 the largest), as sorting would give them
                let (mut t1, mut t2) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
                for &v in g.iter() {
                    if v >= t2 {
                        t1 = t2;
                        t2 = v;
                    } else if v > t1 {
                        t1 = v;
                    }
                }
                let clip: Vec<f64> = g.iter().map(|&v| (v - above).max(0.0)).collect();
                let rest = first_plus_pairwise(&clip) - ((t1 - above).max(0.0) + (t2 - above).max(0.0));
                (t1 + t2, t1 + t2 + rest)
            })
            .collect();
        let rf = if refs[0].0 >= refs[1].0 { refs[0].1 } else { refs[1].1 };
        let den = rf + NOISE_BINS * floor + 1e-20;
        for (r, &v) in row.iter().enumerate() {
            m.data[r * m.cols + c] = (v / den) as f32;
        }
    }
    m
}

fn spectra(x: &[f64], lo: i64, hi: i64, hop: usize, band: Option<(usize, usize)>) -> (i64, Mat) {
    let (lo, p) = power(x, lo, hi, hop);
    (lo, match band {
        None => fractions(&p),
        Some(b) => referenced(&p, b),
    })
}

/// The weaker tone of a two-tone template's pairs must carry at least this share of the
/// stronger's energy, summed over the template.
pub const TONE_RATIO: f32 = 0.05;

/// Template score at every start in `pt` for every shift: (2 SHIFTS + 1) x starts. A sync
/// template scores the lower of the whole sequence's and the payload's alone; a two-tone
/// template scores 0 where its pairs fail [`TONE_RATIO`].
fn score(pt: &Mat, sequence: &[Sym], step: usize, sync: usize) -> Option<Mat> {
    let nf = pt.cols as i64 - ((sequence.len() - 1) * step) as i64;
    if nf <= 0 {
        return None;
    }
    let nf = nf as usize;
    let nsh = 2 * SHIFTS + 1;
    let mut head = Mat::zeros(nsh, nf);
    let mut acc = Mat::zeros(nsh, nf);
    let mut weak: Option<(Mat, Mat)> = None;
    for (i, tones) in sequence.iter().enumerate() {
        if i == sync {
            head = acc.clone();
        }
        let off = i * step;
        if tones.len() == 2 {
            let (w, s) = weak.get_or_insert_with(|| (Mat::zeros(nsh, nf), Mat::zeros(nsh, nf)));
            for h in 0..nsh {
                let r0 = pt.row(2 * tones[0] as usize - SHIFTS + h);
                let r1 = pt.row(2 * tones[1] as usize - SHIFTS + h);
                for k in 0..nf {
                    let (a, b) = (r0[off + k], r1[off + k]);
                    let idx = h * nf + k;
                    acc.data[idx] += a;
                    acc.data[idx] += b;
                    let lo = a.min(b);
                    w.data[idx] += lo;
                    s.data[idx] += a + b - lo;
                }
            }
        } else {
            for &t in tones {
                for h in 0..nsh {
                    let r = pt.row(2 * t as usize - SHIFTS + h);
                    for k in 0..nf {
                        acc.data[h * nf + k] += r[off + k];
                    }
                }
            }
        }
    }
    let n = sequence.len() as f32;
    let mut out = Mat::zeros(nsh, nf);
    for i in 0..out.data.len() {
        let mut v = acc.data[i] / n;
        if sync != 0 {
            v = v.min((acc.data[i] - head.data[i]) / (sequence.len() - sync) as f32);
        }
        if let Some((w, s)) = &weak {
            if w.data[i] < TONE_RATIO * s.data[i] {
                v = 0.0;
            }
        }
        out.data[i] = v;
    }
    Some(out)
}

/// The CW ID's tones (512-point bins).
pub const CW_MARK: usize = 64;
pub const CW_SPACE: usize = 32;
/// A run of mark/space FSK at least this long is an ID.
pub const CW_MIN_SYMBOLS: usize = 12;
/// A CW ID is read from at most this many symbols from a burst's start (12.8 s; a call and
/// its "DE" take about 100 Morse units): a longer burst is other sound going on.
pub const CW_MAX_SYMBOLS: usize = 300;
/// Mean energy fraction at the two CW tones over a run.
pub const CW_SCORE: f64 = 0.6;

fn max3(pt: &Mat, centre: usize, c: usize) -> f32 {
    pt.at(centre - 1, c).max(pt.at(centre, c)).max(pt.at(centre + 1, c))
}

/// Per start: the energy fraction at the CW tones, each the best of three half-bins.
fn cw_fraction(pt: &Mat) -> Vec<f32> {
    (0..pt.cols).map(|c| max3(pt, 2 * CW_SPACE, c) + max3(pt, 2 * CW_MARK, c)).collect()
}

/// (score, start, shift, template) per template: the best over starts lo..hi in 8-sample
/// steps.
fn best<'a>(x: &[f64], lo: i64, hi: i64, temps: &[&'a Template], band: (usize, usize)) -> Vec<(f64, i64, i64, &'a Template)> {
    let longest = temps.iter().map(|t| t.sequence.len()).max().unwrap();
    let (lo0, pt) = spectra(x, lo, hi + ((longest - 1) * SYMBOL) as i64 + 1, FINE_HOP, Some(band));
    let step = SYMBOL / FINE_HOP;
    let span = ((lo0.max(hi.min(x.len() as i64)) - lo0) / FINE_HOP as i64 + 1) as usize;
    let mut out = Vec::new();
    for &t in temps {
        let Some(s) = score(&pt, &t.sequence, step, t.sync) else {
            out.push((0.0, lo0, 0, t));
            continue;
        };
        let w = span.min(s.cols);
        let (mut bv, mut bh, mut bk) = (f32::NEG_INFINITY, 0, 0);
        for h in 0..s.rows {
            for k in 0..w {
                let v = s.at(h, k);
                if v > bv {
                    (bv, bh, bk) = (v, h, k);
                }
            }
        }
        out.push((bv as f64, lo0 + (bk * FINE_HOP) as i64, bh as i64 - SHIFTS as i64, t));
    }
    out
}

/// A leading template symbol with less than this fraction of energy in its bins is missing.
pub const CUT_FRACTION: f64 = 0.1;

/// Every template's best (score, start, shift) over starts lo..hi in 8-sample steps, the noise
/// floor taken over the templates' own tones.
pub fn best_of<'a>(x: &[f64], lo: i64, hi: i64, temps: &[&'a Template]) -> Vec<(f64, i64, i64, &'a Template)> {
    best(x, lo, hi, temps, band_of(temps))
}

/// The catalogued template of that name.
pub fn template_named(name: &str) -> Option<&'static Template> {
    template_by_name(name)
}

fn template_by_name(name: &str) -> Option<&'static Template> {
    all_templates().iter().find(|t| t.name == name)
}

/// Move a template match's `start` past its leading symbols that are not in the audio.
fn trim(x: &[f64], mut c: ControlBurst) -> ControlBurst {
    let Some(t) = template_by_name(&c.template) else { return c };
    let (_, pt) = spectra(x, c.start, c.start + ((t.sequence.len() - 1) * SYMBOL) as i64 + 1, SYMBOL, None);
    let mut cut = 0;
    for (i, tones) in t.sequence.iter().take(pt.cols).enumerate() {
        let s: f64 = tones.iter().map(|&v| pt.at((2 * v as i64 + c.shift) as usize, i) as f64).sum();
        if s >= CUT_FRACTION {
            break;
        }
        cut = i + 1;
    }
    if cut != 0 {
        c.start += (cut * SYMBOL) as i64;
        c.cut = cut;
    }
    c
}

/// The winner of [`best_of`]'s list, with its margin over the best other identity.
pub fn decide(found: &[(f64, i64, i64, &Template)], m: u32) -> Option<ControlBurst> {
    if found.is_empty() {
        return None;
    }
    let mut f: Vec<_> = found.to_vec();
    f.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
    let (sc, start, shift, t) = f[0];
    let rival = f[1..].iter().find(|g| g.3.identity() != t.identity()).map_or(0.0, |g| g.0);
    Some(ControlBurst {
        start,
        end: start + (t.length * SYMBOL) as i64,
        sync: t.sync,
        tones: t.payload().to_vec(),
        fit: sc,
        score: sc,
        margin: sc - rival,
        template: t.name.clone(),
        mode: m,
        family: t.family.to_string(),
        label: t.label.map(String::from),
        shift,
        ..Default::default()
    })
}

/// A four-sync burst with any payload: scored over its sync alone.
pub fn sync4_any() -> &'static Template {
    static T: OnceLock<Template> = OnceLock::new();
    T.get_or_init(|| Template {
        name: "sync4 ?".into(),
        mode: None,
        family: SYNC4,
        sequence: SYNC.iter().map(|s| s.to_vec()).collect(),
        length: SYNC.len() + PAYLOAD_SYMBOLS,
        sync: 0,
        label: None,
        link: SHARED,
        sender: "",
    })
}
/// The sync-alone score an uncatalogued four-sync codeword needs.
pub const SYNC4_SCORE: f64 = 0.7;

fn structural(x: &[f64], lo: i64, hi: i64, m: u32, rival: f64) -> Option<ControlBurst> {
    let (sc, start, shift, t) = best(x, lo, hi, &[sync4_any()], mode_band(m))[0];
    if sc < SYNC4_SCORE || sc <= rival {
        return None;
    }
    let tones = symbol_tones(x, start + (SYNC.len() * SYMBOL) as i64, PAYLOAD_SYMBOLS, SYMBOL, TONES);
    Some(ControlBurst {
        start,
        end: start + (t.length * SYMBOL) as i64,
        sync: SYNC.len(),
        tones,
        fit: sc,
        score: sc,
        margin: sc - rival,
        template: t.name.clone(),
        mode: m,
        family: SYNC4.into(),
        shift,
        ..Default::default()
    })
}

/// Name the burst found at (b0, b1) by correlation, or `None`: the start is searched from
/// two symbols before `b0` to three after; a template must reach the mode's threshold (or
/// `thr`) with a positive margin; else an uncatalogued four-sync codeword, else a CW ID, each
/// only if it beats the best rejected template.
pub fn recognise(x: &[f64], b0: i64, b1: i64, mode: u32, thr: Option<f64>) -> Option<ControlBurst> {
    let thr = thr.unwrap_or(threshold(mode));
    let s = SYMBOL as i64;
    let c = decide(&best(x, b0 - 2 * s, b0 + 3 * s, &templates(mode), mode_band(mode)), mode);
    if let Some(c) = &c {
        if c.score >= thr && c.margin > 0.0 {
            return Some(trim(x, c.clone()));
        }
    }
    let rival = c.as_ref().map_or(0.0, |c| c.score);
    if let Some(st) = structural(x, b0 - 2 * s, b0 + 3 * s, mode, rival) {
        return Some(st);
    }
    let (text, sc, start, symbols) = cw_read(x, b0, b1.max(b0 + (CW_MIN_SYMBOLS * SYMBOL) as i64).min(b0 + (CW_MAX_SYMBOLS * SYMBOL) as i64));
    if !text.is_empty() && sc >= CW_SCORE && symbols >= CW_MIN_SYMBOLS && sc > rival {
        return Some(ControlBurst {
            start,
            end: start + (symbols * SYMBOL) as i64,
            fit: sc,
            score: sc,
            margin: sc - rival,
            template: CWID.into(),
            mode,
            family: CWID.into(),
            label: Some(CW_ID.into()),
            text,
            ..Default::default()
        });
    }
    None
}

/// For a recognition gate: (identity, score, margin) if (b0, b1) is a control burst.
pub fn is_control(x: &[f64], b0: i64, b1: i64, mode: u32) -> Option<(String, f64, f64)> {
    let c = recognise(x, b0, b1, mode, None)?;
    Some((c.label.clone().unwrap_or(c.template.clone()), c.score, c.margin))
}

/// Indices of the local maxima of the runs of `score` at or above `floor`.
fn peaks(score: &[f32], floor: f32, gap: usize) -> Vec<usize> {
    let idx: Vec<usize> = (0..score.len()).filter(|&i| score[i] >= floor).collect();
    let mut out = Vec::new();
    let mut k = 0;
    while k < idx.len() {
        let mut j = k;
        while j + 1 < idx.len() && idx[j + 1] - idx[j] < gap {
            j += 1;
        }
        let seg = &score[idx[k]..=idx[j]];
        let mut am = 0;
        for (i, &v) in seg.iter().enumerate() {
            if v > seg[am] {
                am = i;
            }
        }
        out.push(idx[k] + am);
        k = j + 1;
    }
    out
}

/// Every catalogued control burst, uncatalogued four-sync codeword and CW ID in `x`, in
/// time order: a coarse search in COARSE_HOP steps over every shift, each template's peaks
/// above 3/4 of its threshold refined over ±1 symbol against every template; overlapping
/// results keep the best score. `block` bounds the starts held at once.
pub fn detect(x: &[f64], mode: u32, thr: Option<f64>, block: usize) -> Vec<ControlBurst> {
    let thr = thr.unwrap_or(threshold(mode));
    let temps = templates(mode);
    let band = mode_band(mode);
    let mut scan: Vec<&Template> = temps.clone();
    scan.push(sync4_any());
    let step = SYMBOL / COARSE_HOP;
    let longest = temps.iter().map(|t| t.sequence.len()).max().unwrap();
    let total = if x.len() >= SYMBOL { (x.len() - SYMBOL) / COARSE_HOP + 1 } else { 0 };
    let mut coarse: Vec<Vec<f32>> = vec![vec![0.0; total]; scan.len()];
    let mut cw = vec![0.0f32; total];
    let mut b = 0;
    while b < total {
        let (_, pw) = power(x, (b * COARSE_HOP) as i64, ((b + block + longest * step) * COARSE_HOP) as i64, COARSE_HOP);
        let cf = cw_fraction(&fractions(&pw));
        let n = block.min(pw.len()).min(cf.len()).min(total - b);
        cw[b..b + n].copy_from_slice(&cf[..n]);
        let pt = referenced(&pw, band);
        for (i, t) in scan.iter().enumerate() {
            if let Some(s) = score(&pt, &t.sequence, step, t.sync) {
                let w = s.cols.min(block);
                for k in 0..w {
                    let mut m = s.at(0, k);
                    for h in 1..s.rows {
                        m = m.max(s.at(h, k));
                    }
                    if b + k < total {
                        coarse[i][b + k] = m;
                    }
                }
            }
        }
        b += block;
    }
    let mut cands: Vec<(f32, i64, &Template)> = Vec::new();
    for (i, t) in scan.iter().enumerate() {
        let is_any = std::ptr::eq(*t, sync4_any());
        let floor = 0.75 * if is_any { SYNC4_SCORE } else { thr };
        for k in peaks(&coarse[i], floor as f32, step) {
            cands.push((coarse[i][k], (k * COARSE_HOP) as i64, t));
        }
    }
    cands.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
    let mut tried: Vec<i64> = Vec::new();
    let mut found: Vec<ControlBurst> = Vec::new();
    let s = SYMBOL as i64;
    for &(_, at, _) in &cands {
        if tried.iter().any(|&a| (at - a).abs() <= s / 2) {
            continue;
        }
        tried.push(at);
        let c = decide(&best(x, at - s, at + s, &temps, band), mode);
        if let Some(c) = &c {
            if c.score >= thr && c.margin > 0.0 {
                found.push(trim(x, c.clone()));
                continue;
            }
        }
        if let Some(st) = structural(x, at - s, at + s, mode, c.as_ref().map_or(0.0, |c| c.score)) {
            found.push(st);
        }
    }
    let spans = cw_spans(x, &cw, mode);
    found.extend(spans);
    found.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap());
    let mut out: Vec<ControlBurst> = Vec::new();
    for c in found {
        if !out.iter().any(|o| c.start < o.end && o.start < c.end) {
            out.push(c);
        }
    }
    out.sort_by_key(|c| c.start);
    out
}

// --- the CW ID ------------------------------------------------------------------------------

/// Morse code -> character.
pub fn morse_char(code: &str) -> Option<char> {
    const T: &[(&str, char)] = &[
        (".-", 'A'), ("-...", 'B'), ("-.-.", 'C'), ("-..", 'D'), (".", 'E'), ("..-.", 'F'), ("--.", 'G'),
        ("....", 'H'), ("..", 'I'), (".---", 'J'), ("-.-", 'K'), (".-..", 'L'), ("--", 'M'), ("-.", 'N'),
        ("---", 'O'), (".--.", 'P'), ("--.-", 'Q'), (".-.", 'R'), ("...", 'S'), ("-", 'T'), ("..-", 'U'),
        ("...-", 'V'), (".--", 'W'), ("-..-", 'X'), ("-.--", 'Y'), ("--..", 'Z'), ("-----", '0'), (".----", '1'),
        ("..---", '2'), ("...--", '3'), ("....-", '4'), (".....", '5'), ("-....", '6'), ("--...", '7'),
        ("---..", '8'), ("----.", '9'), ("-..-.", '/'), ("..--..", '?'), ("-...-", '='),
    ];
    T.iter().find(|(c, _)| *c == code).map(|(_, ch)| *ch)
}

fn cw_spans(x: &[f64], cw: &[f32], m: u32) -> Vec<ControlBurst> {
    let step = SYMBOL / COARSE_HOP;
    if cw.len() < CW_MIN_SYMBOLS * step {
        return vec![];
    }
    let last = (CW_MIN_SYMBOLS - 1) * step;
    let n = cw.len() - last;
    let mean: Vec<f32> = (0..n)
        .map(|i| {
            let mut s = 0.0f32;
            for j in 0..CW_MIN_SYMBOLS {
                s += cw[i + j * step];
            }
            s / CW_MIN_SYMBOLS as f32
        })
        .collect();
    let on: Vec<usize> = (0..n).filter(|&i| mean[i] >= CW_SCORE as f32).collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < on.len() {
        let mut j = i;
        while j + 1 < on.len() && on[j + 1] - on[j] <= step {
            j += 1;
        }
        let b0 = (on[i] * COARSE_HOP) as i64;
        let b1 = ((on[j] + last + step) * COARSE_HOP) as i64;
        let (text, sc, start, symbols) = cw_read(x, b0, b1);
        if !text.is_empty() && sc >= CW_SCORE {
            out.push(ControlBurst {
                start,
                end: start + (symbols * SYMBOL) as i64,
                fit: sc,
                score: sc,
                margin: sc,
                template: CWID.into(),
                mode: m,
                family: CWID.into(),
                label: Some(CW_ID.into()),
                text,
                ..Default::default()
            });
        }
        i = j + 1;
    }
    out
}

/// (text, score, start, symbols) of the mark/space Morse between about b0 and b1.
fn cw_read(x: &[f64], b0: i64, b1: i64) -> (String, f64, i64, usize) {
    let s = SYMBOL as i64;
    let (lo0, pt) = spectra(x, b0 - s, b1 + s, FINE_HOP, None);
    if pt.cols == 0 {
        return (String::new(), 0.0, b0, 0);
    }
    let step = SYMBOL / FINE_HOP;
    let mark: Vec<f32> = (0..pt.cols).map(|c| max3(&pt, 2 * CW_MARK, c)).collect();
    let both = cw_fraction(&pt);
    let mut best = 0;
    let mut bsum = f32::NEG_INFINITY;
    for ph in 0..step {
        let v: Vec<f32> = both.iter().skip(ph).step_by(step).copied().collect();
        let sm = first_plus_pairwise(&v);
        if sm > bsum {
            bsum = sm;
            best = ph;
        }
    }
    let marks: Vec<f32> = mark.iter().skip(best).step_by(step).copied().collect();
    let frac: Vec<f32> = both.iter().skip(best).step_by(step).copied().collect();
    let keep: Vec<usize> = (0..frac.len()).filter(|&i| frac[i] >= 0.5).collect();
    if keep.is_empty() {
        return (String::new(), 0.0, b0, 0);
    }
    let (first, last) = (keep[0], *keep.last().unwrap());
    let bits: Vec<u8> = (first..=last).map(|i| (marks[i] > frac[i] / 2.0) as u8).collect();
    let fr = &frac[first..=last];
    let score = (first_plus_pairwise(fr) / fr.len() as f32) as f64;
    (morse(&bits), score, lo0 + ((best + first * step) * FINE_HOP) as i64, last - first + 1)
}

/// Text of a mark/space sequence at one symbol per Morse unit (dit 1, dah 3; gaps 1/3/7).
pub fn morse(bits: &[u8]) -> String {
    let mut runs: Vec<(u8, usize)> = Vec::new();
    for &b in bits {
        match runs.last_mut() {
            Some(r) if r.0 == b => r.1 += 1,
            _ => runs.push((b, 1)),
        }
    }
    let mut out: Vec<String> = Vec::new();
    let mut letter = String::new();
    for (b, n) in runs {
        if b != 0 {
            letter.push(if n < 2 { '.' } else { '-' });
            continue;
        }
        if n >= 2 && !letter.is_empty() {
            out.push(morse_char(&letter).unwrap_or('?').to_string());
            letter.clear();
        }
        if n >= 5 && out.last().is_some_and(|l| l != " ") {
            out.push(" ".into());
        }
    }
    if !letter.is_empty() {
        out.push(morse_char(&letter).unwrap_or('?').to_string());
    }
    out.concat().trim().to_string()
}

/// The CW ID sent between about b0 and b1, as text (empty if none).
pub fn cwid(x: &[f64], b0: i64, b1: i64) -> String {
    cw_read(x, b0, b1).0
}

// --- structural classes ---------------------------------------------------------------------

/// Group a session's sync-anchored 7-symbol codewords by shape: the commonest payload of
/// each sync length founds a class, and any other within `distance` differing symbols of a
/// founder joins it. One name per burst (`sync4 #1`, ...), `None` for other bursts.
pub fn classes(bursts: &[ControlBurst], distance: usize) -> Vec<Option<String>> {
    type Key = (usize, Vec<Sym>);
    let keys: Vec<Option<Key>> = bursts
        .iter()
        .map(|b| (b.sync != 0 && b.tones.len() >= PAYLOAD_SYMBOLS).then(|| (b.sync, b.tones[..PAYLOAD_SYMBOLS].to_vec())))
        .collect();
    // counts, most common first, ties in first-seen order
    let mut counts: Vec<(Key, usize)> = Vec::new();
    for k in keys.iter().flatten() {
        match counts.iter_mut().find(|(c, _)| c == k) {
            Some(e) => e.1 += 1,
            None => counts.push((k.clone(), 1)),
        }
    }
    counts.sort_by(|a, b| b.1.cmp(&a.1));
    let mut founders: Vec<Key> = Vec::new();
    let mut name: Vec<(Key, String)> = Vec::new();
    for (key, _) in counts {
        let mut joined = None;
        for f in &founders {
            if f.0 == key.0 && key.1.iter().zip(&f.1).filter(|(a, b)| a != b).count() <= distance {
                joined = name.iter().find(|(k, _)| k == f).map(|(_, n)| n.clone());
                break;
            }
        }
        match joined {
            Some(n) => name.push((key, n)),
            None => {
                founders.push(key.clone());
                let k = founders.iter().filter(|f| f.0 == key.0).count();
                name.push((key.clone(), format!("sync{} #{k}", key.0)));
            }
        }
    }
    keys.iter()
        .map(|k| k.as_ref().and_then(|k| name.iter().find(|(n, _)| n == k).map(|(_, s)| s.clone())))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalogue() {
        let names: Vec<&str> = all_templates().iter().map(|t| t.name.as_str()).collect();
        let mut u = names.clone();
        u.sort();
        u.dedup();
        assert_eq!(u.len(), names.len());
        let cb = callsign_air::link_codebook("N1CALL", "N0CALL", 2300, TableSet::Pre2027).unwrap();
        let ack: Vec<Sym> = cb[&(Sender::Listener, 2, 49)].iter().map(|p| p.to_vec()).collect();
        assert!(all_templates().iter().any(|t| t.link == N1CALL && t.payload() == ack.as_slice()));
    }

    #[test]
    fn morse_text() {
        assert_eq!(morse(&[1, 0, 1, 1, 1]), "A");
        assert_eq!(morse(&[1, 1, 1, 0, 1, 0, 0, 0, 0, 0, 1]), "N E");
    }
}
