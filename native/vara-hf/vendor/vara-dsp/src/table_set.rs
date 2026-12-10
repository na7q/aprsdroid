//! The two table sets of the protocol, and the 2027 set's data.
//!
//! * [`TableSet::Pre2027`]: every table generated from the LCG (per-level tables after seed
//!   43, phase indices after seed 292), link-codebook reseeds at the seed itself.
//! * [`TableSet::Y2027`]: the per-level tables, the OFDM phase scrambling and the 13-carrier
//!   PSK phase scrambling read from fixed data (`data/y2027/`), and every link-codebook reseed
//!   at the seed + 687. Level records, whitening PRBS, constellations and trellis are the same
//!   in both sets.
//!
//! A station uses one set for everything it sends and hears; stations on different sets do not
//! understand each other. [`TableChoice::Auto`] gives [`TableSet::Pre2027`] in every year while
//! [`AUTO_DATE_SWITCH`] is false; set to true, it follows the calendar year at start-up
//! ([`TableSet::for_year`]: 2027 and later use [`TableSet::Y2027`]). [`TableSet::Y2027`] stays
//! available as a fixed choice.
//!
//! Layout of the level data (`levels_*`): big-endian 16-bit values, level 1 to 17, per
//! level the turbo interleaver (k values), then the bit interleaver (n values), then for an
//! FSK level the hop `[column][carrier]` (W - 1 columns), the pilot positions per carrier
//! (the level's pilots each) and per carrier and column the pilot flag and the pilot value;
//! for a PSK/OFDM level per pilot-mask row (first to last row at the row step) the level's
//! pilot marks, then per row the mask of columns 2..W. A 2-byte check word ends the file: CRC-16/GENIBUS of every byte but the last
//! three, big-endian.
//!
//! The files in `data/y2027/` are raw deflate streams of these layouts, stored as base64 text
//! (`*.deflate.b64`, standard alphabet with padding, in lines) so the source holds no binary
//! files; [`unpack_text`] turns one back into the layout.
//!
//! Phase data (`phase_ofdm`, `phase_psk13`): one byte per cell, the phase index v of
//! `exp(2 pi i v / 128)` (0..=128), laid out as the pre-2027 phase indices are.

use std::fmt;
use std::str::FromStr;

/// One of the protocol's two table sets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TableSet {
    /// The tables used before 1 January 2027.
    #[default]
    Pre2027,
    /// The tables used from 1 January 2027.
    Y2027,
}

/// The first year of [`TableSet::Y2027`].
pub const Y2027_FIRST_YEAR: i32 = 2027;
/// Whether [`TableChoice::Auto`] moves to [`TableSet::Y2027`] from [`Y2027_FIRST_YEAR`]. False:
/// VARA HF 4.9.3 and VARA FM 4.4.3 use the pre-2027 tables in every year.
pub const AUTO_DATE_SWITCH: bool = false;
/// What [`TableSet::Y2027`] adds to every link-codebook reseed.
pub const Y2027_SEED_OFFSET: i64 = 687;

impl TableSet {
    /// Both sets, [`TableSet::Pre2027`] first.
    pub const ALL: [TableSet; 2] = [TableSet::Pre2027, TableSet::Y2027];

    /// The set a station that changes tables by the date uses in calendar year `year`.
    pub fn for_year(year: i32) -> TableSet {
        if year >= Y2027_FIRST_YEAR { TableSet::Y2027 } else { TableSet::Pre2027 }
    }

    /// What the link-codebook reseeds add to their seed.
    pub fn seed_offset(self) -> i64 {
        match self {
            TableSet::Pre2027 => 0,
            TableSet::Y2027 => Y2027_SEED_OFFSET,
        }
    }

    /// 0 for [`TableSet::Pre2027`], 1 for [`TableSet::Y2027`].
    pub fn index(self) -> usize {
        self as usize
    }

    /// `"pre2027"` or `"2027"`.
    pub fn as_str(self) -> &'static str {
        match self {
            TableSet::Pre2027 => "pre2027",
            TableSet::Y2027 => "2027",
        }
    }
}

impl fmt::Display for TableSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for TableSet {
    type Err = String;
    /// `pre2027` (also `pre-2027`, `old`) or `2027` (also `y2027`), any case.
    fn from_str(s: &str) -> Result<TableSet, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "pre2027" | "pre-2027" | "old" => Ok(TableSet::Pre2027),
            "2027" | "y2027" => Ok(TableSet::Y2027),
            _ => Err(format!("table set must be pre2027 or 2027, not {s:?}")),
        }
    }
}

/// A table-set choice: a fixed set, or the set of the current year.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TableChoice {
    /// [`TableSet::Pre2027`], or [`TableSet::for_year`] of the year the station starts in when
    /// [`AUTO_DATE_SWITCH`] is true.
    #[default]
    Auto,
    /// Always this set.
    Fixed(TableSet),
}

impl TableChoice {
    /// The set this choice gives in calendar year `year`.
    pub fn resolve(self, year: i32) -> TableSet {
        match self {
            TableChoice::Auto if AUTO_DATE_SWITCH => TableSet::for_year(year),
            TableChoice::Auto => TableSet::Pre2027,
            TableChoice::Fixed(s) => s,
        }
    }

    /// `"auto"`, `"pre2027"` or `"2027"`.
    pub fn as_str(self) -> &'static str {
        match self {
            TableChoice::Auto => "auto",
            TableChoice::Fixed(s) => s.as_str(),
        }
    }
}

