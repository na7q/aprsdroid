//! Frame decoding and the delivered byte stream.
//!
//! A frame off the air is `[ payload chunk ][ control byte(s) ][ CRC-16 ]`. After the FEC,
//! the receiver un-whitens, packs the bits MSB-first, checks the CRC and says what kind of
//! frame it holds: a data frame (the next slice of the host's stream) or one of the frames
//! that end in a second control byte (connect handshake, end of data).
//!
//! Layout: bit 1 of the control byte (`data[-3]`) marks a **partial** frame whose payload
//! stops at a two-byte marker `0x14 flag`, followed by zero padding and one extra byte before
//! the control byte; with bit 0 also set (control 0x83) the payload fills the frame up to the
//! extra byte with no marker. Bit 5 = compressed chunk.

use crate::callsign_air::CALL_CHARS;
use crate::fec::{self, Trellis};
use crate::tables::{LevelParams, Tables};

/// Handshake byte 7, bits 1-2: the session's compression mode.
pub fn compression_name(code: u8) -> Option<&'static str> {
    match code {
        0 => Some("OFF"),
        1 => Some("TEXT"),
        2 => Some("FILES"),
        _ => None,
    }
}

pub const PARTIAL_MASK: u8 = 0x02;
pub const PARTIAL_VALUE: u8 = 0x02;
/// A partial frame's payload ends at this byte.
pub const MARKER: u8 = 0x14;
/// Largest parity-bit distance between the re-encoded and the received codeword for a CRC
/// pass to count as a decode rather than chance.
pub const CHANCE_DISTANCE: f64 = 0.20;
/// Bytes of a chunk used to find where it belongs in the stream.
pub const ANCHOR: usize = 16;
/// Session header length.
pub const HEADER_BYTES: usize = 8;

/// What kind of frame: `undecoded`, `control` or `data`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameKind {
    Undecoded,
    Control,
    Data,
}

impl FrameKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FrameKind::Undecoded => "undecoded",
            FrameKind::Control => "control",
            FrameKind::Data => "data",
        }
    }
}

/// One decoded frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
    pub level: usize,
    /// `"fsk"`, `"psk"` or `"ofdm"`.
    pub family: String,
    /// First sample of the burst in the recording (12 kHz).
    pub start: i64,
    /// The detector's score for this burst.
    pub score: f64,
    pub crc_ok: bool,
    /// Turbo iterations the FEC needed (0 = none).
    pub iterations: usize,
    /// The whole frame, CRC included.
    pub data: Vec<u8>,
    /// Frequency offset the receiver corrected for.
    pub offset_hz: f64,
    /// This session's header bytes, if the receiver knows them.
    pub header: Vec<u8>,
    /// The second frame of a pair, sent in the same transmission as the frame before it.
    pub pair_second: bool,
}

/// (payload, marker flag, extra byte).
pub type Split<'a> = (&'a [u8], Option<u8>, Option<u8>);

impl Frame {
    /// Is the frame short of payload, ending at the `0x14 flag` marker?
    pub fn partial(&self) -> bool {
        self.data.len() >= 4 && self.crc_ok && (self.data[self.data.len() - 3] & PARTIAL_MASK) == PARTIAL_VALUE
    }

    /// Whether the frame carries host data.
    pub fn kind(&self) -> FrameKind {
        if !self.crc_ok {
            return FrameKind::Undecoded;
        }
        let p = self.payload();
        if p.is_empty() || (!self.header.is_empty() && p == self.header.as_slice()) {
            return FrameKind::Control;
        }
        FrameKind::Data
    }

