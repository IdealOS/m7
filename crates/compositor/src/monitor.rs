//! What a monitor's EDID says of its colours, and the matrix that corrects for them
//! (#187).
//!
//! Apps draw in sRGB. A monitor whose red, green and blue are others shows them as
//! its own, so on a wide-gamut one everything comes out too saturated. A 3x3 matrix
//! in linear light ([`Monitor::correction`]) turns sRGB's amounts of its primaries
//! into the monitor's amounts of its own that make the same colour. It goes through
//! the same shader as Night Shift's ([`crate::night`]), multiplied into one.
//!
//! The EDID's numbers are the maker's, usually for the panel model, not measured from
//! this one, and its white is left as it is: white stays the monitor's own, as bright
//! as it was. Its gamma isn't corrected, as sRGB's curve and 2.2 are close.

use crate::night::Matrix;

/// A chromaticity: CIE 1931 x and y.
pub type Xy = [f32; 2];

/// sRGB's red, green, blue and white (D65).
pub const SRGB: Primaries =
    Primaries { red: [0.64, 0.33], green: [0.30, 0.60], blue: [0.15, 0.06], white: [0.3127, 0.3290] };

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Primaries {
    pub red: Xy,
    pub green: Xy,
    pub blue: Xy,
    pub white: Xy,
}

/// What an HDR monitor says it can show, nits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hdr {
    /// It takes PQ (HDR10).
    pub pq: bool,
    pub max: Option<f32>,
    pub min: Option<f32>,
}

/// A monitor, from its EDID.
#[derive(Debug, Clone, PartialEq)]
pub struct Monitor {
    /// The maker's three letters, such as `GSM`.
    pub maker: String,
    pub product: u16,
    /// 0 when it has none.
    pub serial: u32,
    pub name: Option<String>,
    /// `None` when they can't be real: no triangle, or white outside it.
    pub primaries: Option<Primaries>,
    pub gamma: Option<f32>,
    /// It takes BT.2020 RGB (its CTA-861 colorimetry block).
    pub bt2020: bool,
    pub hdr: Option<Hdr>,
}

const BLOCK: usize = 128;
/// A correction with no entry further than this from doing nothing isn't worth it: an
/// EDID's ten bits already put an sRGB monitor's 0.004 off. It's about one step of an
/// 8-bit channel.
const NOTHING: f32 = 0.01;

impl Monitor {
    /// `None` for anything that isn't an EDID, or whose first block is damaged.
    pub fn parse(edid: &[u8]) -> Option<Monitor> {
        let base = edid.get(..BLOCK)?;
        if base[..8] != [0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0] || !sums(base) {
            return None;
        }
        let id = u16::from_be_bytes([base[8], base[9]]);
        let letter = |shift: u16| char::from(b'@' + ((id >> shift) & 0x1f) as u8);
        // Ten bits each: the low two packed in bytes 25 and 26, the rest after.
        let at = |high: usize, low: u8| (f32::from(base[high]) * 4.0 + f32::from(low & 3)) / 1024.0;
        let (rg, bw) = (base[25], base[26]);
        let primaries = Primaries {
            red: [at(27, rg >> 6), at(28, rg >> 4)],
            green: [at(29, rg >> 2), at(30, rg)],
            blue: [at(31, bw >> 6), at(32, bw >> 4)],
            white: [at(33, bw >> 2), at(34, bw)],
        };
        let mut monitor = Monitor {
            maker: [letter(10), letter(5), letter(0)].iter().collect(),
            product: u16::from_le_bytes([base[10], base[11]]),
            serial: u32::from_le_bytes([base[12], base[13], base[14], base[15]]),
            name: descriptor(base, 0xfc),
            primaries: primaries.to_xyz().map(|_| primaries),
            gamma: (base[23] != 0xff).then(|| (f32::from(base[23]) + 100.0) / 100.0),
            bt2020: false,
            hdr: None,
        };
        let (blocks, _) = edid.as_chunks::<BLOCK>();
        // CTA-861 extensions, from revision 3 on, which have data blocks.
        for b in blocks.iter().skip(1).filter(|b| b[0] == 2 && b[1] >= 3 && sums(&b[..])) {
            monitor.read_cta(b);
        }
        Some(monitor)
    }

