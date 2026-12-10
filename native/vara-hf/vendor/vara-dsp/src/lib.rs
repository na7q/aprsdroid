//! `vara-dsp`: the signal-level building blocks of the VARA HF protocol, shared by the
//! VerityRF modem and the observer.
//!
//! Modules:
//! * [`lcg24`] — the 24-bit LCG every table seeds from.
//! * [`table_set`] — the two table sets ([`table_set::TableSet`]: pre-2027, generated; 2027,
//!   read from fixed data) and the 2027 data.
//! * [`vara_tables`] — level records, per-level tables (interleavers, FSK hop and pilots,
//!   pilot masks), trellis, constellations.
//! * [`tables`] — [`tables::Tables`] per bandwidth mode and [`tables::LevelParams`] per level:
//!   whitening PRBS, phase scrambling, OFDM pilot comb, derived geometry.
//! * [`fec`] — CRC-16/GENIBUS, codeword layout, turbo encoder and BCJR turbo decoder.
//! * [`frames`] — frame layout (control byte, partial frames), `decode_frame`, stream
//!   placement of chunks.
//! * [`compress`] — TEXT dictionary code (decode and encode) and FILES (DEFLATE units).
//! * [`control`] — control-burst catalogue, exact reader, template correlator, CW ID.
//! * [`callsign_air`] — call hashes, the link control codebook, connect request/response,
//!   the listener-hash search, the session header's callsign.
//! * [`demod`] — FSK / PSK / OFDM demodulation to soft bits, detector scores and timing scans,
//!   coarse and fine frequency offsets, burst segmentation by energy.
//! * [`preamble`] — preambles predicted from a station's LCG stream: the stream found from
//!   a decoded frame, frames placed in it, the gate in front of a search.
//! * [`receiver`] — [`receiver::Receiver`]: detector classes, candidates, `decode_burst`'s
//!   passes, burst splitting and joining.
//! * [`requests`] — connect requests found in a continuous stream by their tones.
//! * [`numeric`] — FFTs, FFT convolution, pairwise sums, percentiles, `resample_rational`.
//!
//! Sample rate throughout is 12 kHz ([`tables::RATE`]); audio is `f64`.
pub mod callsign_air;
pub mod compress;
pub mod control;
pub mod demod;
pub mod fec;
pub mod frames;
pub mod lcg24;
pub mod numeric;
pub mod preamble;
pub mod receiver;
pub mod requests;
pub mod table_set;
pub mod tables;
pub mod vara_tables;
