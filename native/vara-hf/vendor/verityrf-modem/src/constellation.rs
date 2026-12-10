//! A decoded frame's received symbol points for a constellation display: the PSK levels'
//! differential estimates per carrier and data column, the OFDM levels' equalised cells, each
//! beside the level's ideal points; the FSK levels' data bits as two bands, each bit's soft
//! value (over the frame's median) placed at ±`FSK_Y` and spread along the frame on the other
//! axis. At most `max` points, taken evenly over the frame.

use std::f64::consts::PI;

use num_complex::Complex64 as C64;
use vara_dsp::demod;
use vara_dsp::receiver::{Context, RxFrame};
use vara_dsp::tables::{Family, LevelParams, Tables};

/// The points of one frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Constellation {
    pub level: usize,
    /// `FSK`, `PSK` or `OFDM`.
    pub family: &'static str,
    /// Bits per symbol.
    pub bits: usize,
    /// Received points (I, Q), the ideal points' scale.
    pub points: Vec<[f32; 2]>,
    /// The level's ideal points.
    pub ideal: Vec<[f32; 2]>,
}

/// Points kept per frame by default.
pub const MAX_POINTS: usize = 400;
/// The FSK bands' height.
pub const FSK_Y: f64 = 0.73;

/// Points further out than this (in the ideal points' scale) are pulled in to it.
pub const CLAMP: f64 = 1.8;

fn keep(all: Vec<C64>, max: usize) -> Vec<[f32; 2]> {
    let n = all.len();
    let step = (n as f64 / max.max(1) as f64).max(1.0);
    let mut out = Vec::with_capacity(n.min(max));
    let mut i = 0.0;
    while (i as usize) < n && out.len() < max {
        let z = all[i as usize];
        let r = z.norm();
        let z = if r > CLAMP { z * (CLAMP / r) } else { z };
        out.push([z.re as f32, z.im as f32]);
        i += step;
    }
    out
}

fn ideal(p: &LevelParams) -> Vec<[f32; 2]> {
    if p.points.is_empty() {
        let m = 1usize << p.bits.max(1);
        return (0..m).map(|k| {
            let a = 2.0 * PI * k as f64 / m as f64;
            [a.cos() as f32, a.sin() as f32]
        }).collect();
    }
    p.points.iter().map(|z| [z.re as f32, z.im as f32]).collect()
}

/// The PSK levels' estimates: each data symbol over the one before on its carrier, the
/// scrambling's step removed.
fn psk_points(c: &Context, p: &LevelParams, t: &Tables) -> Option<Vec<C64>> {
    let bands = c.bands.as_ref()?;
    let off = c.off?;
    let sps = p.sps() as i64;
    let delays = p.delays();
    let mut out = Vec::new();
    for (ci, z) in bands.iter().enumerate() {
        for &k in p.data_columns(ci) {
            let i = k as i64 * sps + off + delays[ci] as i64;
            if !(i + 1 < z.len() as i64 && i - sps >= 0) || k == 0 {
                continue;
            }
            let (zi, zp) = (z[i as usize], z[(i - sps) as usize]);
            let ratio = t.scr13[k][ci].conj() / t.scr13[k - 1][ci].conj();
            let e = zi / zp / ratio;
            if e.re.is_finite() && e.im.is_finite() {
                out.push(e);
            }
        }
    }
    Some(out)
}

/// The OFDM levels' usable equalised cells on the data columns.
fn ofdm_points(c: &Context, p: &LevelParams, t: &Tables) -> Option<Vec<C64>> {
    let start = c.start?;
    let cells = demod::ofdm_cells(&c.view.z, start, p, None)?;
    let scr = t.ofdm_scrambling(p);
    let comb = if p.bits >= 4 { Some(t.comb_reference(p)) } else { None };
    let (est, ok) = demod::ofdm_est(&cells, p, &scr, comb.as_deref());
    let mut out = Vec::new();
    for k in 0..p.carriers {
        for &col in p.data_columns(k) {
            if col < est[k].len() && ok[k][col] {
                out.push(est[k][col]);
            }
        }
    }
    Some(out)
}

