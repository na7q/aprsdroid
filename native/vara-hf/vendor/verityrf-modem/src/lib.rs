//! `verityrf-modem`: VerityRF's link layer (the caller's and the listener's state machines,
//! the link's control vocabulary, the matcher's decision) and its transmit/receive chain on
//! top of `vara-dsp`.
//!
//! Modules:
//! * [`code`] — the control-burst message numbers by meaning, and the poll exchange.
//! * [`name`] — control-burst names (`listener f2 m49 s4`, ...).
//! * [`rules`] — the shared link rules (rate steps, resend / poll-drop / turn levels, families).
//! * [`link_sm`] — the caller ([`link_sm::CallerSM`]).
//! * [`listen_sm`] — the listener ([`listen_sm::ListenerSM`], [`listen_sm::RatePolicy`]).
//! * [`link`] — the link's bursts by name, the preamble stream, the connect response's level.
//! * [`matcher`] — naming a burst as it arrives: the decision over per-message scores.
//! * [`frames`] — frame bodies the caller sends.
//! * [`levels`] — per-level facts (thresholds, flags, frame sizes) per mode.
//! * [`busy`] — the channel-busy detector (a signal standing out of the passband's spectrum).
//! * [`cq`] — the unconnected CQ / beacon frame: body, audio, lead-in matching, S/N line.
//! * [`cwid`] — the Morse CW ID (audio, who sends one).
//! * [`kiss_bcast`] — KISS broadcasts: the air message coder, frames, reassembly, audio.
//! * [`snr`] — the S/N readings of frames and control bursts, and their smoothing.
//! * [`tx`] — control bursts and data frames (FSK, PSK, OFDM, PSK pairs) as audio.
pub mod busy;
pub mod constellation;
pub mod code;
pub mod cq;
pub mod cwid;
pub mod frames;
pub mod kiss_bcast;
pub mod levels;
pub mod link;
pub mod link_sm;
pub mod listen_sm;
pub mod matcher;
pub mod name;
pub mod perf_hint;
pub mod rules;
pub mod rx;
pub mod snr;
pub mod tx;