    fn read_cta(&mut self, block: &[u8; BLOCK]) {
        // Data blocks from byte 4 up to where the timings start.
        let mut rest = block.get(4..usize::from(block[2]).min(BLOCK - 1)).unwrap_or_default();
        while let Some((&head, after)) = rest.split_first() {
            let Some((data, next)) = after.split_at_checked(usize::from(head & 0x1f)) else { return };
            rest = next;
            // Tag 7: the tag is the next byte.
            match (head >> 5, data) {
                (7, [5, formats, ..]) => self.bt2020 = formats & 0x80 != 0,
                (7, [6, curves, _, light @ ..]) => {
                    let code = |i: usize| light.get(i).filter(|v| **v != 0).map(|v| f32::from(*v));
                    let max = code(0).map(|v| 50.0 * (v / 32.0).exp2());
                    // Light is the most, the most over a whole frame, then the least.
                    let min = max.zip(code(2)).map(|(m, v)| m * (v / 255.0).powi(2) / 100.0);
                    self.hdr = Some(Hdr { pq: curves & 4 != 0, max, min });
                }
                _ => {}
            }
        }
    }

    /// Its name, or its maker's code and product number.
    pub fn title(&self) -> String {
        self.name.clone().unwrap_or_else(|| format!("{} {:04X}", self.maker, self.product))
    }

    /// Its colours in a line, for the log; not its serial number.
    pub fn describe(&self) -> String {
        let mut text = format!("monitor {} ({} {:04x})", self.title(), self.maker, self.product);
        match self.primaries {
            Some(p) => {
                for (name, [x, y]) in
                    [("red", p.red), ("green", p.green), ("blue", p.blue), ("white", p.white)]
                {
                    text += &format!(", {name} {x:.4} {y:.4}");
                }
            }
            None => text += ", no colours that make sense",
        }
        if let Some(g) = self.gamma {
            text += &format!(", gamma {g:.2}");
        }
        if self.bt2020 {
            text += ", takes BT.2020";
        }
        if let Some(h) = self.hdr {
            text += if h.pq { ", HDR (PQ)" } else { ", HDR" };
            if let Some(max) = h.max {
                text += &format!(" to {max:.0} nits");
            }
        }
        match self.correction() {
            Some(c) => text + &format!("; from sRGB {c:.3?}"),
            None => text + "; near enough to sRGB",
        }
    }

    /// The matrix that shows sRGB's colours right on it, white as it is; `None` when
    /// it's near enough to sRGB, or doesn't say.
    pub fn correction(&self) -> Option<Matrix> {
        let p = self.primaries?;
        // sRGB as it would be with this monitor's white, so white needs nothing.
        let from = adapted(SRGB.to_xyz()?, SRGB.white, p.white);
        let m = multiply(&inverse(&p.to_xyz()?)?, &from);
        let plain = |i: usize, j: usize| f64::from(u8::from(i == j));
        let most = (0..9).map(|n| (m[n / 3][n % 3] - plain(n / 3, n % 3)).abs()).fold(0.0, f64::max);
        (most > f64::from(NOTHING)).then(|| m.map(|r| r.map(|v| v as f32)))
    }
}

/// One matrix for `second` after `first`.
pub fn then(first: &Matrix, second: &Matrix) -> Matrix {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| second[i][k] * first[k][j]).sum()))
}

/// Whether an EDID block's bytes add up, as they must, to a multiple of 256.
fn sums(block: &[u8]) -> bool {
    block.iter().fold(0u8, |a, b| a.wrapping_add(*b)) == 0
}

