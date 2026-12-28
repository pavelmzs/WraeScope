//! Маленький разборщик PNG: ровно то, что отдаёт сайт игры (8 бит на канал, без чересстрочности).

pub struct Img {
    pub w: usize,
    pub h: usize,
    /// Подряд R, G, B, A.
    pub px: Vec<u8>,
}

impl std::fmt::Debug for Img {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Img").field("w", &self.w).field("h", &self.h).finish()
    }
}

/// Картинки вещей маленькие; снимки для проверок выше.
const MAX: usize = if cfg!(test) { 1024 } else { 512 };

pub fn decode(d: &[u8]) -> Option<Img> {
    let mut p = d.strip_prefix(b"\x89PNG\r\n\x1a\n")?;
    let (mut head, mut plte, mut trns, mut z) = (None, &[][..], &[][..], vec![]);
    while p.len() >= 12 {
        let n = u32::from_be_bytes(p[..4].try_into().ok()?) as usize;
        let body = p.get(8..n.checked_add(8)?)?;
        match &p[4..8] {
            b"IHDR" if n >= 13 => head = Some(body),
            b"PLTE" => plte = body,
            b"tRNS" => trns = body,
            b"IDAT" => z.extend_from_slice(body),
            b"IEND" => break,
            _ => {}
        }
        p = p.get(n + 12..)?;
    }
    let h = head?;
    let n = |a: usize| u32::from_be_bytes([h[a], h[a + 1], h[a + 2], h[a + 3]]) as usize;
    let (w, height) = (n(0), n(4));
    let bpp = match h[9] {
        0 | 3 => 1,
        4 => 2,
        2 => 3,
        6 => 4,
        _ => return None,
    };
    if h[8] != 8 || h[12] != 0 || w == 0 || height == 0 || w > MAX || height > MAX {
        return None;
    }
    let row = w * bpp;
    let raw = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&z, (row + 1) * height).ok()?;
    if raw.len() < (row + 1) * height {
        return None;
    }
    let mut prev = vec![0u8; row];
    let mut px = Vec::with_capacity(w * height * 4);
    for line in raw.chunks_exact(row + 1).take(height) {
        let mut cur = line[1..].to_vec();
        for i in 0..row {
            let a = if i >= bpp { cur[i - bpp] } else { 0 } as i32;
            let b = prev[i] as i32;
            let c = if i >= bpp { prev[i - bpp] } else { 0 } as i32;
            let add = match line[0] {
                0 => 0,
                1 => a,
                2 => b,
                3 => (a + b) / 2,
                4 => {
                    let (pa, pb, pc) = ((b - c).abs(), (a - c).abs(), (a + b - 2 * c).abs());
                    if pa <= pb && pa <= pc { a } else if pb <= pc { b } else { c }
                }
                _ => return None,
            };
            cur[i] = cur[i].wrapping_add(add as u8);
        }
        for q in cur.chunks_exact(bpp) {
            px.extend_from_slice(&match h[9] {
                0 => [q[0], q[0], q[0], 255],
                4 => [q[0], q[0], q[0], q[1]],
                2 => [q[0], q[1], q[2], 255],
                6 => [q[0], q[1], q[2], q[3]],
                _ => {
                    let i = q[0] as usize;
                    let c = plte.get(i * 3..i * 3 + 3)?;
                    [c[0], c[1], c[2], trns.get(i).copied().unwrap_or(255)]
                }
            });
        }
        prev = cur;
    }
    Some(Img { w, h: height, px })
}
