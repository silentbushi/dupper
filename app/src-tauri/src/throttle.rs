use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter};

const EMIT_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Clone, Serialize)]
struct Progress<S> {
    step: S,
    done: u64,
    /// 0 when unknown.
    total: u64,
}

/// Emits `{step, done, total}` progress events at most every 100 ms, from any thread.
pub struct Throttle {
    app: AppHandle,
    event: &'static str,
    last: Mutex<Instant>,
}

impl Throttle {
    pub fn new(app: AppHandle, event: &'static str) -> Self {
        Self {
            app,
            event,
            last: Mutex::new(Instant::now() - EMIT_INTERVAL),
        }
    }

    /// `force` always emits (step changes, final counts).
    pub fn emit<S: Serialize + Clone>(&self, step: S, done: u64, total: u64, force: bool) {
        let Ok(mut last) = (if force {
            Ok(self.last.lock().unwrap())
        } else {
            self.last.try_lock()
        }) else {
            return;
        };
        if !force && last.elapsed() < EMIT_INTERVAL {
            return;
        }
        *last = Instant::now();
        let _ = self.app.emit(self.event, Progress { step, done, total });
    }
}
