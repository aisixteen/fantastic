//! THE PICTURE CHECK of a capture (#927): a screenshot's PNG read back to its pixels, so a
//! blank picture (one colour over the whole page: nothing drawn) fails the state.
//!
//! The harness takes no image crate, so this reads what Chrome writes and nothing more: 8-bit
//! RGB or RGBA, not interlaced, its zlib stream inflated here (stored, fixed and dynamic
//! blocks) and every row filter undone. `base64` decodes CDP's `Page.captureScreenshot` data.

/// A decoded picture: `w` x `h` pixels, RGBA.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    /// Width.
    pub w: usize,
    /// Height.
    pub h: usize,
    /// Pixels, row by row, 4 bytes each.
    pub rgba: Vec<u8>,
}

/// The share of the picture its most common colour covers at or above which it is blank.
pub const BLANK_SHARE: f64 = 0.998;

impl Image {
    /// The share of pixels the most common colour covers (1.0: one colour).
    #[must_use]
    pub fn dominant_share(&self) -> f64 {
        let mut counts: std::collections::HashMap<[u8; 4], usize> =
            std::collections::HashMap::new();
        for px in self.rgba.as_chunks::<4>().0 {
            *counts.entry(*px).or_default() += 1;
        }
        let total = (self.w * self.h).max(1);
        #[allow(clippy::cast_precision_loss)]
        let share = counts.values().copied().max().unwrap_or(0) as f64 / total as f64;
        share
    }

    /// Blank: one colour covers at least [`BLANK_SHARE`] of it.
    #[must_use]
    pub fn blank(&self) -> bool {
        self.dominant_share() >= BLANK_SHARE
    }
}

/// Standard base64 (padding optional, whitespace skipped).
///
/// # Errors
/// A character outside the alphabet.
pub fn base64(s: &str) -> crate::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut n) = (0u32, 0u32);
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err(format!("base64: {:?} is not in the alphabet", c as char).into()),
        };
        acc = (acc << 6) | u32::from(v);
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((acc >> n) as u8);
        }
    }
    Ok(out)
}

/// The pixels of a PNG.
///
/// # Errors
/// Not a PNG, a form this reader does not take (named), or a broken stream.
pub fn decode(png: &[u8]) -> crate::Result<Image> {
    if png.get(..8) != Some(b"\x89PNG\r\n\x1a\n".as_slice()) {
        return Err("not a PNG (no signature)".into());
    }
    let (mut i, mut ihdr, mut z) = (8, None, Vec::new());
    while i + 8 <= png.len() {
        let n = u32::from_be_bytes(png[i..i + 4].try_into()?) as usize;
        let kind = &png[i + 4..i + 8];
        let data = png
            .get(i + 8..i + 8 + n)
            .ok_or("PNG: a chunk runs past the end")?;
        match kind {
            b"IHDR" => ihdr = Some(data.to_vec()),
            b"IDAT" => z.extend_from_slice(data),
            b"IEND" => break,
            _ => {}
        }
        i += 12 + n;
    }
    let h = ihdr.ok_or("PNG: no IHDR")?;
    if h.len() < 13 {
        return Err("PNG: a short IHDR".into());
    }
    let (w, ht) = (
        u32::from_be_bytes(h[0..4].try_into()?) as usize,
        u32::from_be_bytes(h[4..8].try_into()?) as usize,
    );
    let (depth, ctype, interlace) = (h[8], h[9], h[12]);
    let bpp = match (depth, ctype) {
        (8, 2) => 3,
        (8, 6) => 4,
        _ => {
            return Err(format!(
                "PNG: bit depth {depth}, colour type {ctype} (this reader takes 8-bit RGB or RGBA)"
            )
            .into())
        }
    };
    if interlace != 0 {
        return Err("PNG: interlaced (this reader takes none)".into());
    }
    let raw = inflate(z.get(2..).ok_or("PNG: no zlib header")?)?;
    let stride = w * bpp;
    if raw.len() < ht * (stride + 1) {
        return Err(format!(
            "PNG: {} bytes of pixels, {} wanted",
            raw.len(),
            ht * (stride + 1)
        )
        .into());
    }
    let mut px = vec![0u8; ht * stride];
    for y in 0..ht {
        let f = raw[y * (stride + 1)];
        let src = &raw[y * (stride + 1) + 1..(y + 1) * (stride + 1)];
        for x in 0..stride {
            let a = if x >= bpp {
                px[y * stride + x - bpp]
            } else {
                0
            };
            let b = if y > 0 { px[(y - 1) * stride + x] } else { 0 };
            let c = if x >= bpp && y > 0 {
                px[(y - 1) * stride + x - bpp]
            } else {
                0
            };
            let pred = match f {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                4 => paeth(a, b, c),
                _ => return Err(format!("PNG: row {y} has filter {f}").into()),
            };
            px[y * stride + x] = src[x].wrapping_add(pred);
        }
    }
    let rgba = if bpp == 4 {
        px
    } else {
        px.as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect()
    };
    Ok(Image { w, h: ht, rgba })
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let (ia, ib, ic) = (i16::from(a), i16::from(b), i16::from(c));
    let p = ia + ib - ic;
    let (pa, pb, pc) = ((p - ia).abs(), (p - ib).abs(), (p - ic).abs());
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// The bits of a deflate stream, least significant first.
struct Bits<'a> {
    d: &'a [u8],
    pos: usize,
    acc: u32,
    n: u32,
}