    /// The frame's layout: (payload, marker flag, extra byte).
    pub fn split(&self) -> Split<'_> {
        let d = &self.data;
        let len = d.len();
        if !self.partial() {
            return (&d[..len.saturating_sub(3)], None, None);
        }
        let body = &d[..len - 4];
        if d[len - 3] & 0x01 != 0 {
            return (body, None, Some(d[len - 4]));
        }
        for i in 0..body.len() {
            if body[i] == MARKER && body.get(i + 2..).is_none_or(|r| r.iter().all(|&b| b == 0)) {
                let flag = body.get(i + 1).copied();
                return (&body[..i], flag, Some(d[len - 4]));
            }
        }
        (&[], None, Some(d[len - 4]))
    }

    /// The data frame's control byte: 0x81/0x99, bit 5 = compressed.
    pub fn control(&self) -> Option<u8> {
        (self.crc_ok && self.data.len() >= 3).then(|| self.data[self.data.len() - 3])
    }

    /// Whether this frame's chunk is compressed (control bit 5).
    pub fn compressed(&self) -> bool {
        self.control().is_some_and(|c| c & 0x20 != 0)
    }

    /// The payload: the whole body, or what precedes the marker if partial.
    pub fn payload(&self) -> &[u8] {
        if self.crc_ok && self.data.len() >= 4 { self.split().0 } else { &[] }
    }

    /// The byte after a partial frame's marker.
    pub fn marker_flag(&self) -> Option<u8> {
        self.split().1
    }

    /// The byte a partial frame carries before its control byte.
    pub fn extra(&self) -> Option<u8> {
        self.split().2
    }

    /// Byte 7 of the connect handshake names the session's compression mode.
    pub fn handshake_compression(&self) -> Option<&'static str> {
        if self.kind() != FrameKind::Control || self.data.len() < 8 {
            return None;
        }
        compression_name((self.data[7] >> 1) & 3)
    }

    /// The calling station's callsign from the session header a handshake carries
    /// (six 6-bit characters, MSB first: 0 = ' ', 1-26 = A-Z, 27-36 = 0-9; byte 5 = SSID).
    /// A character value above 36 prints as '?'.
    pub fn handshake_caller(&self) -> Option<String> {
        if !self.partial() {
            return None;
        }
        let mut h: &[u8] = self.payload();
        let d = &self.data;
        if h.is_empty() && d.len() == 12 && !(d[0] == MARKER && d[2..8].iter().all(|&b| b == 0)) {
            h = &d[..8];
        }
        if h.len() != 8 {
            return None;
        }
        let bits = h[..5].iter().fold(0u64, |a, &b| (a << 8) | b as u64);
        let call: String = (0..6)
            .map(|i| {
                let c = ((bits >> (34 - 6 * i)) & 0x3f) as usize;
                if c < CALL_CHARS.len() { CALL_CHARS[c] as char } else { '?' }
            })
            .collect();
        let mut call = call.trim_end_matches(' ').replace(' ', "?");
        if bits & 0xf != 0 {
            call.push('?');
        }
        match h[5] {
            0 => {}
            1 => call.push_str("-1"),
            _ => call.push_str("-?"),
        }
        (!call.is_empty()).then_some(call)
    }
}

impl std::fmt::Display for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let t = self.start as f64 / 12000.0;
        if !self.crc_ok {
            return write!(f, "{t:8.3}s  L{:<2} {:<4} score {:.3}  CRC FAILED", self.level, self.family, self.score);
        }
        let kind = self.kind();
        let tag = if kind == FrameKind::Data {
            let mut s = format!("data ctl={:#04x}", self.control().unwrap());
            if self.compressed() {
                s += " compressed";
            }
            if self.partial() {
                s += &format!(" partial {}B", self.payload().len());
            }
            s
        } else if self.data.len() >= 4 {
            format!("control ctl={:#04x} extra={:#04x}", self.control().unwrap(), self.data[self.data.len() - 4])
        } else {
            kind.as_str().to_string()
        };
        let afc = if self.offset_hz.abs() >= 0.5 { format!(" {:+.1}Hz", self.offset_hz) } else { String::new() };
        write!(
            f,
            "{t:8.3}s  L{:<2} {:<4} score {:.3}{afc}  {:4} B  it={}  {tag}",
            self.level,
            self.family,
            self.score,
            self.data.len(),
            self.iterations
        )
    }
}

/// The outcome of [`decode_frame`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decoded {
    pub data: Vec<u8>,
    pub crc_ok: bool,
    pub iterations: usize,
}

/// Soft transmit bits to frame bytes: de-interleave into the codeword, turbo-decode,
/// un-whiten, pack, check the CRC (big-endian in the last two bytes) and that the parity
/// bits re-encode within [`CHANCE_DISTANCE`] of the received ones.
pub fn decode_frame(soft_tx: &[f64], p: &LevelParams, tables: &Tables, trellis: &Trellis, max_iterations: usize) -> Decoded {
    let mut c = vec![0.0f64; p.n];
    let n = soft_tx.len().min(p.n);
    for i in 0..n {
        c[p.bit_il[i]] = soft_tx[i];
    }
    let hard: Vec<i8> = c.iter().map(|&x| (x < 0.0) as i8).collect();
    let lay = fec::layout(p.k, p.n, p.rate_sel).expect("layout");
    let mut parity = vec![true; p.n];
    for &i in &lay.sys {
        parity[i] = false;
    }
    let npar = parity.iter().filter(|&&x| x).count();
    let mut accept = |w: &[i8]| -> bool {
        let data = fec::bits_to_bytes(&fec::dewhiten(w, &tables.prbs));
        let m = data.len();
        if !(m > 2 && fec::crc16_genibus(&data[..m - 2]) == u16::from_be_bytes([data[m - 2], data[m - 1]])) {
            return false;
        }
        let re = fec::encode_codeword(w, p, trellis);
        let diff = re.iter().zip(&hard).zip(&parity).filter(|x| *x.1 && x.0.0 != x.0.1).count();
        diff as f64 / npar as f64 <= CHANCE_DISTANCE
    };
    let res = fec::turbo_decode(&c, p, trellis, Some(&mut accept), max_iterations);
    Decoded {
        data: fec::bits_to_bytes(&fec::dewhiten(&res.bits, &tables.prbs)),
        crc_ok: res.accepted,
        iterations: res.iterations,
    }
}

