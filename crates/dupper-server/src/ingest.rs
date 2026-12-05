//! Results of the desktop's analyses arriving at the library: which files need
//! analysing, the analyses themselves, and the end of a run (forget what's gone,
//! regroup faces in the background).

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use axum::Json;
use axum::extract::State;
use dupper_faces::{ClusterParams, FaceSink, FaceStore};
use dupper_remote::api::{FacesUpload, Finish, RenamedPaths, SearchUpload, StaleQuery};
use dupper_search::SearchSink;

use crate::Shared;
use crate::routes::{ApiResult, blocking};

pub async fn faces_stale(State(s): State<Shared>, Json(q): Json<StaleQuery>) -> ApiResult<Json<Vec<bool>>> {
    blocking(move || Ok(Json(FaceSink::stale(&mut *s.faces.lock().unwrap(), &q.files, q.version)?))).await
}

pub async fn faces_put(State(s): State<Shared>, Json(q): Json<FacesUpload>) -> ApiResult<Json<()>> {
    blocking(move || Ok(Json(FaceSink::put(&mut *s.faces.lock().unwrap(), q.version, q.items)?))).await
}

pub async fn search_stale(State(s): State<Shared>, Json(q): Json<StaleQuery>) -> ApiResult<Json<Vec<bool>>> {
    blocking(move || Ok(Json(SearchSink::stale(&mut *s.search.lock().unwrap(), &q.files, q.version)?))).await
}

pub async fn search_put(State(s): State<Shared>, Json(q): Json<SearchUpload>) -> ApiResult<Json<()>> {
    blocking(move || Ok(Json(SearchSink::put(&mut *s.search.lock().unwrap(), q.version, q.items)?))).await
}

pub async fn finish(State(s): State<Shared>, Json(q): Json<Finish>) -> ApiResult<Json<()>> {
    blocking(move || {
        let present: HashSet<PathBuf> = q.present.into_iter().collect();
        if q.faces {
            let gone = s.faces.lock().unwrap().prune(&q.root, &present)?;
            println!("  caras de {}: {gone} archivos olvidados", q.root.display());
            regroup(Arc::clone(&s));
        }
        if q.search {
            let gone = s.search.lock().unwrap().prune(&q.root, &present)?;
            println!("  índice de {}: {gone} archivos olvidados", q.root.display());
        }
        Ok(Json(()))
    })
    .await
}

pub async fn rename_paths(State(s): State<Shared>, Json(q): Json<RenamedPaths>) -> ApiResult<Json<()>> {
    blocking(move || {
        s.faces.lock().unwrap().rename_paths(&q.moved)?;
        s.search.lock().unwrap().rename_paths(&q.moved)?;
        Ok(Json(()))
    })
    .await
}

/// Regroups every face on a connection of its own, so browsing goes on meanwhile
/// (minutes on a NAS CPU). A request during a run makes it run once more after.
pub fn regroup(s: Shared) {
    if s.regrouping.swap(true, Ordering::SeqCst) {
        s.regroup_again.store(true, Ordering::SeqCst);
        return;
    }
    std::thread::spawn(move || {
        loop {
            *s.task.lock().unwrap() = Some("Agrupando caras".into());
            let started = std::time::Instant::now();
            let result = FaceStore::open(&s.data.join("faces.db"))
                .and_then(|mut store| store.recluster(&ClusterParams::HUMAN, &ClusterParams::ANIME));
            match result {
                Ok(stats) => println!(
                    "  caras agrupadas: {} grupos, {} sueltas, {:.0} s",
                    stats.clusters,
                    stats.unclustered,
                    started.elapsed().as_secs_f32()
                ),
                Err(e) => eprintln!("  no se pudieron agrupar las caras: {e}"),
            }
            if !s.regroup_again.swap(false, Ordering::SeqCst) {
                break;
            }
        }
        *s.task.lock().unwrap() = None;
        s.regrouping.store(false, Ordering::SeqCst);
    });
}