/// The text of the 18-byte descriptor with `tag`, up to its newline.
fn descriptor(base: &[u8], tag: u8) -> Option<String> {
    let d =
        [54, 72, 90, 108].map(|at| &base[at..at + 18]).into_iter().find(|d| d[..5] == [0, 0, 0, tag, 0])?;
    let text: String = d[5..]
        .iter()
        .take_while(|b| **b != b'\n')
        .map(|b| char::from(*b))
        .filter(|c| !c.is_control())
        .collect();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

type M = [[f64; 3]; 3];

/// A chromaticity as XYZ, with a luminance of 1.
fn xyz([x, y]: Xy) -> [f64; 3] {
    let (x, y) = (f64::from(x), f64::from(y));
    [x / y, 1.0, (1.0 - x - y) / y]
}

impl Primaries {
    /// From linear amounts of the primaries to XYZ, equal amounts making the white at
    /// a luminance of 1. `None` when they make no triangle or white is outside it.
    fn to_xyz(self) -> Option<M> {
        let all = [self.red, self.green, self.blue, self.white];
        if all.iter().any(|c| c[1] <= 0.0 || c[0] <= 0.0 || c[0] + c[1] > 1.0) {
            return None;
        }
        let columns = [self.red, self.green, self.blue].map(xyz);
        let m: M = std::array::from_fn(|i| std::array::from_fn(|j| columns[j][i]));
        // How much of each makes the white.
        let much = apply(&inverse(&m)?, xyz(self.white));
        much.iter().all(|v| *v > 0.0).then(|| m.map(|r| std::array::from_fn(|j| r[j] * much[j])))
    }
}

/// `m` (to XYZ) for a white of `to` instead of `from`, by Bradford's method: scaled
/// in the responses of the eye's cones.
fn adapted(m: M, from: Xy, to: Xy) -> M {
    const CONES: M = [[0.8951, 0.2664, -0.1614], [-0.7502, 1.7135, 0.0367], [0.0389, -0.0685, 1.0296]];
    let (a, b) = (apply(&CONES, xyz(from)), apply(&CONES, xyz(to)));
    let scaled: M = std::array::from_fn(|i| CONES[i].map(|v| v * b[i] / a[i]));
    let back = inverse(&CONES).expect("Bradford's matrix has an inverse");
    multiply(&multiply(&back, &scaled), &m)
}

fn apply(m: &M, v: [f64; 3]) -> [f64; 3] {
    m.map(|r| r[0] * v[0] + r[1] * v[1] + r[2] * v[2])
}

fn multiply(a: &M, b: &M) -> M {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}

fn inverse(m: &M) -> Option<M> {
    // The cofactor of row i, column j, its sign included by going round.
    let c = |i: usize, j: usize| {
        let at = |di: usize, dj: usize| m[(i + di) % 3][(j + dj) % 3];
        at(1, 1) * at(2, 2) - at(1, 2) * at(2, 1)
    };
    let det = (0..3).map(|j| m[0][j] * c(0, j)).sum::<f64>();
    (det.abs() > 1e-6).then(|| std::array::from_fn(|i| std::array::from_fn(|j| c(j, i) / det)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Pi's monitor's numbers (#187), in an EDID without its serial number.
    const LG: Primaries = Primaries {
        red: [0.6514, 0.3320],
        green: [0.3066, 0.6309],
        blue: [0.1504, 0.0596],
        white: [0.3135, 0.3291],
    };

    fn finish(block: &mut [u8]) {
        block[BLOCK - 1] = 0;
        block[BLOCK - 1] = block.iter().fold(0u8, |a, b| a.wrapping_sub(*b));
    }

    fn edid(p: &Primaries) -> Vec<u8> {
        let mut e = vec![0u8; 2 * BLOCK];
        e[..8].copy_from_slice(&[0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0]);
        // G, S, M: five bits each.
        e[8..10].copy_from_slice(&((7u16 << 10) | (19 << 5) | 13).to_be_bytes());
        e[10..12].copy_from_slice(&0x772eu16.to_le_bytes());
        e[23] = 120;
        let bits = |v: f32| (v * 1024.0).round() as u16;
        let c = [p.red, p.green, p.blue, p.white].concat();
        for (i, v) in c.iter().map(|v| bits(*v)).enumerate() {
            e[27 + i] = (v >> 2) as u8;
            e[25 + i / 4] |= ((v & 3) as u8) << (6 - 2 * (i % 4));
        }
        e[72..77].copy_from_slice(&[0, 0, 0, 0xfc, 0]);
        e[77..90].copy_from_slice(b"LG HDR WQHD\n ");
        e[126] = 1;
        finish(&mut e[..BLOCK]);
        // A video block to step over, then colorimetry and HDR.
        let data = [0x42, 1, 2, 0xe3, 5, 0xc0, 0, 0xe6, 6, 5, 1, 89, 80, 50];
        e[BLOCK..BLOCK + 4].copy_from_slice(&[2, 3, 4 + data.len() as u8, 0]);
        e[BLOCK + 4..BLOCK + 4 + data.len()].copy_from_slice(&data);
        finish(&mut e[BLOCK..]);
        e
    }

    fn close(a: Xy, b: Xy) -> bool {
        (a[0] - b[0]).abs() < 0.001 && (a[1] - b[1]).abs() < 0.001
    }

    #[test]
    fn the_pis_monitor_is_read_from_its_edid() {
        let m = Monitor::parse(&edid(&LG)).unwrap();
        assert_eq!((m.maker.as_str(), m.product, m.serial), ("GSM", 0x772e, 0));
        assert_eq!((m.name.as_deref(), m.gamma, m.bt2020), (Some("LG HDR WQHD"), Some(2.2), true));
        let p = m.primaries.unwrap();
        assert!(close(p.red, LG.red) && close(p.green, LG.green), "{p:?}");
        assert!(close(p.blue, LG.blue) && close(p.white, LG.white), "{p:?}");
        let hdr = m.hdr.unwrap();
        assert!(hdr.pq && (hdr.max.unwrap() - 343.7).abs() < 0.5, "{hdr:?}");
        assert!(hdr.min.unwrap() > 0.0 && hdr.min.unwrap() < 1.0, "{hdr:?}");
    }

    #[test]
    fn what_isnt_an_edid_or_is_damaged_is_none() {
        assert_eq!(Monitor::parse(&[]), None);
        assert_eq!(Monitor::parse(&[0; 128]), None);
        let mut bad = edid(&LG);
        bad[30] ^= 1;
        assert_eq!(Monitor::parse(&bad), None, "its sum is wrong");
        assert!(Monitor::parse(&edid(&LG)).unwrap().describe().contains("LG HDR WQHD (GSM 772e), red 0.65"));
        // A damaged extension only loses what's in it, wherever it's cut.
        let whole = edid(&LG);
        for end in BLOCK..whole.len() {
            assert_eq!(Monitor::parse(&whole[..end]).unwrap().hdr, None);
        }
        for i in BLOCK..whole.len() {
            let mut e = whole.clone();
            e[i] = 0xff;
            finish(&mut e[BLOCK..]);
            assert!(Monitor::parse(&e).is_some(), "byte {i}");
        }
    }

    #[test]
    fn primaries_that_cant_be_real_correct_nothing() {
        for p in [
            Primaries { red: [0.0; 2], green: [0.0; 2], blue: [0.0; 2], white: [0.0; 2] },
            Primaries { green: SRGB.red, ..SRGB },
            Primaries { white: [0.6, 0.38], ..SRGB },
        ] {
            let m = Monitor::parse(&edid(&p)).unwrap();
            assert_eq!((m.primaries, m.correction()), (None, None), "{p:?}");
        }
    }

    #[test]
    fn an_srgb_monitor_needs_no_correction() {
        assert_eq!(Monitor::parse(&edid(&SRGB)).unwrap().correction(), None);
    }

    /// The chromaticity `p`'s monitor shows for `rgb`, linear.
    fn shown(p: &Primaries, rgb: [f32; 3]) -> Xy {
        let [x, y, z] = apply(&p.to_xyz().unwrap(), rgb.map(f64::from));
        [(x / (x + y + z)) as f32, (y / (x + y + z)) as f32]
    }

    #[test]
    fn corrected_colours_are_srgbs_and_white_is_the_monitors() {
        // Display P3 with sRGB's white: a wide gamut, so what's right is exact.
        let p3 = Primaries { red: [0.68, 0.32], green: [0.265, 0.69], blue: [0.15, 0.06], ..SRGB };
        let m = Monitor::parse(&edid(&p3)).unwrap();
        let (p, c) = (m.primaries.unwrap(), m.correction().unwrap());
        let column = |j: usize| [c[0][j], c[1][j], c[2][j]];
        for (j, want) in [SRGB.red, SRGB.green, SRGB.blue].into_iter().enumerate() {
            let got = shown(&p, column(j));
            assert!((got[0] - want[0]).abs() < 0.002 && (got[1] - want[1]).abs() < 0.002, "{j}: {got:?}");
        }
        for row in c {
            assert!((row.iter().sum::<f32>() - 1.0).abs() < 1e-5, "white stays full: {row:?}");
        }
        // The known sRGB to P3 matrix.
        assert!((c[0][0] - 0.8225).abs() < 0.01 && (c[0][1] - 0.1774).abs() < 0.01, "{c:?}");
    }

    #[test]
    fn the_pis_monitor_is_corrected_a_little() {
        let c = Monitor::parse(&edid(&LG)).unwrap().correction().unwrap();
        assert!(c[0][0] < 1.0 && c[0][0] > 0.9 && c[1][1] < 1.0 && c[1][1] > 0.9, "{c:?}");
        for row in c {
            assert!((row.iter().sum::<f32>() - 1.0).abs() < 1e-5, "{row:?}");
        }
    }

    #[test]
    fn two_matrices_are_one_in_order() {
        let (a, b) = ([[1.0, 2.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], crate::night::warm(3000.0));
        let v = [0.1, 0.2, 0.3, 1.0];
        let both = crate::night::apply(&then(&a, &b), v);
        let each = crate::night::apply(&b, crate::night::apply(&a, v));
        for (x, y) in both.iter().zip(each) {
            assert!((x - y).abs() < 1e-6);
        }
    }
}
