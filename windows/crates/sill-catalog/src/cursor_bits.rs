//! The pointer's picture from Windows' cursor bitmaps, as straight-alpha BGRA (kind 14). Portable
//! and tested; `cursor` (Windows) reads the bitmaps.
//!
//! A cursor is either a colour bitmap with a 1-bit mask (alpha in the colour bitmap when it has
//! any; else the mask says what is transparent), or monochrome: an AND mask over an XOR mask.
//! Monochrome pixels: AND 0 XOR 0 black, AND 0 XOR 1 white, AND 1 XOR 0 transparent, AND 1 XOR 1
//! "invert the screen" (the I-beam). The device draws a picture, so it cannot invert: those pixels
//! become black with a white edge around them, which reads on light and dark alike.

/// `and` and `xor` are one flag per pixel (`true` = the bit is set); `color` is BGRA, four bytes
/// per pixel, when the cursor has a colour bitmap. Returns BGRA with straight alpha.
pub fn compose(width: usize, height: usize, and: &[bool], color: Option<&[u8]>, xor: Option<&[bool]>) -> Vec<u8> {
    let n = width * height;
    let mut out = vec![0u8; n * 4];
    if and.len() < n {
        return out;
    }
    let mut invert = vec![false; n];
    match color {
        Some(c) if c.len() >= n * 4 => {
            let has_alpha = (0..n).any(|i| c[i * 4 + 3] != 0);
            for i in 0..n {
                let p = &c[i * 4..i * 4 + 4];
                if has_alpha {
                    out[i * 4..i * 4 + 4].copy_from_slice(p);
                } else if !and[i] {
                    out[i * 4..i * 4 + 4].copy_from_slice(&[p[0], p[1], p[2], 255]);
                } else if p[0] | p[1] | p[2] != 0 {
                    invert[i] = true;
                }
            }
        }
        _ => {
            let Some(x) = xor.filter(|x| x.len() >= n) else { return out };
            for i in 0..n {
                match (and[i], x[i]) {
                    (false, false) => out[i * 4..i * 4 + 4].copy_from_slice(&[0, 0, 0, 255]),
                    (false, true) => out[i * 4..i * 4 + 4].copy_from_slice(&[255, 255, 255, 255]),
                    (true, false) => {}
                    (true, true) => invert[i] = true,
                }
            }
        }
    }
    if invert.iter().any(|&v| v) {
        for i in 0..n {
            if invert[i] {
                out[i * 4..i * 4 + 4].copy_from_slice(&[0, 0, 0, 255]);
            }
        }
        // A white edge on the transparent pixels next to an inverted one.
        for y in 0..height {
            for x in 0..width {
                let i = y * width + x;
                if out[i * 4 + 3] != 0 || invert[i] {
                    continue;
                }
                let near = (-1i32..=1).any(|dy| {
                    (-1i32..=1).any(|dx| {
                        let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                        nx >= 0
                            && ny >= 0
                            && (nx as usize) < width
                            && (ny as usize) < height
                            && invert[ny as usize * width + nx as usize]
                    })
                });
                if near {
                    out[i * 4..i * 4 + 4].copy_from_slice(&[255, 255, 255, 255]);
                }
            }
        }
    }
    out
}

/// The smallest rectangle (x, y, w, h) with any visible pixel, so a 32×32 cursor whose arrow
/// fills the top-left 12×19 is sent at that size; `None` when nothing is visible.
pub fn visible_bounds(width: usize, height: usize, bgra: &[u8]) -> Option<(usize, usize, usize, usize)> {
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for y in 0..height {
        for x in 0..width {
            if bgra.get((y * width + x) * 4 + 3).is_some_and(|&a| a != 0) {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x);
                y1 = y1.max(y);
            }
        }
    }
    (x0 != usize::MAX).then(|| (x0, y0, x1 - x0 + 1, y1 - y0 + 1))
}

/// The pixels of `bgra` (`width` wide) inside `(x, y, w, h)`.
pub fn crop(width: usize, bgra: &[u8], (x, y, w, h): (usize, usize, usize, usize)) -> Vec<u8> {
    let mut out = Vec::with_capacity(w * h * 4);
    for row in y..y + h {
        let start = (row * width + x) * 4;
        out.extend_from_slice(&bgra[start..start + w * 4]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monochrome_black_white_clear_and_invert() {
        // 3×1: black, white, clear.
        let out = compose(3, 1, &[false, false, true], None, Some(&[false, true, false]));
        assert_eq!(out, vec![0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 0]);
        // 3×3, all clear but an inverted centre.
        let and = vec![true; 9];
        let mut xor = vec![false; 9];
        xor[4] = true;
        let out = compose(3, 3, &and, None, Some(&xor));
        assert_eq!(&out[16..20], &[0, 0, 0, 255], "the inverted pixel is black");
        for i in [0, 1, 2, 3, 5, 6, 7, 8] {
            assert_eq!(&out[i * 4..i * 4 + 4], &[255, 255, 255, 255], "pixel {i} is the white edge");
        }
    }

    #[test]
    fn colour_uses_its_alpha_or_else_the_mask() {
        let c = [10, 20, 30, 128, 1, 2, 3, 0];
        assert_eq!(compose(2, 1, &[true, true], Some(&c), None), c.to_vec(), "alpha kept as is");
        let c = [10, 20, 30, 0, 0, 0, 0, 0];
        assert_eq!(compose(2, 1, &[false, true], Some(&c), None), vec![10, 20, 30, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn bounds_and_crop() {
        let mut px = vec![0u8; 4 * 4 * 4];
        px[(4 + 2) * 4 + 3] = 255;
        px[(2 * 4 + 1) * 4 + 3] = 255;
        assert_eq!(visible_bounds(4, 4, &px), Some((1, 1, 2, 2)));
        assert_eq!(crop(4, &px, (1, 1, 2, 2)).len(), 16);
        assert_eq!(visible_bounds(4, 4, &[0; 64]), None);
    }
}
