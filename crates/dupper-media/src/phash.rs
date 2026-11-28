//! DCT-based perceptual hash: survives re-encoding, resizing and small colour shifts,
//! changes completely for a different picture.

use std::f64::consts::PI;
use std::sync::LazyLock;

/// Input images are `SIDE`×`SIDE` 8-bit grayscale.
pub const SIDE: usize = 32;
/// The hash keeps the `LOW`×`LOW` lowest frequencies.
const LOW: usize = 8;
/// Below this pixel standard deviation an image is "flat" (black frame, fade, solid
/// colour) and its hash would match any other flat image.
const MIN_STDDEV: f64 = 4.0;

/// `COS[u][x]` = cos((2x + 1)·u·π / 2·SIDE), the DCT-II basis.
static COS: LazyLock<[[f64; SIDE]; LOW]> = LazyLock::new(|| {
    let mut c = [[0.0; SIDE]; LOW];
    for (u, row) in c.iter_mut().enumerate() {
        for (x, v) in row.iter_mut().enumerate() {
            *v = ((2 * x + 1) as f64 * u as f64 * PI / (2 * SIDE) as f64).cos();
        }
    }
    c
});

/// 64-bit pHash of a `SIDE`×`SIDE` grayscale image, or `None` if it's flat.
pub fn phash(pixels: &[u8]) -> Option<u64> {
    assert_eq!(pixels.len(), SIDE * SIDE, "expected a {SIDE}x{SIDE} image");
    let n = pixels.len() as f64;
    let mean = pixels.iter().map(|&p| f64::from(p)).sum::<f64>() / n;
    let var = pixels
        .iter()
        .map(|&p| (f64::from(p) - mean).powi(2))
        .sum::<f64>()
        / n;
    if var.sqrt() < MIN_STDDEV {
        return None;
    }

    let c = &*COS;
    // Separable 2-D DCT, computing only the low frequencies we keep.
    let mut rows = [[0.0; LOW]; SIDE];
    for (y, row) in rows.iter_mut().enumerate() {
        let line = &pixels[y * SIDE..(y + 1) * SIDE];
        for (u, out) in row.iter_mut().enumerate() {
            *out = line
                .iter()
                .zip(&c[u])
                .map(|(&p, &k)| f64::from(p) * k)
                .sum();
        }
    }
    let mut coef = [0.0; LOW * LOW];
    for v in 0..LOW {
        for u in 0..LOW {
            coef[v * LOW + u] = (0..SIDE).map(|y| rows[y][u] * c[v][y]).sum();
        }
    }

    // Median of the AC coefficients (DC only reflects overall brightness).
    let mut ac = coef[1..].to_vec();
    ac.sort_by(f64::total_cmp);
    let median = ac[ac.len() / 2];
    Some(
        coef.iter()
            .enumerate()
            .filter(|(_, c)| **c > median)
            .fold(0u64, |h, (i, _)| h | 1 << i),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(f: impl Fn(usize, usize) -> f64) -> Vec<u8> {
        (0..SIDE * SIDE)
            .map(|i| f(i % SIDE, i / SIDE).clamp(0.0, 255.0) as u8)
            .collect()
    }

    fn scene(x: usize, y: usize) -> f64 {
        let (x, y) = (x as f64, y as f64);
        128.0 + 60.0 * (x / 5.0).sin() * (y / 7.0).cos() + 2.0 * x - 1.5 * y
    }

    fn distance(a: u64, b: u64) -> u32 {
        (a ^ b).count_ones()
    }

    #[test]
    fn robust_to_brightness_and_noise() {
        let base = phash(&image(scene)).unwrap();
        let brighter = phash(&image(|x, y| scene(x, y) + 20.0)).unwrap();
        let noisy = phash(&image(|x, y| {
            scene(x, y) + if (x * 7 + y * 13) % 5 == 0 { 6.0 } else { -3.0 }
        }))
        .unwrap();
        assert!(
            distance(base, brighter) <= 4,
            "{}",
            distance(base, brighter)
        );
        assert!(distance(base, noisy) <= 8, "{}", distance(base, noisy));
    }

    #[test]
    fn different_pictures_differ() {
        let base = phash(&image(scene)).unwrap();
        let other = phash(&image(|x, y| {
            128.0 + 70.0 * ((x + 2 * y) as f64 / 3.0).cos()
        }))
        .unwrap();
        let mirrored = phash(&image(|x, y| scene(SIDE - 1 - x, y))).unwrap();
        assert!(distance(base, other) > 20, "{}", distance(base, other));
        assert!(
            distance(base, mirrored) > 12,
            "{}",
            distance(base, mirrored)
        );
    }

    #[test]
    fn flat_images_have_no_hash() {
        assert_eq!(phash(&[0u8; SIDE * SIDE]), None);
        assert_eq!(phash(&image(|x, _| 100.0 + (x % 2) as f64)), None);
    }
}