/// Can `payload` be a session header (8 bytes, byte 6 zero, byte 7 bit 7 set)?
pub fn is_header(payload: &[u8]) -> bool {
    payload.len() == HEADER_BYTES && payload[6] == 0 && payload[7] & 0x80 != 0
}

/// Whether `f` carries host bytes: CRC-good, a payload, and not the session header.
pub fn carries_data(f: &Frame) -> bool {
    if !f.crc_ok || f.payload().is_empty() {
        return false;
    }
    f.kind() == FrameKind::Data || !is_header(&f.header)
}

/// Reply labels for [`place_chunks`].
pub const ACK: &str = "ack";
pub const REPEAT: &str = "repeat";

/// A reply burst's label from a control-burst meaning (`ControlBurst::says`).
pub fn reply_label(says: &str) -> Option<&'static str> {
    match says {
        "frame ack" | "rate up" | "rate hold" | "rate down" | "BREAK" | "IDLE" | "GO AHEAD" => Some(ACK),
        "repeat request" | "poll reply" | "NACK" => Some(REPEAT),
        _ => None,
    }
}

/// The level step a listener's reply message commands (`None`: not a rate step).
pub fn rate_step(message: i64) -> Option<i64> {
    match message {
        7 => Some(1),
        5 => Some(2),
        8 => Some(3),
        9 => Some(4),
        6 => Some(-1),
        1 | 14 | 49 | 50 => Some(0),
        _ => None,
    }
}
pub const REPEAT_MESSAGE: i64 = 2;
pub const RESEND_DROPS: [i64; 4] = [1, 2, 3, 4];
pub const POLL_ANSWER: i64 = 19;
pub const POLL_DROPS: [i64; 3] = [1, 2, 3];

/// The levels the caller's next frame can be at after a frame at `level` and the listener's
/// reply `message` (most likely first).
pub fn next_levels(level: Option<i64>, message: Option<i64>, top: i64) -> Vec<i64> {
    let (Some(level), Some(message)) = (level, message) else { return vec![] };
    if message == REPEAT_MESSAGE || message == POLL_ANSWER {
        let drops: &[i64] = if message == REPEAT_MESSAGE { &RESEND_DROPS } else { &POLL_DROPS };
        return drops.iter().map(|d| level - d).filter(|&lv| 1 <= lv && lv <= top).collect();
    }
    match rate_step(message) {
        Some(step) => vec![(level + step).clamp(1, top)],
        None => vec![],
    }
}

/// A burst of the **other** station, as evidence about the sender's last data frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Reply {
    /// First sample, on the frames' clock.
    pub start: i64,
    /// [`ACK`], [`REPEAT`], or `None`.
    pub label: Option<String>,
    /// The listener's message number, where named.
    pub message: Option<i64>,
}

/// What a placed chunk is to its sender's stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChunkStatus {
    /// Bytes not placed before.
    New,
    /// A repeat that reaches past what was held: placed again with its new bytes.
    Resliced,
    /// A retransmission of bytes already placed.
    Repeat,
}

impl ChunkStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            ChunkStatus::New => "new",
            ChunkStatus::Resliced => "resliced",
            ChunkStatus::Repeat => "repeat",
        }
    }
}

/// Where one data frame's chunk went in its sender's stream.
#[derive(Clone, Debug, PartialEq)]
pub struct Placement {
    /// Index into the `frames` slice given to [`place_chunks`].
    pub frame: usize,
    pub pos: usize,
    pub new_from: usize,
    pub status: ChunkStatus,
    /// `first`, `ack`, `turn`, `rise`, `repeat request`, `content`, `partial`, `ambiguous`,
    /// `anchor`, `pair repeat` or `conflict`.
    pub why: &'static str,
    /// The chunk's length.
    pub len: usize,
}

