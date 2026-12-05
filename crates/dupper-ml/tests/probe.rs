//! Manual probe of the downloaded models: `cargo test -p dupper-ml --test probe -- --ignored --nocapture`.

use ort::ep;
use ort::session::Session;

#[test]
#[ignore]
fn inspect_models() {
    let dir = dupper_ml::models::default_dir().unwrap();
    let models = dupper_ml::models::locate(&dir).expect("models not downloaded");
    let env = ort::init().with_telemetry(false).build().unwrap();
    for path in [&models.detector, &models.recognizer] {
        let s = Session::builder(&env).unwrap().commit_from_file(path).unwrap();
        println!("{}", path.display());
        for i in s.inputs() {
            println!("  in  {} {:?}", i.name(), i.dtype());
        }
        for o in s.outputs() {
            println!("  out {} {:?}", o.name(), o.dtype());
        }
        let dml = Session::builder(&env)
            .unwrap()
            .with_memory_pattern(false)
            .unwrap()
            .with_parallel_execution(false)
            .unwrap()
            .with_execution_providers([ep::DirectML::default().build().error_on_failure()])
            .map(|mut b| b.commit_from_file(path).map(|_| ()));
        println!("  DirectML session: {:?}", dml.map_err(|e| e.to_string()));
    }
}

#[test]
#[ignore]
fn inspect_search_models() {
    let dir = dupper_ml::models::default_dir().unwrap();
    let env = ort::init().with_telemetry(false).build().unwrap();
    for name in ["siglip2_vision.onnx", "siglip2_text.onnx"] {
        let path = dir.join(name);
        let s = Session::builder(&env).unwrap().commit_from_file(&path).unwrap();
        println!("{name}");
        for i in s.inputs() {
            println!("  in  {} {:?}", i.name(), i.dtype());
        }
        for o in s.outputs() {
            println!("  out {} {:?}", o.name(), o.dtype());
        }
        let dml = Session::builder(&env)
            .unwrap()
            .with_memory_pattern(false)
            .unwrap()
            .with_parallel_execution(false)
            .unwrap()
            .with_execution_providers([ep::DirectML::default().build().error_on_failure()])
            .map(|mut b| b.commit_from_file(&path).map(|_| ()));
        println!("  DirectML session: {:?}", dml.map_err(|e| e.to_string()));
    }
}

/// Synthetic images against Spanish descriptions: each should rank its own first.
#[test]
#[ignore]
fn search_understands_spanish() {
    use dupper_ml::search::image_input;
    use image::{Rgb, RgbImage};
    let dir = dupper_ml::models::default_dir().unwrap();
    let models = dupper_ml::models::locate_search(&dir).expect("search models not downloaded");
    let t = std::time::Instant::now();
    let mut engine = dupper_ml::ImageEncoder::load(&models).unwrap();
    let mut text = dupper_ml::TextEncoder::load(&models).unwrap();
    println!("cargado en {:?} · {}", t.elapsed(), engine.provider().label());

    let solid = |c: [u8; 3]| RgbImage::from_pixel(256, 256, Rgb(c));
    let chess = RgbImage::from_fn(256, 256, |x, y| if (x / 32 + y / 32) % 2 == 0 { Rgb([0, 0, 0]) } else { Rgb([255, 255, 255]) });
    let sun = RgbImage::from_fn(256, 256, |x, y| {
        let (dx, dy) = (x as f32 - 128.0, y as f32 - 128.0);
        if dx * dx + dy * dy < 70.0 * 70.0 { Rgb([255, 220, 0]) } else { Rgb([90, 160, 255]) }
    });
    let images = [solid([220, 20, 20]), solid([20, 40, 220]), chess, sun];
    let texts = ["una imagen completamente roja", "un fondo azul", "un tablero de ajedrez blanco y negro", "un sol amarillo en el cielo"];
    let t = std::time::Instant::now();
    let inputs: Vec<Vec<f32>> = images.iter().map(image_input).collect();
    let vectors = engine.embed_inputs(&inputs).unwrap();
    println!("4 imágenes en {:?}", t.elapsed());
    let mut correct = 0;
    for (i, text_query) in texts.iter().enumerate() {
        let t = std::time::Instant::now();
        let q = text.embed(text_query).unwrap();
        let scores: Vec<f32> = vectors.iter().map(|v| dupper_faces::similarity(&q, v)).collect();
        let best = scores.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap().0;
        correct += usize::from(best == i);
        println!("{text_query:40} → {best} {:?} ({:?})", scores.iter().map(|s| format!("{s:.3}")).collect::<Vec<_>>(), t.elapsed());
    }
    assert_eq!(correct, texts.len());
}

#[test]
#[ignore]
fn embed_batch_sizes() {
    use ort::value::Tensor;
    let dir = dupper_ml::models::default_dir().unwrap();
    let models = dupper_ml::models::locate(&dir).expect("models not downloaded");
    let env = ort::init().with_telemetry(false).build().unwrap();
    for (label, gpu, n) in [("cpu", false, 32usize), ("dml", true, 32), ("dml", true, 1)] {
        let mut b = Session::builder(&env).unwrap();
        if gpu {
            b = b
                .with_memory_pattern(false)
                .unwrap()
                .with_parallel_execution(false)
                .unwrap()
                .with_dimension_override("None", n as i64)
                .unwrap()
                .with_execution_providers([ep::DirectML::default().build().error_on_failure()])
                .unwrap();
        }
        let mut s = b.commit_from_file(&models.recognizer).unwrap();
        let input = Tensor::from_array(([n, 3, 112, 112], vec![0.1f32; n * 3 * 112 * 112])).unwrap();
        let t = std::time::Instant::now();
        let r = s.run(ort::inputs![input]).map(|o| {
            let (shape, _) = o[0].try_extract_tensor::<f32>().unwrap();
            shape.to_vec()
        });
        println!("{label} batch {n}: {:?} in {:?}", r.map_err(|e| e.to_string()), t.elapsed());
    }
}
