//! The ONNX models loaded once (real faces: detector and embedder; drawn images:
//! style classifier, anime face detector and character embedder), on the GPU
//! through DirectML when it starts, otherwise on the CPU.

use image::RgbImage;
use ort::environment::Environment;
use ort::ep;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::Tensor;

use crate::align::FACE_SIZE;
use crate::anime;
use crate::detect::{self, DET_SIZE, Detection};
use crate::models::ModelFiles;

/// Faces embedded per run. The batch is always full (padded) so DirectML compiles
/// the graph for a single shape.
pub const EMBED_BATCH: usize = 32;
/// Characters embedded per CCIP run (a much larger model).
pub const CHARACTER_BATCH: usize = 8;

/// Where inference runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    DirectMl,
    Cpu,
}

impl Provider {
    pub fn label(self) -> &'static str {
        match self {
            Provider::DirectMl => "GPU (DirectML)",
            Provider::Cpu => "CPU",
        }
    }
}

pub struct FaceEngine {
    det: Session,
    rec: Session,
    style: Session,
    anime_det: Session,
    character: Session,
    provider: Provider,
    _env: Environment,
}

type Error = String;

fn err(e: impl std::fmt::Display) -> Error {
    e.to_string()
}

impl FaceEngine {
    /// Loads every model, preferring the GPU.
    pub fn load(models: &ModelFiles) -> Result<Self, Error> {
        // ONNX Runtime allows a single environment per process: both attempts share it.
        let env = ort::init()
            .with_name("dupper")
            .with_telemetry(false)
            .build()
            .map_err(err)?;
        // The first run compiles the graphs, so a GPU that can't run them fails there.
        if let Ok(mut gpu) = Self::with_provider(&env, models, Provider::DirectMl)
            && gpu.warm_up().is_ok()
        {
            return Ok(gpu);
        }
        let mut cpu = Self::with_provider(&env, models, Provider::Cpu).map_err(err)?;
        cpu.warm_up()?;
        Ok(cpu)
    }

    fn with_provider(env: &Environment, models: &ModelFiles, provider: Provider) -> ort::Result<Self> {
        let gpu = provider == Provider::DirectMl;
        Ok(Self {
            // Fixed shapes let DirectML compile each graph once; the embedder needs it
            // to run batches at all (its graph is exported for batches of one).
            det: Self::session(env, &models.detector, gpu, &[("?", DET_SIZE)])?,
            rec: Self::session(env, &models.recognizer, gpu, &[("None", EMBED_BATCH)])?,
            style: Self::session(env, &models.style, gpu, &[("batch", 1)])?,
            anime_det: Self::session(
                env,
                &models.anime_detector,
                gpu,
                &[("batch", 1), ("height", anime::DET_SIZE), ("width", anime::DET_SIZE)],
            )?,
            character: Self::session(env, &models.character, gpu, &[("batch", CHARACTER_BATCH)])?,
            provider,
            _env: env.clone(),
        })
    }

    fn session(
        env: &Environment,
        path: &std::path::Path,
        gpu: bool,
        fixed: &[(&str, usize)],
    ) -> ort::Result<Session> {
        let mut builder = Session::builder(env)?.with_optimization_level(GraphOptimizationLevel::All)?;
        for (dim, size) in fixed {
            builder = builder.with_dimension_override(*dim, *size as i64)?;
        }
        if gpu {
            // DirectML supports neither memory patterns nor parallel execution.
            builder = builder
                .with_memory_pattern(false)?
                .with_parallel_execution(false)?
                .with_execution_providers([ep::DirectML::default().build().error_on_failure()])?;
        } else {
            let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
            builder = builder.with_intra_threads(threads)?;
        }
        builder.commit_from_file(path)
    }

    fn warm_up(&mut self) -> Result<(), Error> {
        let blank = RgbImage::new(64, 64);
        let (input, scale) = detect::detector_input(&blank);
        self.detect(input, scale, 0.5)?;
        self.embed(&[RgbImage::new(FACE_SIZE, FACE_SIZE)])?;
        self.drawn_score(&blank)?;
        self.anime_faces(&blank)?;
        self.characters(&[blank])?;
        Ok(())
    }

    pub fn provider(&self) -> Provider {
        self.provider
    }

    /// Runs the detector on an input from [`detect::detector_input`].
    pub fn detect(&mut self, input: Vec<f32>, scale: f32, threshold: f32) -> Result<Vec<Detection>, Error> {
        let tensor = Tensor::from_array(([1usize, 3, DET_SIZE, DET_SIZE], input)).map_err(err)?;
        let outputs = self.det.run(ort::inputs![tensor]).map_err(err)?;
        let mut tensors = Vec::with_capacity(outputs.len());
        for i in 0..outputs.len() {
            let (shape, data) = outputs[i].try_extract_tensor::<f32>().map_err(err)?;
            tensors.push((shape.to_vec(), data));
        }
        Ok(detect::decode(&tensors, scale, threshold))
    }