impl Placement {
    pub fn end(&self) -> usize {
        self.pos + self.len
    }
    /// The chunk's bytes that were new to the stream.
    pub fn new_bytes<'a>(&self, frames: &'a [Frame]) -> &'a [u8] {
        &frames[self.frame].payload()[self.new_from - self.pos..]
    }
}

/// Overwrite `out[pos..pos + chunk.len()]` with `chunk`, extending `out` as needed; a
/// `pos` past the end appends at the end.
fn slice_assign(out: &mut Vec<u8>, pos: usize, chunk: &[u8]) {
    let start = pos.min(out.len());
    let stop = (pos + chunk.len()).max(start).min(out.len());
    out.splice(start..stop, chunk.iter().copied());
}

fn find_from(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from > hay.len() {
        return None;
    }
    if needle.is_empty() {
        return Some(from);
    }
    hay[from..].windows(needle.len()).position(|w| w == needle).map(|i| i + from)
}

/// Place each data chunk of **one sender** in its byte stream.
///
/// Stop-and-wait ARQ: a chunk goes either at R (the previous data frame's position: a
/// repeat or reslice) or at N = R + n (the next slice). Decided by behaviour first — a lost
/// frame in between (content anchor), an ACK reply or a turn of the sender's own, the level a
/// reply commanded, a level rise — and by content after; by content, when the previous frame
/// was a pair's second, a chunk that does not fit at R but fits at the pair's first frame's
/// position (the pair sent again from its first frame) goes there. `frames` are the sender's data-chain frames in time
/// order.
pub fn place_chunks(frames: &[Frame], replies: &[Reply], turns: &[i64]) -> Vec<Placement> {
    let mut out: Vec<u8> = Vec::new();
    let mut placed: Vec<Placement> = Vec::new();
    let mut replies: Vec<&Reply> = replies.iter().collect();
    replies.sort_by_key(|r| r.start);
    let mut turns = turns.to_vec();
    turns.sort();
    let mut prev: Option<usize> = None; // index into placed
    let mut lost = false;
    for (fi, f) in frames.iter().enumerate() {
        if !f.crc_ok {
            lost = lost || prev.is_some();
            continue;
        }
        if !carries_data(f) {
            continue;
        }
        let chunk = f.payload();
        let held = out.len();
        let fits = |out: &[u8], pos: usize| -> bool {
            if pos > held {
                return false;
            }
            let n = chunk.len().min(held - pos);
            out[pos..pos + n] == chunk[..n]
        };
        let (pos, why): (usize, &'static str) = match prev {
            None => (held, "first"),
            Some(pi) => {
                let pp = &placed[pi];
                let pf = &frames[pp.frame];
                let (r, n) = (pp.pos, pp.end());
                let pair_first = if pf.pair_second { pi.checked_sub(1).map(|i| placed[i].pos) } else { None };
                // the evidence between the two frames, last in time first
                let mut heard: Vec<(i64, Option<String>, Option<i64>)> = replies
                    .iter()
                    .filter(|x| pf.start < x.start && x.start < f.start)
                    .map(|x| (x.start, x.label.clone(), x.message))
                    .collect();
                heard.extend(turns.iter().filter(|&&t| pf.start < t && t < f.start).map(|&t| (t, Some("turn".to_string()), None)));
                // newest first: by start, then label, then message, descending
                heard.sort_by(|a, b| b.partial_cmp(a).unwrap());
                let (mut said, msg) = heard
                    .iter()
                    .find(|h| h.1.as_deref().is_some_and(|l| !l.is_empty()))
                    .map(|h| (h.1.clone(), h.2))
                    .unwrap_or((None, None));
                let cmd = next_levels(Some(pf.level as i64), msg, 17);
                if !cmd.is_empty() && !cmd.contains(&(f.level as i64)) {
                    said = None;
                }
                let said = said.as_deref();
                if lost {
                    let at = find_from(&out, &chunk[..ANCHOR.min(chunk.len())], r);
                    let mut res = (at.unwrap_or(held), "anchor");
                    if let Some(at) = at {
                        if f.partial() && at + chunk.len() < held {
                            res = if n + chunk.len() >= held && fits(&out, n) { (n, "partial") } else { (held, "partial") };
                        }
                    }
                    res
                } else if said == Some(ACK) || said == Some("turn") {
                    let w = if said == Some(ACK) { "ack" } else { "turn" };
                    (n, if fits(&out, n) { w } else { "conflict" })
                } else if said == Some(REPEAT) && !cmd.is_empty() && fits(&out, r) {
                    (r, "repeat request")
                } else if f.level > pf.level {
                    (n, if fits(&out, n) { "rise" } else { "conflict" })
                } else {
                    let short = f.partial() && chunk.len() < held - r;
                    let at_r = fits(&out, r) && !short;
                    let at_n = fits(&out, n);
                    if at_r && at_n {
                        (r, if said == Some(REPEAT) { "repeat request" } else { "ambiguous" })
                    } else if at_r {
                        (r, "content")
                    } else if let Some(q) = pair_first.filter(|&q| q < r && fits(&out, q)) {
                        // a pair sent again from its first frame
                        (q, "pair repeat")
                    } else if at_n {
                        (n, if short && fits(&out, r) { "partial" } else { "content" })
                    } else {
                        (n, "conflict")
                    }
                }
            }
        };
        let end = pos + chunk.len();
        let again = prev.is_some_and(|pi| placed[pi].pos == pos) || why == "pair repeat";
        let status = if again { if end > held { ChunkStatus::Resliced } else { ChunkStatus::Repeat } } else { ChunkStatus::New };
        slice_assign(&mut out, pos, chunk);
        placed.push(Placement { frame: fi, pos, new_from: pos.max(held.min(end)), status, why, len: chunk.len() });
        prev = Some(placed.len() - 1);
        lost = false;
    }
    placed
}

