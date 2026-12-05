//! Drawn images (deepghs models): the anime/illustration vs. photo classifier, the
//! anime face detector (YOLOv8) and CCIP character embeddings. Input preparation
//! and output decoding; the sessions live in [`crate::FaceEngine`].
//!
//! On the NAS library 73 % of the images are drawn, and ArcFace lumped all their
//! faces into one 3,800-face "person": drawn faces need their own recognition.

use image::RgbImage;
use image::imageops::{self, FilterType};

/// Side of the classifier and CCIP inputs.
pub const CLS_SIZE: usize = 384;
/// Side of the (letterboxed) detector input.
pub const DET_SIZE: usize = 640;
/// Best F1 on the detector's validation set.
pub const FACE_THRESHOLD: f32 = 0.307;
const NMS_IOU: f32 = 0.7;
/// A drawn image's score at or above this counts as drawn.
pub const DRAWN: f32 = 0.5;

/// Normalised CHW planes of `img` at the top-left of a `side`² canvas filled with
/// `pad` (0–255).
fn planes(img: &RgbImage, side: usize, norm: impl Fn(f32) -> f32, pad: f32) -> Vec<f32> {
    let plane = side * side;
    let mut data = vec![norm(pad); 3 * plane];
    for (x, y, p) in img.enumerate_pixels() {
        let i = y as usize * side + x as usize;
        for c in 0..3 {
            data[c * plane + i] = norm(f32::from(p[c]));
        }
    }
    data
}

/// The whole image squashed to 384², normalised to [-1, 1] (classifier and CCIP).
pub fn square_input(img: &RgbImage) -> Vec<f32> {
    let small = imageops::resize(img, CLS_SIZE as u32, CLS_SIZE as u32, FilterType::Triangle);
    planes(&small, CLS_SIZE, |v| (v / 255.0 - 0.5) / 0.5, 0.0)
}

/// Probability of "drawn" from the classifier's `[anime, real]` output, whether it
/// gives probabilities or logits.
pub fn drawn_probability(out: &[f32]) -> f32 {
    let (anime, real) = (out[0], out[1]);
    if anime >= 0.0 && real >= 0.0 && (anime + real - 1.0).abs() < 1e-3 {
        anime
    } else {
        1.0 / (1.0 + (real - anime).exp())
    }
}

/// Detector input: letterboxed at the top-left on YOLO's grey, plus the scale.
pub fn detector_input(img: &RgbImage) -> (Vec<f32>, f32) {
    let (w, h) = img.dimensions();
    let scale = DET_SIZE as f32 / w.max(h) as f32;
    let nw = ((w as f32 * scale) as u32).clamp(1, DET_SIZE as u32);
    let nh = ((h as f32 * scale) as u32).clamp(1, DET_SIZE as u32);
    let resized = imageops::resize(img, nw, nh, FilterType::Triangle);
    (planes(&resized, DET_SIZE, |v| v / 255.0, 114.0), scale)
}

/// Faces in the detector output (`[1, 5, anchors]` of cx, cy, w, h, score, or
/// transposed): `(score, [x1, y1, x2, y2])` in image pixels, best first.
pub fn decode_faces(shape: &[i64], v: &[f32], scale: f32) -> Vec<(f32, [f32; 4])> {
    let (a, b) = (shape[1] as usize, shape[2] as usize);
    let at = |i: usize, k: usize| if a == 5 { v[k * b + i] } else { v[i * b + k] };
    let anchors = if a == 5 { b } else { a };
    let mut found: Vec<(f32, [f32; 4])> = (0..anchors)
        .filter_map(|i| {
            let score = at(i, 4);
            (score >= FACE_THRESHOLD).then(|| {
                let (cx, cy, bw, bh) = (at(i, 0), at(i, 1), at(i, 2), at(i, 3));
                let r = [cx - bw / 2.0, cy - bh / 2.0, cx + bw / 2.0, cy + bh / 2.0];
                (score, r.map(|c| c / scale))
            })
        })
        .collect();
    found.sort_by(|x, y| y.0.total_cmp(&x.0));
    let mut kept: Vec<(f32, [f32; 4])> = Vec::new();
    for f in found {
        if kept.iter().all(|k| iou(&k.1, &f.1) <= NMS_IOU) {
            kept.push(f);
        }
    }
    kept
}

/// The character around a face for CCIP: a square of head and shoulders (hair and
/// outfit identify anime characters as much as the face).
pub fn character_crop(img: &RgbImage, bbox: &[f32; 4]) -> RgbImage {
    let (w, h) = (img.width() as f32, img.height() as f32);
    let face = (bbox[2] - bbox[0]).max(bbox[3] - bbox[1]);
    let side = (face * 2.5).min(w.min(h)).max(1.0);
    let cx = (bbox[0] + bbox[2]) / 2.0;
    let cy = (bbox[1] + bbox[3]) / 2.0 + face * 0.4;
    let x = (cx - side / 2.0).clamp(0.0, (w - side).max(0.0));
    let y = (cy - side / 2.0).clamp(0.0, (h - side).max(0.0));
    imageops::crop_imm(img, x as u32, y as u32, side as u32, side as u32).to_image()
}

fn iou(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let w = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0);
    let h = (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
    let inter = w * h;
    let area = |r: &[f32; 4]| (r[2] - r[0]).max(0.0) * (r[3] - r[1]).max(0.0);
    inter / (area(a) + area(b) - inter).max(f32::EPSILON)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifier_output_as_probabilities_or_logits() {
        assert!((drawn_probability(&[0.8, 0.2]) - 0.8).abs() < 1e-6);
        assert!((drawn_probability(&[2.0, 0.0]) - 0.8808).abs() < 1e-3);
    }

    #[test]
    fn decodes_yolo_boxes_in_both_layouts() {
        // Two anchors: one face at (100, 50) 20×30 px in detector space, one weak.
        let rows = [[100.0, 50.0, 20.0, 30.0, 0.9], [10.0, 10.0, 5.0, 5.0, 0.1]];
        let channels_first: Vec<f32> = (0..5).flat_map(|k| rows.iter().map(move |r| r[k])).collect();
        let anchors_first: Vec<f32> = rows.iter().flatten().copied().collect();
        for (shape, data) in [([1, 5, 2], channels_first), ([1, 2, 5], anchors_first)] {
            let found = decode_faces(&shape, &data, 0.5);
            assert_eq!(found, vec![(0.9, [180.0, 70.0, 220.0, 130.0])]);
        }
    }

    #[test]
    fn character_crop_stays_inside_the_image() {
        let img = RgbImage::new(300, 200);
        let crop = character_crop(&img, &[250.0, 150.0, 290.0, 195.0]);
        assert_eq!(crop.dimensions(), (112, 112));
        let big = character_crop(&img, &[0.0, 0.0, 200.0, 200.0]);
        assert_eq!(big.dimensions(), (200, 200));
    }
}
