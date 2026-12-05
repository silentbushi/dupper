//! Search by content with Google SigLIP 2: images and text become vectors in the
//! same space, so a photo can be found by describing it (in Spanish too: the model
//! is multilingual) or by showing a similar one.
//!
//! The image encoder runs on the GPU when it can; the text encoder (quantized,
//! one short query at a time) always on the CPU.

use std::path::PathBuf;

use image::RgbImage;
use image::imageops::{self, FilterType};
use ort::environment::Environment;
use ort::session::Session;
use ort::value::Tensor;
use tokenizers::Tokenizer;

use crate::engine::Provider;
use crate::models::SearchModelFiles;
use crate::runtime::{self, normalized};

/// Length of the vectors images and texts become.
pub const SEARCH_DIM: usize = 768;
/// The image encoder sees images squeezed into this square.
pub const IMAGE_SIZE: usize = 224;
/// Images encoded per run; the batch is always full so DirectML compiles one shape.
pub const IMAGE_BATCH: usize = 16;
/// SigLIP was trained on texts padded to exactly this many tokens.
const TEXT_TOKENS: usize = 64;

type Error = String;

fn err(e: impl std::fmt::Display) -> Error {
    e.to_string()
}

/// Turns images into vectors, on the GPU when it can (for indexing).
pub struct ImageEncoder {
    vision: Session,
    provider: Provider,
    _env: Environment,
}

impl ImageEncoder {
    pub fn load(models: &SearchModelFiles) -> Result<Self, Error> {
        let env = runtime::environment()?;
        let fixed = [
            ("batch_size", IMAGE_BATCH),
            ("num_channels", 3),
            ("height", IMAGE_SIZE),
            ("width", IMAGE_SIZE),
        ];
        // The first run compiles the graph: a GPU that can't run it fails there.
        if let Ok(vision) = runtime::session(&env, &models.vision, true, &fixed) {
            let mut gpu = Self { vision, provider: Provider::DirectMl, _env: env.clone() };
            if gpu.embed_inputs(&[image_input(&RgbImage::new(8, 8))]).is_ok() {
                return Ok(gpu);
            }
        }
        let vision = runtime::session(&env, &models.vision, false, &fixed).map_err(err)?;
        Ok(Self { vision, provider: Provider::Cpu, _env: env })
    }

    pub fn provider(&self) -> Provider {
        self.provider
    }

    /// L2-normalised vectors of inputs made by [`image_input`].
    pub fn embed_inputs(&mut self, inputs: &[Vec<f32>]) -> Result<Vec<Vec<f32>>, Error> {
        let per = 3 * IMAGE_SIZE * IMAGE_SIZE;
        let mut out = Vec::with_capacity(inputs.len());
        for chunk in inputs.chunks(IMAGE_BATCH) {
            let mut data = vec![0f32; IMAGE_BATCH * per];
            for (n, input) in chunk.iter().enumerate() {
                data[n * per..(n + 1) * per].copy_from_slice(input);
            }
            let tensor = Tensor::from_array(([IMAGE_BATCH, 3, IMAGE_SIZE, IMAGE_SIZE], data)).map_err(err)?;
            let outputs = self.vision.run(ort::inputs!["pixel_values" => tensor]).map_err(err)?;
            let (_, values) = outputs["pooler_output"].try_extract_tensor::<f32>().map_err(err)?;
            for n in 0..chunk.len() {
                out.push(normalized(&values[n * SEARCH_DIM..(n + 1) * SEARCH_DIM]));
            }
        }
        Ok(out)
    }
}

/// Turns descriptions into vectors comparable with image vectors, on the CPU (one
/// short query at a time, quantized model).
pub struct TextEncoder {
    text: Session,
    tokenizer: Tokenizer,
    pad: u32,
    eos: u32,
    _env: Environment,
}

impl TextEncoder {
    pub fn load(models: &SearchModelFiles) -> Result<Self, Error> {
        Self::load_files(&models.text, &models.tokenizer)
    }

    /// From the encoder and tokenizer files alone (a server needs nothing else).
    pub fn load_files(text_model: &std::path::Path, tokenizer: &std::path::Path) -> Result<Self, Error> {
        let models = SearchModelFiles {
            vision: PathBuf::new(),
            text: text_model.to_path_buf(),
            tokenizer: tokenizer.to_path_buf(),
        };
        let env = runtime::environment()?;
        let tokenizer = Tokenizer::from_file(&models.tokenizer).map_err(err)?;
        let id = |t: &str| tokenizer.token_to_id(t).ok_or_else(|| format!("el tokenizador no tiene {t}"));
        let (pad, eos) = (id("<pad>")?, id("<eos>")?);
        let text = runtime::session(&env, &models.text, false, &[]).map_err(err)?;
        Ok(Self { text, tokenizer, pad, eos, _env: env })
    }

    pub fn embed(&mut self, text: &str) -> Result<Vec<f32>, Error> {
        let ids = text_ids(&self.tokenizer, text, self.pad, self.eos)?;
        let tensor = Tensor::from_array(([1usize, TEXT_TOKENS], ids)).map_err(err)?;
        let outputs = self.text.run(ort::inputs!["input_ids" => tensor]).map_err(err)?;
        let (_, values) = outputs["pooler_output"].try_extract_tensor::<f32>().map_err(err)?;
        Ok(normalized(&values[..SEARCH_DIM]))
    }
}
/// Token IDs the way SigLIP 2 was trained: lowercased, an end-of-text token, padded
/// to [`TEXT_TOKENS`].
fn text_ids(tokenizer: &Tokenizer, text: &str, pad: u32, eos: u32) -> Result<Vec<i64>, Error> {
    let encoding = tokenizer.encode(text.trim().to_lowercase(), false).map_err(err)?;
    let mut ids: Vec<i64> = encoding
        .get_ids()
        .iter()
        .take(TEXT_TOKENS - 1)
        .map(|&i| i64::from(i))
        .collect();
    ids.push(i64::from(eos));
    ids.resize(TEXT_TOKENS, i64::from(pad));
    Ok(ids)
}

/// The image squeezed to [`IMAGE_SIZE`]² (as SigLIP was trained: no cropping) and
/// normalised to [-1, 1], as RGB planes.
pub fn image_input(img: &RgbImage) -> Vec<f32> {
    let resized = imageops::resize(img, IMAGE_SIZE as u32, IMAGE_SIZE as u32, FilterType::Triangle);
    let plane = IMAGE_SIZE * IMAGE_SIZE;
    let mut data = vec![0f32; 3 * plane];
    for (x, y, p) in resized.enumerate_pixels() {
        let i = y as usize * IMAGE_SIZE + x as usize;
        for c in 0..3 {
            data[c * plane + i] = f32::from(p[c]) / 127.5 - 1.0;
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_input_is_planar_and_normalised() {
        let mut img = RgbImage::new(10, 30);
        for p in img.pixels_mut() {
            *p = image::Rgb([255, 0, 128]);
        }
        let input = image_input(&img);
        let plane = IMAGE_SIZE * IMAGE_SIZE;
        assert_eq!(input.len(), 3 * plane);
        assert!((input[0] - 1.0).abs() < 1e-6);
        assert!((input[plane] + 1.0).abs() < 1e-6);
        assert!(input[2 * plane].abs() < 0.01);
    }
}
