//! VerityRF's CW ID: the Morse identification sent at the end of a link.
//!
//! * Who: a station whose own call is US-format ([`is_us_call`]), in both roles and every
//!   bandwidth, only at the end of a link (or any call with the CW ID option on).
//! * Text: the base call, SSID dropped.
//! * Waveform: a continuous 750 Hz tone at 0.365 of the control-burst peak, plus a 1500 Hz tone
//!   at 0.730 of it keyed on for the Morse marks (one unit = one control symbol, 512 samples at
//!   12 kHz; dah 3, gaps 1 / 3 / 7 units), both from phase 0 at the ID's first sample, then 4
//!   units of the 750 Hz tone alone.
//! * When: the caller sends its disconnect as message 3, [`CALLER_GAP`] of silence and the ID
//!   in the same transmission; the listener holds [`LISTENER_HOLD`] before its ID after a
//!   message 3 ([`LISTENER_LEAD`] otherwise); a caller whose link timed out keys
//!   [`TIMEOUT_LEAD`] before its ID.

use std::f64::consts::PI;

/// Seconds per Morse unit (one control symbol).
pub const UNIT: f64 = 512.0 / 12000.0;
pub const SPACE_HZ: f64 = 750.0;
pub const MARK_HZ: f64 = 1500.0;
/// Of the control-burst peak.
pub const SPACE_AMP: f64 = 0.365;
pub const MARK_AMP: f64 = 0.730;
pub const TAIL_UNITS: usize = 4;
/// Silence between the caller's disconnect burst and its ID, s.
pub const CALLER_GAP: f64 = 0.055;
/// From the listener's PTT ON to its ID after a message-3 disconnect, s.
pub const LISTENER_HOLD: f64 = 2.65;
/// The same hold for a caller after the listener's message 3, s.
pub const CALLER_HOLD: f64 = 2.65;
/// PTT before the ID of a caller whose link timed out, s.
pub const TIMEOUT_LEAD: f64 = 1.27;
/// The listener's own PTT before its ID otherwise, s.
pub const LISTENER_LEAD: f64 = 0.36;

/// The Morse code of a character, if it has one.
pub fn morse(ch: char) -> Option<&'static str> {
    Some(match ch {
        'A' => ".-",
        'B' => "-...",
        'C' => "-.-.",
        'D' => "-..",
        'E' => ".",
        'F' => "..-.",
        'G' => "--.",
        'H' => "....",
        'I' => "..",
        'J' => ".---",
        'K' => "-.-",
        'L' => ".-..",
        'M' => "--",
        'N' => "-.",
        'O' => "---",
        'P' => ".--.",
        'Q' => "--.-",
        'R' => ".-.",
        'S' => "...",
        'T' => "-",
        'U' => "..-",
        'V' => "...-",
        'W' => ".--",
        'X' => "-..-",
        'Y' => "-.--",
        'Z' => "--..",
        '0' => "-----",
        '1' => ".----",
        '2' => "..---",
        '3' => "...--",
        '4' => "....-",
        '5' => ".....",
        '6' => "-....",
        '7' => "--...",
        '8' => "---..",
        '9' => "----.",
        '/' => "-..-.",
        _ => return None,
    })
}

/// The base call: upper case, SSID dropped.
pub fn base_call(call: &str) -> String {
    call.to_uppercase().split('-').next().unwrap_or("").to_string()
}

/// A call that must send a CW ID: a US-format base call of 4-6 characters (prefix K, N or W
/// with an optional letter, or AA-AL; one digit; then 1-4 letters).
pub fn is_us_call(call: &str) -> bool {
    let b = base_call(call);
    let b = b.as_bytes();
    if !(4..=6).contains(&b.len()) {
        return false;
    }
    let tail_ok = |r: &[u8]| (2..=5).contains(&r.len()) && r[0].is_ascii_digit() && r[1..].iter().all(|c| c.is_ascii_uppercase());
    match b[0] {
        b'K' | b'N' | b'W' => tail_ok(&b[1..]) || (b[1].is_ascii_uppercase() && tail_ok(&b[2..])),
        b'A' => (b'A'..=b'L').contains(&b[1]) && tail_ok(&b[2..]),
        _ => false,
    }
}

/// Mark (1) / space (0) per Morse unit; no gap after the last element.
pub fn keying(text: &str) -> Vec<u8> {
    let mut bits = Vec::new();
    for (w, word) in text.to_uppercase().split_whitespace().enumerate() {
        if w > 0 {
            bits.extend([0; 4]); // 3 after the letter + 4 = a 7-unit word gap
        }
        for (i, ch) in word.chars().enumerate() {
            if i > 0 {
                bits.extend([0; 3]);
            }
            for (j, el) in morse(ch).unwrap_or("").chars().enumerate() {
                if j > 0 {
                    bits.push(0);
                }
                let n = if el == '.' { 1 } else { 3 };
                bits.extend(std::iter::repeat_n(1, n));
            }
        }
    }
    bits
}

/// The ID of `call` (its base call) at `rate`, `amp` being the control bursts' peak.
pub fn cw_audio(call: &str, rate: usize, amp: f64) -> Vec<f64> {
    let mut bits = keying(&base_call(call));
    bits.extend([0; TAIL_UNITS]);
    let n_unit = UNIT * rate as f64;
    let n = (bits.len() as f64 * n_unit).round_ties_even() as usize;
    let edge = |k: usize| (k as f64 * n_unit).round_ties_even() as usize;
    let mut key = Vec::with_capacity(n);
    for (k, &b) in bits.iter().enumerate() {
        let len = edge(k + 1) - edge(k);
        key.extend(std::iter::repeat_n(b as f64, len));
    }
    (0..n)
        .map(|i| {
            let t = i as f64 / rate as f64;
            amp * (SPACE_AMP * (2.0 * PI * SPACE_HZ * t).sin() + MARK_AMP * key[i] * (2.0 * PI * MARK_HZ * t).sin())
        })
        .collect()
}

/// The ID's length, s.
pub fn seconds(call: &str) -> f64 {
    (keying(&base_call(call)).len() + TAIL_UNITS) as f64 * UNIT
}

/// `lead` s of silence, then the ID of `call`.
pub fn after(lead: f64, call: &str, rate: usize, amp: f64) -> Vec<f64> {
    let mut a = vec![0.0; (lead * rate as f64) as usize];
    a.extend(cw_audio(call, rate, amp));
    a
}

/// The caller's disconnect burst (message 3) followed by its ID in the same transmission.
pub fn disconnect_with_id(burst: &[f64], call: &str, rate: usize, amp: f64) -> Vec<f64> {
    let mut a = burst.to_vec();
    a.extend(after(CALLER_GAP, call, rate, amp));
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn us_calls() {
        for (c, want) in [
            ("N1CALL", true),   // one-letter prefix N
            ("N0CALL-7", true), // the SSID is dropped
            ("W1CALL", true),   // one-letter prefix W
            ("KA0CAL", true),   // two-letter prefix K + letter
            ("N0CA", true),     // shortest: four characters
            ("AL0AAA", true),   // AL, the last A prefix
            ("AM0CAL", false),  // AM is not a US prefix
            ("Q0CALL", false),  // non-US prefix
            ("Q0CALLX", false), // seven characters
            ("N1", false),      // no suffix
            ("N00CAL", false),  // two digits
        ] {
            assert_eq!(is_us_call(c), want, "{c}");
        }
    }

    #[test]
    fn e_is_one_unit() {
        assert_eq!(keying("E"), vec![1]);
        assert_eq!(keying("ET"), vec![1, 0, 0, 0, 1, 1, 1]);
    }
}