impl fmt::Display for TableChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for TableChoice {
    type Err = String;
    /// `auto`, or a [`TableSet`] name.
    fn from_str(s: &str) -> Result<TableChoice, String> {
        if s.trim().eq_ignore_ascii_case("auto") {
            return Ok(TableChoice::Auto);
        }
        s.parse::<TableSet>().map(TableChoice::Fixed).map_err(|_| format!("table set must be auto, pre2027 or 2027, not {s:?}"))
    }
}

/// Standard base64 (RFC 4648 alphabet, `=` padding) to bytes; whitespace is skipped.
pub fn base64_decode(text: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut acc, mut bits, mut padded) = (0u32, 0u32, false);
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                padded = true;
                continue;
            }
            b' ' | b'\t' | b'\r' | b'\n' => continue,
            _ => return Err(format!("base64: unexpected byte {c:#04x}")),
        };
        if padded {
            return Err("base64: data after the padding".into());
        }
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

/// A table file of `data/y2027/`: base64 text of a raw deflate stream, unpacked.
pub fn unpack_text(text: &str) -> Result<Vec<u8>, String> {
    let packed = base64_decode(text)?;
    miniz_oxide::inflate::decompress_to_vec(&packed).map_err(|e| format!("inflate: {e:?}"))
}

/// A table file's text, unpacked once.
fn inflated(cell: &'static std::sync::OnceLock<Vec<u8>>, text: &str) -> &'static [u8] {
    cell.get_or_init(|| unpack_text(text).expect("2027 table data"))
}

/// The 2027 per-level data of mode index `mode` (0 = 500 Hz, 1 = 2300, 2 = 2750).
pub fn y2027_level_data(mode: usize) -> &'static [u8] {
    static D: [std::sync::OnceLock<Vec<u8>>; 3] = [const { std::sync::OnceLock::new() }; 3];
    let packed: &str = match mode {
        0 => include_str!("../data/y2027/levels_500.deflate.b64"),
        1 => include_str!("../data/y2027/levels_2300.deflate.b64"),
        _ => include_str!("../data/y2027/levels_2750.deflate.b64"),
    };
    inflated(&D[mode.min(2)], packed)
}

/// The 2027 OFDM phase indices: 128 runs of 409, then 128 runs of 60.
pub fn y2027_phase_ofdm() -> &'static [u8] {
    static D: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    inflated(&D, include_str!("../data/y2027/phase_ofdm.deflate.b64"))
}

/// The 2027 13-carrier PSK phase indices: 13 runs of 411, then 13 runs of 60.
pub fn y2027_phase_psk13() -> &'static [u8] {
    static D: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    inflated(&D, include_str!("../data/y2027/phase_psk13.deflate.b64"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn year_and_names() {
        assert_eq!(TableSet::for_year(2026), TableSet::Pre2027);
        assert_eq!(TableSet::for_year(2027), TableSet::Y2027);
        assert_eq!(TableSet::for_year(2031), TableSet::Y2027);
        for s in TableSet::ALL {
            assert_eq!(s.as_str().parse::<TableSet>(), Ok(s));
            assert_eq!(s.as_str().parse::<TableChoice>(), Ok(TableChoice::Fixed(s)));
        }
        assert_eq!("AUTO".parse::<TableChoice>(), Ok(TableChoice::Auto));
        assert_eq!(TableChoice::Auto.resolve(2026), TableSet::Pre2027);
        let in_2027 = if AUTO_DATE_SWITCH { TableSet::Y2027 } else { TableSet::Pre2027 };
        assert_eq!(TableChoice::Auto.resolve(2027), in_2027);
        assert_eq!(TableChoice::Auto.resolve(2031), in_2027);
        assert_eq!(TableChoice::Fixed(TableSet::Y2027).resolve(2026), TableSet::Y2027);
        assert!("2028".parse::<TableSet>().is_err());
    }

    #[test]
    fn base64() {
        assert_eq!(base64_decode("TWFu").unwrap(), b"Man");
        assert_eq!(base64_decode("TWE=").unwrap(), b"Ma");
        assert_eq!(base64_decode("TQ==").unwrap(), b"M");
        assert_eq!(base64_decode("").unwrap(), b"");
        assert_eq!(base64_decode("+/+/\n").unwrap(), [0xfb, 0xff, 0xbf]);
        assert_eq!(base64_decode("aGVs\nbG8=\n").unwrap(), b"hello");
        assert!(base64_decode("TQ==TQ").is_err());
        assert!(base64_decode("T*Q=").is_err());
    }

    #[test]
    fn data_sizes() {
        for (mode, len) in [187_394, 720_716, 872_206].into_iter().enumerate() {
            let b = y2027_level_data(mode);
            assert_eq!(b.len(), len);
            // the check word (the last two bytes, big-endian) is CRC-16/GENIBUS of the data up to,
            // not including, its last byte
            assert_eq!(crate::fec::crc16_genibus(&b[..len - 3]), u16::from_be_bytes([b[len - 2], b[len - 1]]), "mode {mode}");
            assert_eq!(crate::vara_tables::level_tables_in(mode, TableSet::Y2027).len(), 17);
        }
        assert_eq!(y2027_phase_ofdm().len(), 128 * 409 + 128 * 60);
        assert_eq!(y2027_phase_psk13().len(), 13 * 411 + 13 * 60);
        assert!(y2027_phase_ofdm().iter().chain(y2027_phase_psk13()).all(|&v| v <= 128));
    }
}