/// The FSK levels' bits: x along the frame (-1..1), y the soft value scaled so the median
/// bit sits at ±`FSK_Y`.
fn fsk_points(c: &Context, p: &LevelParams, t: &Tables) -> Option<Vec<C64>> {
    let soft = demod::fsk_soft(&c.view.x, c.start?, p, &t.symbol_map)?;
    let mut mags: Vec<f64> = soft.iter().map(|v| v.abs()).filter(|v| v.is_finite()).collect();
    if mags.is_empty() {
        return None;
    }
    mags.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let med = mags[mags.len() / 2].max(1e-12);
    let n = soft.len().max(2);
    Some(soft.iter().enumerate().filter(|(_, v)| v.is_finite()).map(|(i, &v)| {
        C64::new(-1.0 + 2.0 * i as f64 / (n - 1) as f64, FSK_Y * v / med)
    }).collect())
}

/// The constellation of a decoded frame (its candidate context kept), at most `max` points.
pub fn of_frame(t: &Tables, f: &RxFrame, max: usize) -> Option<Constellation> {
    let c = f.view.as_ref()?;
    let p = t.level(f.frame.level);
    let (family, pts) = match p.family {
        Family::Psk => ("PSK", psk_points(c, p, t)?),
        Family::Ofdm => ("OFDM", ofdm_points(c, p, t)?),
        Family::Fsk => ("FSK", fsk_points(c, p, t)?),
    };
    if pts.is_empty() {
        return None;
    }
    let ideal = if p.family == Family::Fsk {
        let y = FSK_Y as f32;
        vec![[-1.0, y], [1.0, y], [-1.0, -y], [1.0, -y]]
    } else {
        ideal(p)
    };
    Some(Constellation { level: p.level, family, bits: p.bits, points: keep(pts, max), ideal })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Clean frames of each family's levels: every point lies near one of the ideal points.
    #[test]
    fn clean_frames_sit_on_the_ideal_points() {
        use crate::link::PreambleStream;
        use crate::rx::{FrameRx, Stage};
        use crate::tx;
        let mut frx = FrameRx::new(2300, 8, vara_dsp::table_set::TableSet::Pre2027).unwrap();
        frx.points_on = true;
        let t = frx.tables;
        let mut seen = Vec::new();
        for level in 1..=17 {
            let p = t.level(level);
            let body: Vec<u8> = (0..p.k / 8 - 2).map(|i| (i * 13 + level) as u8).collect();
            let f = tx::frame_bytes(&body, p).unwrap();
            let mut st = PreambleStream::with_state(0x2468ac);
            let (a, _) = tx::frame_audio(&f, p, t, &mut st, 48000, tx::AMP, false, None).unwrap();
            let pad = 24000;
            let mut x = vec![0.0; pad];
            x.extend_from_slice(&a);
            x.extend(std::iter::repeat_n(0.0, pad));
            let (fr, _) = frx.decode_at(&x, pad, level, Stage::All, None);
            assert!(fr.unwrap().frame.crc_ok, "L{level}");
            let c = frx.last_points.take();
            let c = c.unwrap_or_else(|| panic!("L{level}: no points"));
            if p.family == Family::Fsk {
                let near = c.points.iter().filter(|z| ((z[1].abs() as f64) - FSK_Y).abs() < 0.3).count();
                assert!(near as f64 >= 0.9 * c.points.len() as f64, "L{level} FSK: {near} of {}", c.points.len());
                seen.push(c.family);
                continue;
            }
            assert!(c.points.len() > 20 && c.points.len() <= MAX_POINTS, "L{level}: {}", c.points.len());
            let near = c.points.iter().filter(|z| c.ideal.iter().any(|q| {
                ((z[0] - q[0]).powi(2) + (z[1] - q[1]).powi(2)).sqrt() < 0.25
            })).count();
            assert!(near as f64 >= 0.95 * c.points.len() as f64, "L{level} {}: {near} of {} near",
                    c.family, c.points.len());
            seen.push(c.family);
        }
        assert!(seen.contains(&"PSK") && seen.contains(&"OFDM") && seen.contains(&"FSK"));
    }

    #[test]
    fn keep_spreads_and_clamps() {
        let v: Vec<C64> = (0..1000).map(|i| C64::new(i as f64 / 100.0, 0.0)).collect();
        let k = keep(v, 100);
        assert_eq!(k.len(), 100);
        assert_eq!(k[0], [0.0, 0.0]);
        assert_eq!(k[1], [0.1, 0.0]);
        assert!(k.iter().all(|z| (z[0] as f64) <= CLAMP + 1e-6));
        assert_eq!(keep(vec![C64::new(0.5, 0.5); 3], 100).len(), 3);
    }
}
