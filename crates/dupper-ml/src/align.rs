//! Face alignment for ArcFace (a similarity transform taking the 5 landmarks onto a
//! fixed 112×112 template) and the square thumbnails shown in the UI.

use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::imageops::{self, FilterType};
use image::{Rgb, RgbImage};

pub const FACE_SIZE: u32 = 112;
/// Side of the UI thumbnails.
pub const THUMB_SIZE: u32 = 128;

/// Where ArcFace expects the eyes, nose and mouth corners in a 112×112 crop.
const TEMPLATE: [[f64; 2]; 5] = [
    [38.2946, 51.6963],
    [73.5318, 51.5014],
    [56.0252, 71.7366],
    [41.5493, 92.3655],
    [70.7299, 92.2041],
];

/// Least-squares similarity transform (rotation, uniform scale, translation)
/// mapping `src` onto `dst`: `x' = a·x − b·y + tx`, `y' = b·x + a·y + ty`.
fn similarity(src: &[[f64; 2]; 5], dst: &[[f64; 2]; 5]) -> [f64; 4] {
    let mean = |p: &[[f64; 2]; 5]| {
        let (sx, sy) = p.iter().fold((0.0, 0.0), |(x, y), q| (x + q[0], y + q[1]));
        (sx / 5.0, sy / 5.0)
    };
    let (msx, msy) = mean(src);
    let (mdx, mdy) = mean(dst);
    let (mut dot, mut cross, mut var) = (0.0, 0.0, 0.0);
    for (s, d) in src.iter().zip(dst) {
        let (xs, ys) = (s[0] - msx, s[1] - msy);
        let (xd, yd) = (d[0] - mdx, d[1] - mdy);
        dot += xs * xd + ys * yd;
        cross += xs * yd - ys * xd;
        var += xs * xs + ys * ys;
    }
    if var < 1e-9 {
        return [1.0, 0.0, mdx - msx, mdy - msy];
    }
    let (a, b) = (dot / var, cross / var);
    [a, b, mdx - (a * msx - b * msy), mdy - (b * msx + a * msy)]
}

/// The face warped onto the ArcFace template.
pub fn align(img: &RgbImage, landmarks: &[[f32; 2]; 5]) -> RgbImage {
    let src = landmarks.map(|p| [f64::from(p[0]), f64::from(p[1])]);
    let [a, b, tx, ty] = similarity(&src, &TEMPLATE);
    // Inverse mapping: for each output pixel, where it comes from in the photo.
    let det = a * a + b * b;
    let (ia, ib) = (a / det, b / det);
    RgbImage::from_fn(FACE_SIZE, FACE_SIZE, |u, v| {
        let (px, py) = (f64::from(u) - tx, f64::from(v) - ty);
        let x = ia * px + ib * py;
        let y = -ib * px + ia * py;
        bilinear(img, x, y)
    })
}

/// Sample at `(x, y)` with bilinear interpolation; black outside the image.
fn bilinear(img: &RgbImage, x: f64, y: f64) -> Rgb<u8> {
    let (w, h) = (i64::from(img.width()), i64::from(img.height()));
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let (x0, y0) = (x0 as i64, y0 as i64);
    let px = |xi: i64, yi: i64| {
        if xi < 0 || yi < 0 || xi >= w || yi >= h {
            [0.0; 3]
        } else {
            let p = img.get_pixel(xi as u32, yi as u32);
            [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])]
        }
    };
    let (p00, p10, p01, p11) = (px(x0, y0), px(x0 + 1, y0), px(x0, y0 + 1), px(x0 + 1, y0 + 1));
    Rgb(std::array::from_fn(|c| {
        let top = p00[c] * (1.0 - fx) + p10[c] * fx;
        let bottom = p01[c] * (1.0 - fx) + p11[c] * fx;
        (top * (1.0 - fy) + bottom * fy).round().clamp(0.0, 255.0) as u8
    }))
}

/// A square JPEG around the face with some margin, for the UI.
pub fn thumbnail(img: &RgbImage, bbox: &[f32; 4]) -> Vec<u8> {
    let (w, h) = (img.width() as f32, img.height() as f32);
    let (cx, cy) = ((bbox[0] + bbox[2]) / 2.0, (bbox[1] + bbox[3]) / 2.0);
    let side = ((bbox[2] - bbox[0]).max(bbox[3] - bbox[1]) * 1.6)
        .min(w.min(h))
        .max(1.0);
    let x = (cx - side / 2.0).clamp(0.0, (w - side).max(0.0));
    let y = (cy - side / 2.0).clamp(0.0, (h - side).max(0.0));
    let crop = imageops::crop_imm(img, x as u32, y as u32, side as u32, side as u32).to_image();
    let small = imageops::resize(&crop, THUMB_SIZE, THUMB_SIZE, FilterType::Triangle);
    let mut out = Cursor::new(Vec::new());
    // Encoding an in-memory RGB buffer can't fail.
    let _ = small.write_with_encoder(JpegEncoder::new_with_quality(&mut out, 85));
    out.into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_aligned_face_maps_to_itself() {
        let t = similarity(&TEMPLATE, &TEMPLATE);
        for (got, want) in t.iter().zip([1.0, 0.0, 0.0, 0.0]) {
            assert!((got - want).abs() < 1e-9, "{t:?}");
        }
    }

    #[test]
    fn recovers_scale_rotation_and_shift() {
        // The template doubled, rotated 90° and moved: the inverse must undo it.
        let moved = TEMPLATE.map(|[x, y]| [-2.0 * y + 300.0, 2.0 * x + 40.0]);
        let [a, b, tx, ty] = similarity(&moved, &TEMPLATE);
        for (s, d) in moved.iter().zip(&TEMPLATE) {
            let x = a * s[0] - b * s[1] + tx;
            let y = b * s[0] + a * s[1] + ty;
            assert!((x - d[0]).abs() < 1e-6 && (y - d[1]).abs() < 1e-6);
        }
    }

    #[test]
    fn aligned_crop_samples_the_photo() {
        // Left half red, right half blue; landmarks of a face centred at x = 200.
        let img = RgbImage::from_fn(400, 400, |x, _| {
            if x < 200 { Rgb([255, 0, 0]) } else { Rgb([0, 0, 255]) }
        });
        let lm = TEMPLATE.map(|[x, y]| [(x as f32 - 56.0) * 2.0 + 200.0, y as f32 * 2.0 + 100.0]);
        let face = align(&img, &lm);
        assert_eq!(face.dimensions(), (FACE_SIZE, FACE_SIZE));
        assert_eq!(face.get_pixel(10, 56)[0], 255);
        assert_eq!(face.get_pixel(100, 56)[2], 255);
        let jpeg = thumbnail(&img, &[150.0, 150.0, 250.0, 250.0]);
        assert_eq!(&jpeg[..2], &[0xFF, 0xD8]);
    }
}
