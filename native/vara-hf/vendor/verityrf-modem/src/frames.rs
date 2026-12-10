//! Frame bodies the caller sends (before the CRC).
//!
//! A frame is `size + 2` bytes: body, zero fill, CRC-16. Two shapes:
//!
//! ```text
//! full:     [payload fills the frame][control][CRC]
//! partial:  [payload][0x14][flag][zeros][extra][control][CRC]
//! ```
//!
//! The handshake is a partial frame whose payload is the 8-byte session header; the flag byte
//! is the high byte of CRC-16/GENIBUS of the caller's call; `extra` is the level the sender
//! expects the other station's next frame at.

use crate::rules::Compression;

pub const MARKER: u8 = 0x14;
use vara_dsp::callsign_air::CALL_CHARS as ALPHABET;

/// CRC-16/GENIBUS (poly 0x1021 MSB-first, init 0xFFFF, final XOR 0xFFFF).
pub fn crc16_genibus(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 };
        }
    }
    crc ^ 0xFFFF
}

pub fn call_flag(call: &str) -> u8 {
    let bytes: Vec<u8> = call.chars().map(|c| c as u32 as u8).collect();
    (crc16_genibus(&bytes) >> 8) as u8
}

pub fn compression_bits(c: Compression) -> u8 {
    match c {
        Compression::Off => 0,
        Compression::Text => 2,
        Compression::Files => 4,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameError {
    BadCall(String),
    TooLong,
    FullSize { want: usize, got: usize },
}

impl std::fmt::Display for FrameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FrameError::BadCall(c) => write!(f, "bad call for a session header: {c:?}"),
            FrameError::TooLong => f.write_str("payload too long for a partial frame of this size"),
            FrameError::FullSize { want, got } => {
                write!(f, "a full frame carries exactly {want} payload bytes, not {got}")
            }
        }
    }
}

impl std::error::Error for FrameError {}

/// Bytes 0-5: seven 6-bit characters and a 6-bit SSID, MSB first; byte 6 zero; byte 7 0x80 |
/// compression bits | registration bit.
pub fn session_header(call: &str, registered: bool, compression: Compression) -> Result<[u8; 8], FrameError> {
    let (base, ssid) = match call.split_once('-') {
        Some((b, s)) => (b, s),
        None => (call, ""),
    };
    if base.chars().count() > 7 {
        return Err(FrameError::BadCall(call.into()));
    }
    let up = base.to_uppercase();
    let mut bits: u64 = 0;
    let mut chars: Vec<u8> = up.bytes().collect();
    chars.resize(7, b' ');
    for c in chars {
        let i = ALPHABET.iter().position(|&a| a == c).ok_or_else(|| FrameError::BadCall(call.into()))?;
        bits = bits << 6 | i as u64;
    }
    let s: u64 = if ssid.is_empty() {
        0
    } else {
        ssid.parse().map_err(|_| FrameError::BadCall(call.into()))?
    };
    bits = bits << 6 | s;
    let b = bits.to_be_bytes();
    let mut out = [0u8; 8];
    out[..6].copy_from_slice(&b[2..8]);
    out[6] = 0;
    out[7] = 0x80 | compression_bits(compression) | registered as u8;
    Ok(out)
}

/// (extra, control): `expect` the level this station expects the other's next frame at
/// (default 6 registered / 4 unregistered).
pub fn trailer(registered: bool, control: u8, expect: Option<i32>) -> [u8; 2] {
    let e = expect.unwrap_or(if registered { 6 } else { 4 });
    [e as u8, control]
}

/// A partial frame's bytes before the CRC; `control` 0xa2 marks a TEXT-coded payload.
pub fn partial_body(
    payload: &[u8],
    call: &str,
    registered: bool,
    size: usize,
    control: u8,
    expect: Option<i32>,
) -> Result<Vec<u8>, FrameError> {
    let tail = trailer(registered, control, expect);
    let mut out = payload.to_vec();
    if payload.len() + tail.len() == size {
        // two bytes more: no marker either, and the control byte says so (0x83)
        out.extend_from_slice(&trailer(registered, control | 0x01, expect));
        return Ok(out);
    }
    if payload.len() + 1 + tail.len() == size {
        // one byte more than the flag leaves room for: the marker, then the trailer
        out.push(MARKER);
        out.extend_from_slice(&tail);
        return Ok(out);
    }
    out.push(MARKER);
    out.push(call_flag(call));
    if out.len() + tail.len() > size {
        return Err(FrameError::TooLong);
    }
    out.resize(size - tail.len(), 0);
    out.extend_from_slice(&tail);
    Ok(out)
}

pub fn handshake_body(
    call: &str,
    registered: bool,
    size: usize,
    compression: Compression,
    expect: Option<i32>,
) -> Result<Vec<u8>, FrameError> {
    let h = session_header(call, registered, compression)?;
    partial_body(&h, call, registered, size, 0x82, expect)
}

pub fn end_of_data_body(call: &str, registered: bool, size: usize, expect: Option<i32>) -> Result<Vec<u8>, FrameError> {
    partial_body(&[], call, registered, size, 0x82, expect)
}

pub fn full_body(payload: &[u8], size: usize, control: u8) -> Result<Vec<u8>, FrameError> {
    if payload.len() + 1 != size {
        return Err(FrameError::FullSize { want: size - 1, got: payload.len() });
    }
    let mut out = payload.to_vec();
    out.push(control);
    Ok(out)
}

/// The caller's call and registration from an 8-byte session header (inverse of
/// `session_header`): (call with `-SSID`, registered, compression).
pub fn parse_header(h: &[u8]) -> (String, bool, Compression) {
    let mut bits: u64 = 0;
    for &b in &h[..6] {
        bits = bits << 8 | b as u64;
    }
    let mut call = String::new();
    for i in 0..7 {
        let c = ((bits >> (48 - 6 * (i + 1))) & 0x3f) as usize;
        call.push(if c < ALPHABET.len() { ALPHABET[c] as char } else { '?' });
    }
    let call = call.trim().to_string();
    let ssid = bits & 0x3f;
    let call = if ssid != 0 { format!("{call}-{ssid}") } else { call };
    let comp = match (h[7] >> 1) & 3 {
        1 => Compression::Text,
        2 => Compression::Files,
        _ => Compression::Off,
    };
    (call, h[7] & 1 != 0, comp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_check_value() {
        assert_eq!(crc16_genibus(b"123456789"), 0xD64E);
    }

    #[test]
    fn header_round_trip() {
        let h = session_header("N0CALL-1", true, Compression::Text).unwrap();
        assert_eq!(parse_header(&h), ("N0CALL-1".to_string(), true, Compression::Text));
        assert_eq!(h[7], 0x83);
    }

    #[test]
    fn partial_shapes() {
        let p = partial_body(&[1, 2, 3], "N0CALL", true, 10, 0x82, None).unwrap();
        assert_eq!(p.len(), 10);
        assert_eq!(&p[3..5], &[MARKER, call_flag("N0CALL")]);
        assert_eq!(&p[8..], &[6, 0x82]);
        let p = partial_body(&[9; 8], "X", false, 10, 0x82, None).unwrap();
        assert_eq!(&p[8..], &[4, 0x83]);
        let p = partial_body(&[9; 7], "X", true, 10, 0x82, Some(5)).unwrap();
        assert_eq!(&p[7..], &[MARKER, 5, 0x82]);
    }
}
