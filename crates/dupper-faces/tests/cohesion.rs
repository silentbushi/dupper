//! Manual check of how tight the clusters in the real library are:
//! `cargo test --release -p dupper-faces --test cohesion -- --ignored --nocapture`.

use std::collections::HashMap;

use dupper_faces::{ClusterParams, FaceStore, similarity};

#[test]
#[ignore]
fn cluster_cohesion() {
    let path = FaceStore::default_path().unwrap();
    let conn = rusqlite::Connection::open(path).unwrap();
    let mut stmt = conn
        .prepare("SELECT cluster, embedding, kind FROM faces WHERE ignored = 0 AND cluster >= 0")
        .unwrap();
    let mut by: HashMap<i64, Vec<Vec<f32>>> = HashMap::new();
    let mut kinds: HashMap<i64, i64> = HashMap::new();
    for row in stmt
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, i64>(2)?)))
        .unwrap()
    {
        let (c, b, k) = row.unwrap();
        kinds.insert(c, k);
        let e: Vec<f32> = b.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect();
        by.entry(c).or_default().push(e);
    }
    let mut ids: Vec<i64> = by.keys().copied().collect();
    ids.sort_by_key(|c| std::cmp::Reverse(by[c].len()));
    for kind in [0, 1] {
    let unrelated = if kind == 0 { ClusterParams::HUMAN.unrelated } else { ClusterParams::ANIME.unrelated };
    println!("--- {}", if kind == 0 { "personas" } else { "personajes" });
    for &c in ids.iter().filter(|c| kinds[c] == kind).take(12) {
        let members = &by[&c];
        let mut centroid = vec![0f32; members[0].len()];
        for m in members {
            for (a, b) in centroid.iter_mut().zip(m) {
                *a += b;
            }
        }
        let norm = centroid.iter().map(|x| x * x).sum::<f32>().sqrt();
        centroid.iter_mut().for_each(|x| *x /= norm);
        let mut sims: Vec<f32> = members.iter().map(|m| similarity(m, &centroid)).collect();
        sims.sort_by(f32::total_cmp);
        let q = |p: f32| sims[((sims.len() - 1) as f32 * p) as usize];
        // Random pairs inside the cluster: chained clusters have many unrelated pairs.
        let n = members.len();
        let mut low = 0;
        let mut total = 0;
        for k in 0..2000usize {
            let i = (k * 7919) % n;
            let j = (k * 104729 + 13) % n;
            if i == j {
                continue;
            }
            total += 1;
            if similarity(&members[i], &members[j]) < unrelated {
                low += 1;
            }
        }
        println!(
            "cluster {c:>3}: {n:>5} caras · al centro p05 {:.2} p50 {:.2} · pares sin relación: {:.0}%",
            q(0.05),
            q(0.5),
            100.0 * low as f32 / total as f32
        );
    }
    }
}
