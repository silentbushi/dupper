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