    /// L2-normalised embeddings of aligned 112×112 faces.
    pub fn embed(&mut self, faces: &[RgbImage]) -> Result<Vec<Vec<f32>>, Error> {
        let side = FACE_SIZE as usize;
        let plane = side * side;
        let mut out = Vec::with_capacity(faces.len());
        for chunk in faces.chunks(EMBED_BATCH) {
            let mut data = vec![0f32; EMBED_BATCH * 3 * plane];
            for (n, face) in chunk.iter().enumerate() {
                let base = n * 3 * plane;
                for (x, y, p) in face.enumerate_pixels() {
                    let i = y as usize * side + x as usize;
                    for c in 0..3 {
                        data[base + c * plane + i] = (f32::from(p[c]) - 127.5) / 127.5;
                    }
                }
            }
            let tensor =
                Tensor::from_array(([EMBED_BATCH, 3, side, side], data)).map_err(err)?;
            let outputs = self.rec.run(ort::inputs![tensor]).map_err(err)?;
            let (_, values) = outputs[0].try_extract_tensor::<f32>().map_err(err)?;
            let dim = values.len() / EMBED_BATCH;
            for n in 0..chunk.len() {
                out.push(normalized(&values[n * dim..(n + 1) * dim]));
            }
        }
        Ok(out)
    }

    /// Probability that the image is drawn (anime, illustration, cartoon).
    pub fn drawn_score(&mut self, img: &RgbImage) -> Result<f32, Error> {
        self.drawn_score_of(anime::square_input(img))
    }

    /// Like [`Self::drawn_score`], on an input from [`anime::square_input`].
    pub fn drawn_score_of(&mut self, input: Vec<f32>) -> Result<f32, Error> {
        let s = anime::CLS_SIZE;
        let tensor = Tensor::from_array(([1usize, 3, s, s], input)).map_err(err)?;
        let outputs = self.style.run(ort::inputs![tensor]).map_err(err)?;
        let (_, v) = outputs[0].try_extract_tensor::<f32>().map_err(err)?;
        Ok(anime::drawn_probability(v))
    }

    /// Anime faces: `(score, [x1, y1, x2, y2])` in image pixels, best first.
    pub fn anime_faces(&mut self, img: &RgbImage) -> Result<Vec<(f32, [f32; 4])>, Error> {
        let (input, scale) = anime::detector_input(img);
        self.anime_faces_of(input, scale)
    }

    /// Like [`Self::anime_faces`], on an input from [`anime::detector_input`].
    pub fn anime_faces_of(&mut self, input: Vec<f32>, scale: f32) -> Result<Vec<(f32, [f32; 4])>, Error> {
        let s = anime::DET_SIZE;
        let tensor = Tensor::from_array(([1usize, 3, s, s], input)).map_err(err)?;
        let outputs = self.anime_det.run(ort::inputs![tensor]).map_err(err)?;
        let (shape, v) = outputs[0].try_extract_tensor::<f32>().map_err(err)?;
        Ok(anime::decode_faces(shape, v, scale))
    }

    /// L2-normalised CCIP embeddings of character crops.
    pub fn characters(&mut self, crops: &[RgbImage]) -> Result<Vec<Vec<f32>>, Error> {
        let s = anime::CLS_SIZE;
        let per = 3 * s * s;
        let mut out = Vec::with_capacity(crops.len());
        for chunk in crops.chunks(CHARACTER_BATCH) {
            let mut data = vec![0f32; CHARACTER_BATCH * per];
            for (n, crop) in chunk.iter().enumerate() {
                data[n * per..(n + 1) * per].copy_from_slice(&anime::square_input(crop));
            }
            let tensor = Tensor::from_array(([CHARACTER_BATCH, 3, s, s], data)).map_err(err)?;
            let outputs = self.character.run(ort::inputs![tensor]).map_err(err)?;
            let (_, values) = outputs[0].try_extract_tensor::<f32>().map_err(err)?;
            let dim = values.len() / CHARACTER_BATCH;
            for n in 0..chunk.len() {
                out.push(normalized(&values[n * dim..(n + 1) * dim]));
            }
        }
        Ok(out)
    }
}

fn normalized(v: &[f32]) -> Vec<f32> {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(f32::EPSILON);
    v.iter().map(|x| x / norm).collect()
}