/// The byte stream [`place_chunks`] built.
pub fn stream_of(frames: &[Frame], placements: &[Placement]) -> Vec<u8> {
    let mut out = Vec::new();
    for p in placements {
        slice_assign(&mut out, p.pos, frames[p.frame].payload());
    }
    out
}

/// Statistics of [`payload_stream`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StreamStats {
    pub frames: usize,
    pub repeats: usize,
    pub resliced: usize,
    pub conflicts: usize,
    pub compressed: usize,
    pub ambiguous: usize,
}

/// Reassemble the host's byte stream from one sender's data frames.
pub fn payload_stream(frames: &[Frame], replies: &[Reply], turns: &[i64]) -> (Vec<u8>, StreamStats) {
    let placed = place_chunks(frames, replies, turns);
    let mut st = StreamStats { frames: placed.len(), ..Default::default() };
    st.compressed = placed.iter().filter(|p| frames[p.frame].compressed()).count();
    let mut out: Vec<u8> = Vec::new();
    for p in &placed {
        let payload = frames[p.frame].payload();
        let a = p.pos.min(out.len());
        let b = p.end().min(out.len()).max(a);
        let held = &out[a..b];
        st.conflicts += (held != &payload[..held.len()]) as usize;
        st.repeats += (p.status == ChunkStatus::Repeat) as usize;
        st.resliced += (p.status == ChunkStatus::Resliced) as usize;
        st.ambiguous += (p.why == "ambiguous") as usize;
        slice_assign(&mut out, p.pos, payload);
    }
    (out, st)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(hex: &str) -> Frame {
        let data = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        Frame { crc_ok: true, data, ..Default::default() }
    }

    /// Full data frames carrying `stream[a..b]`, in order.
    fn chunks(stream: &[u8], cuts: &[(usize, usize)]) -> Vec<Frame> {
        cuts.iter()
            .map(|&(a, b)| {
                let mut data = stream[a..b].to_vec();
                data.extend_from_slice(&[0x80, 0xaa, 0xbb]);
                Frame { crc_ok: true, data, ..Default::default() }
            })
            .collect()
    }

    #[test]
    fn pair_sent_again_from_its_first_frame() {
        let stream: Vec<u8> = (0..400u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        // a pair (0..89, 89..178), then the pair's bytes again from its first frame, sliced
        // smaller, then the rest
        let mut frames = chunks(&stream, &[(0, 89), (89, 178), (0, 47), (47, 136), (136, 225), (225, 314)]);
        frames[1].pair_second = true;
        let (out, st) = payload_stream(&frames, &[], &[]);
        assert_eq!(out, &stream[..314]);
        assert_eq!(st.conflicts, 0);
        let placed = place_chunks(&frames, &[], &[]);
        assert_eq!(placed[2].why, "pair repeat");
        assert_eq!(placed[2].status, ChunkStatus::Repeat);
        assert_eq!(placed[2].pos, 0);
    }

    #[test]
    fn caller_from_header() {
        // header, marker, padding, extra, control 0x82, CRC
        let f = frame("39b0c130c001008114200000000082aabb");
        assert!(f.partial());
        assert_eq!(f.payload(), &[0x39, 0xb0, 0xc1, 0x30, 0xc0, 0x01, 0x00, 0x81]);
        assert_eq!(f.handshake_caller().as_deref(), Some("N0CALL-1"));
        let f = frame("39c0c130c00000801420000000000082aabb");
        assert_eq!(f.handshake_caller().as_deref(), Some("N1CALL"));
    }
}
