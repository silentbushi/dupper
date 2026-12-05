//! The ONNX Runtime environment, shared by every engine (the runtime allows one per
//! process), and how sessions are built on the GPU or the CPU.

use std::path::Path;
use std::sync::OnceLock;

use ort::environment::Environment;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;

static ENV: OnceLock<Environment> = OnceLock::new();

pub(crate) fn environment() -> Result<Environment, String> {
    if let Some(env) = ENV.get() {
        return Ok(env.clone());
    }
    let env = ort::init()
        .with_name("dupper")
        .with_telemetry(false)
        .build()
        .map_err(|e| e.to_string())?;
    Ok(ENV.get_or_init(|| env).clone())
}

/// A session for the model at `path`, with `fixed` symbolic dimensions set (DirectML
/// compiles each graph once for a single shape).
/// Off Windows `gpu` is ignored: there's no DirectML.
pub(crate) fn session(env: &Environment, path: &Path, gpu: bool, fixed: &[(&str, usize)]) -> ort::Result<Session> {
    let mut builder = Session::builder(env)?.with_optimization_level(GraphOptimizationLevel::All)?;
    for (dim, size) in fixed {
        builder = builder.with_dimension_override(*dim, *size as i64)?;
    }
    #[cfg(windows)]
    let gpu_session = gpu;
    #[cfg(not(windows))]
    let gpu_session = {
        let _ = gpu;
        false
    };
    if gpu_session {
        // DirectML supports neither memory patterns nor parallel execution.
        #[cfg(windows)]
        {
            builder = builder
                .with_memory_pattern(false)?
                .with_parallel_execution(false)?
                .with_execution_providers([ort::ep::DirectML::default().build().error_on_failure()])?;
        }
    } else {
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
        builder = builder.with_intra_threads(threads)?;
    }
    builder.commit_from_file(path)
}

pub(crate) fn normalized(v: &[f32]) -> Vec<f32> {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(f32::EPSILON);
    v.iter().map(|x| x / norm).collect()
}
