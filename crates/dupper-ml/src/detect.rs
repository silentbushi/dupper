//! SCRFD face detector (InsightFace `det_10g`): input preparation and decoding of its
//! anchor-free outputs (score, box distances and 5 landmarks per anchor at strides
//! 8, 16 and 32, two anchors per cell).

use image::RgbImage;
use image::imageops::{self, FilterType};

/// The detector sees images letterboxed into this square.
pub const DET_SIZE: usize = 640;
const STRIDES: [usize; 3] = [8, 16, 32];
const ANCHORS: usize = 2;
const NMS_IOU: f32 = 0.4;

#[derive(Debug, Clone, PartialEq)]
pub struct Detection {
    /// `[x1, y1, x2, y2]` in pixels of the image given to [`detector_input`].
    pub bbox: [f32; 4],
    pub score: f32,
    /// Left eye, right eye, nose, left and right mouth corner, in pixels.
    pub landmarks: [[f32; 2]; 5],
}

impl Detection {
    pub fn width(&self) -> f32 {
        self.bbox[2] - self.bbox[0]
    }

    pub fn height(&self) -> f32 {
        self.bbox[3] - self.bbox[1]
    }
}

/// The image scaled to fit [`DET_SIZE`]² at the top-left corner (the rest black),
/// as normalised RGB planes; plus the scale applied.
pub fn detector_input(img: &RgbImage) -> (Vec<f32>, f32) {
    let (w, h) = img.dimensions();
    let side = DET_SIZE as f32;
    let ratio = h as f32 / w as f32;
    let (nw, nh) = if ratio > 1.0 {
        ((side / ratio) as u32, DET_SIZE as u32)
    } else {
        (DET_SIZE as u32, (side * ratio) as u32)
    };
    let (nw, nh) = (nw.max(1), nh.max(1));
    let scale = nh as f32 / h as f32;
    let resized = imageops::resize(img, nw, nh, FilterType::Triangle);

    let plane = DET_SIZE * DET_SIZE;
    // Black padding, normalised like any pixel.
    let mut data = vec![-127.5 / 128.0; 3 * plane];
    for (x, y, p) in resized.enumerate_pixels() {
        let i = y as usize * DET_SIZE + x as usize;
        for c in 0..3 {
            data[c * plane + i] = (f32::from(p[c]) - 127.5) / 128.0;
        }
    }
    (data, scale)
}

/// Faces scoring at least `threshold` in the detector's outputs, given as `(shape,
/// data)` in any order, mapped back to the original image through `scale`.
pub fn decode(outputs: &[(Vec<i64>, &[f32])], scale: f32, threshold: f32) -> Vec<Detection> {
    let mut found = Vec::new();
    for stride in STRIDES {
        let cells = DET_SIZE / stride;
        let rows = cells * cells * ANCHORS;
        let find = |cols: usize| {
            outputs.iter().find_map(|(shape, data)| {
                let last = *shape.last()? as usize;
                (last == cols && data.len() == rows * cols).then_some(*data)
            })
        };
        let (Some(scores), Some(boxes), Some(kps)) = (find(1), find(4), find(10)) else {
            continue;
        };
        let s = stride as f32;
        for k in 0..rows {
            let score = scores[k];
            if score < threshold {
                continue;
            }
            let cell = k / ANCHORS;
            let cx = (cell % cells) as f32 * s;
            let cy = (cell / cells) as f32 * s;
            let d = &boxes[k * 4..k * 4 + 4];
            let bbox = [
                (cx - d[0] * s) / scale,
                (cy - d[1] * s) / scale,
                (cx + d[2] * s) / scale,
                (cy + d[3] * s) / scale,
            ];
            let p = &kps[k * 10..k * 10 + 10];
            let landmarks =
                std::array::from_fn(|i| [(cx + p[2 * i] * s) / scale, (cy + p[2 * i + 1] * s) / scale]);
            found.push(Detection {
                bbox,
                score,
                landmarks,
            });
        }
    }
    nms(found)
}

fn iou(a: &[f32; 4], b: &[f32; 4]) -> f32 {
    let w = (a[2].min(b[2]) - a[0].max(b[0])).max(0.0);
    let h = (a[3].min(b[3]) - a[1].max(b[1])).max(0.0);
    let inter = w * h;
    let area = |r: &[f32; 4]| (r[2] - r[0]).max(0.0) * (r[3] - r[1]).max(0.0);
    inter / (area(a) + area(b) - inter).max(f32::EPSILON)
}

/// Keeps the best of overlapping detections, best first.
fn nms(mut found: Vec<Detection>) -> Vec<Detection> {
    found.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<Detection> = Vec::new();
    for d in found {
        if kept.iter().all(|k| iou(&k.bbox, &d.bbox) <= NMS_IOU) {
            kept.push(d);
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letterbox_keeps_aspect_ratio() {
        let img = RgbImage::from_pixel(1280, 640, image::Rgb([255, 255, 255]));
        let (data, scale) = detector_input(&img);
        assert_eq!(data.len(), 3 * DET_SIZE * DET_SIZE);
        assert!((scale - 0.5).abs() < 1e-6);
        let plane = DET_SIZE * DET_SIZE;
        // Inside the image: white; below it: padding.
        assert!((data[319 * DET_SIZE + 10] - 127.5 / 128.0).abs() < 1e-3);
        assert!((data[2 * plane + 321 * DET_SIZE + 10] + 127.5 / 128.0).abs() < 1e-3);
    }

    #[test]
    fn decodes_anchors_and_suppresses_overlaps() {
        // Stride 32: 20×20 cells, two anchors each.
        let rows = 20 * 20 * ANCHORS;
        let mut scores = vec![0.0f32; rows];
        let mut boxes = vec![0.0f32; rows * 4];
        let kps = vec![0.0f32; rows * 10];
        // Cell (x=3, y=2), both anchors fire on almost the same box.
        let k = (2 * 20 + 3) * ANCHORS;
        scores[k] = 0.9;
        scores[k + 1] = 0.8;
        boxes[k * 4..k * 4 + 4].copy_from_slice(&[1.0, 1.0, 1.0, 1.0]);
        boxes[(k + 1) * 4..(k + 1) * 4 + 4].copy_from_slice(&[1.0, 1.0, 1.1, 1.0]);
        let outputs = vec![
            (vec![rows as i64, 1], scores.as_slice()),
            (vec![rows as i64, 4], boxes.as_slice()),
            (vec![rows as i64, 10], kps.as_slice()),
        ];
        let found = decode(&outputs, 0.5, 0.5);
        assert_eq!(found.len(), 1);
        let d = &found[0];
        assert_eq!(d.score, 0.9);
        // Centre (96, 64), ±32 px, then undone the 0.5 scale.
        assert_eq!(d.bbox, [128.0, 64.0, 256.0, 192.0]);
        assert_eq!(d.landmarks[0], [192.0, 128.0]);
    }
}