impl Bits<'_> {
    fn take(&mut self, k: u32) -> crate::Result<u32> {
        while self.n < k {
            let b = *self
                .d
                .get(self.pos)
                .ok_or("inflate: the stream ends early")?;
            self.pos += 1;
            self.acc |= u32::from(b) << self.n;
            self.n += 8;
        }
        let v = self.acc & ((1u32 << k) - 1);
        self.acc >>= k;
        self.n -= k;
        Ok(v)
    }
}

/// A canonical Huffman code: how many codes of each length, and the symbols in code order.
struct Huff {
    count: [u16; 16],
    sym: Vec<u16>,
}

impl Huff {
    fn new(lengths: &[u8]) -> Self {
        let mut count = [0u16; 16];
        for &l in lengths {
            count[usize::from(l)] += 1;
        }
        count[0] = 0;
        let mut offs = [0u16; 16];
        for l in 1..16 {
            offs[l] = offs[l - 1] + count[l - 1];
        }
        let mut sym = vec![0u16; lengths.len()];
        for (s, &l) in lengths.iter().enumerate() {
            if l != 0 {
                sym[usize::from(offs[usize::from(l)])] = s as u16;
                offs[usize::from(l)] += 1;
            }
        }
        Self { count, sym }
    }

    fn decode(&self, b: &mut Bits) -> crate::Result<u16> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            code |= b.take(1)? as i32;
            let count = i32::from(self.count[len]);
            if code - count < first {
                return Ok(self.sym[(index + (code - first)) as usize]);
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        Err("inflate: a code longer than 15 bits".into())
    }
}

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
/// The order the code-length code's lengths come in.
const CL_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// A raw deflate stream (RFC 1951), inflated.
///
/// # Errors
/// A broken stream.
pub fn inflate(d: &[u8]) -> crate::Result<Vec<u8>> {
    let mut b = Bits {
        d,
        pos: 0,
        acc: 0,
        n: 0,
    };
    let mut out = Vec::new();
    loop {
        let last = b.take(1)?;
        match b.take(2)? {
            0 => {
                b.acc = 0;
                b.n = 0;
                let hdr = d
                    .get(b.pos..b.pos + 4)
                    .ok_or("inflate: a short stored header")?;
                let len = usize::from(u16::from_le_bytes([hdr[0], hdr[1]]));
                if u16::from_le_bytes([hdr[0], hdr[1]]) != !u16::from_le_bytes([hdr[2], hdr[3]]) {
                    return Err(
                        "inflate: a stored block's length and its complement disagree".into(),
                    );
                }
                out.extend_from_slice(
                    d.get(b.pos + 4..b.pos + 4 + len)
                        .ok_or("inflate: a stored block runs past the end")?,
                );
                b.pos += 4 + len;
            }
            1 => {
                let mut l = [8u8; 288];
                l[144..256].fill(9);
                l[256..280].fill(7);
                block(&mut b, &mut out, &Huff::new(&l), &Huff::new(&[5u8; 30]))?;
            }
            2 => {
                let (nlen, ndist, ncode) = (
                    b.take(5)? as usize + 257,
                    b.take(5)? as usize + 1,
                    b.take(4)? as usize + 4,
                );
                let mut cl = [0u8; 19];
                for &o in &CL_ORDER[..ncode] {
                    cl[o] = b.take(3)? as u8;
                }
                let clh = Huff::new(&cl);
                let mut lens = Vec::with_capacity(nlen + ndist);
                while lens.len() < nlen + ndist {
                    let s = clh.decode(&mut b)?;
                    let (val, rep) = match s {
                        0..=15 => (s as u8, 1),
                        16 => (
                            *lens
                                .last()
                                .ok_or("inflate: a repeat with nothing before it")?,
                            3 + b.take(2)?,
                        ),
                        17 => (0, 3 + b.take(3)?),
                        _ => (0, 11 + b.take(7)?),
                    };
                    lens.extend(std::iter::repeat_n(val, rep as usize));
                }
                if lens.len() != nlen + ndist {
                    return Err("inflate: the code lengths overrun".into());
                }
                block(
                    &mut b,
                    &mut out,
                    &Huff::new(&lens[..nlen]),
                    &Huff::new(&lens[nlen..]),
                )?;
            }
            t => return Err(format!("inflate: block type {t}").into()),
        }
        if last == 1 {
            return Ok(out);
        }
    }
}

fn block(b: &mut Bits, out: &mut Vec<u8>, lit: &Huff, dist: &Huff) -> crate::Result<()> {
    loop {
        let s = lit.decode(b)?;
        match s {
            0..=255 => out.push(s as u8),
            256 => return Ok(()),
            _ => {
                let i = usize::from(s - 257);
                let len = usize::from(*LEN_BASE.get(i).ok_or("inflate: a bad length code")?)
                    + b.take(u32::from(LEN_EXTRA[i]))? as usize;
                let di = usize::from(dist.decode(b)?);
                let back = usize::from(*DIST_BASE.get(di).ok_or("inflate: a bad distance code")?)
                    + b.take(u32::from(DIST_EXTRA[di]))? as usize;
                if back > out.len() {
                    return Err("inflate: a distance before the start".into());
                }
                let from = out.len() - back;
                for k in 0..len {
                    out.push(out[from + k]);
                }
            }
        }
    }
}
