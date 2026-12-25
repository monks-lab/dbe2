// The settings defaults are one large `json!` object.
#![recursion_limit = "256"]
#![allow(clippy::regex_creation_in_loops)] // `re!` caches each compiled pattern in a OnceLock
//! DBE₂ analysis engine.
//!
//! Everything the app computes lives here: CSV and spreadsheet parsing, cleaning and profiling,
//! functional-dependency mining, keys, normal forms (1NF/2NF/3NF/BCNF), the chase, dependency
//! preservation, cross-file foreign keys, schema assembly, ERD/SQL/report generation.
//! The crate compiles natively (Tauri desktop app) and to WebAssembly (browser/dev and tests).

/// A lazily compiled, cached regular expression.
#[macro_export]
macro_rules! re {
    ($p:literal) => {{
        static R: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        R.get_or_init(|| regex::Regex::new($p).expect("valid regex"))
    }};
}

/// Map over items in parallel in the native build (rayon), sequentially in WebAssembly.
pub(crate) fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync + Send) -> Vec<R> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use rayon::prelude::*;
        items.par_iter().map(f).collect()
    }
    #[cfg(target_arch = "wasm32")]
    {
        items.iter().map(f).collect()
    }
}

/// Upper bound on the threads the engine uses (0 = one per CPU core). Set once at start-up.
static THREAD_LIMIT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Threads the engine may use: the configured limit, otherwise one per CPU core.
pub fn engine_threads() -> usize {
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    match THREAD_LIMIT.load(std::sync::atomic::Ordering::Relaxed) {
        0 => cores,
        n => n.min(cores),
    }
}

/// Leave `reserved` CPU cores to the rest of the application (the desktop app keeps one for its window, so
/// the interface stays responsive while a large run uses every other core). Call once, before any run.
pub fn reserve_cores(reserved: usize) {
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let n = cores.saturating_sub(reserved).max(1);
    THREAD_LIMIT.store(n, std::sync::atomic::Ordering::Relaxed);
    #[cfg(not(target_arch = "wasm32"))]
    {
        // Fails only if the pool already exists; the limit above still bounds the per-file threads.
        let _ = rayon::ThreadPoolBuilder::new().num_threads(n).build_global();
    }
}

/// Memory currently available to new allocations across Windows, macOS, Linux, and Android.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn available_memory_bytes() -> Option<u64> {
    let sys = sysinfo::System::new_with_specifics(
        sysinfo::RefreshKind::nothing().with_memory(sysinfo::MemoryRefreshKind::nothing().with_ram()),
    );
    let avail = sys.available_memory();
    if avail > 0 {
        Some(avail)
    } else {
        None
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod memory_tests {
    #[test]
    fn available_memory_reports_positive_bytes_on_native() {
        let bytes = super::available_memory_bytes().expect("native OS should report available RAM");
        assert!(bytes > 0);
    }
}

pub mod agent;
pub mod analysis;
pub mod api;
pub mod cleaning;
pub mod csv;
pub mod data_processor;
pub mod data_utils;
pub mod ddl;
pub mod encoding;
pub mod erd_dot;
pub mod erd_export;
pub mod erd_layout;
pub mod fd_miner;
pub mod file_list;
pub mod identifiers;
pub mod input_check;
pub mod js;
pub mod keys;
pub mod legacy;
pub mod mvd;
pub mod naming;
pub mod nl;
pub mod normalization;
pub mod pipeline;
pub mod plausibility;
pub mod relations;
pub mod reports;
pub mod result_views;
pub mod review;
pub mod schema;
pub mod settings;
pub mod spreadsheet;
pub mod sql_types;
pub mod stacked;
pub mod table;
pub mod types;
pub mod workflow;

#[cfg(test)]
mod bindings;

pub use api::call;

/// Two-phase runs kept between `prepare` and `finish` (the UI names relations in between).
pub mod session {
    use crate::analysis::Progress;
    use crate::pipeline::{self, InputFile, NamingItem, Prepared};
    use serde_json::Value;
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    fn store() -> &'static Mutex<HashMap<u64, Prepared>> {
        static S: OnceLock<Mutex<HashMap<u64, Prepared>>> = OnceLock::new();
        S.get_or_init(|| Mutex::new(HashMap::new()))
    }

    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

    /// Analyse the files; returns the session id and the naming questions.
    pub fn prepare(
        files: Vec<InputFile>,
        ops: Vec<String>,
        options: Value,
        progress: &dyn Fn(Progress),
        cancelled: &dyn Fn() -> bool,
    ) -> (u64, Vec<NamingItem>) {
        let p = pipeline::prepare(files, ops, options, progress, cancelled);
        let items = p.naming_requests();
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        store().lock().map(|mut s| s.insert(id, p)).ok();
        (id, items)
    }

    /// Finish a prepared run with the model's answers (or the reason it was unavailable). The result is kept in
    /// [`crate::results`] and carries its `resultId`, by which the interface asks for its display views.
    pub fn finish(
        id: u64,
        answers: Option<HashMap<String, String>>,
        namer_error: Option<String>,
        progress: &dyn Fn(Progress),
    ) -> Result<String, String> {
        let p = store()
            .lock()
            .map_err(|e| e.to_string())?
            .remove(&id)
            .ok_or("unknown or finished engine session")?;
        Ok(crate::results::keep(pipeline::finish(
            p,
            answers,
            namer_error,
            progress,
        )))
    }

    pub fn discard(id: u64) {
        if let Ok(mut s) = store().lock() {
            s.remove(&id);
        }
    }
}

/// Finished results, owned by the engine. The interface holds a result's `resultId` and asks for what it shows
/// ([`views`]); the views are derived here, once per result, rather than in the interface.
///
/// Results are kept as their JSON text (no second copy in memory), at most [`CAPACITY`] of them, least recently used
/// first out. A result the engine no longer has (for example after a restart, restored from the interface's cache)
/// is handed back once with [`register`].
pub mod results {
    use serde_json::Value;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Mutex, OnceLock};

    /// Enough for every open workspace tab; older results are re-registered on demand.
    pub const CAPACITY: usize = 16;

    struct Entry {
        id: String,
        json: String,
        views: Option<Value>,
    }

    fn store() -> &'static Mutex<VecDeque<Entry>> {
        static S: OnceLock<Mutex<VecDeque<Entry>>> = OnceLock::new();
        S.get_or_init(|| Mutex::new(VecDeque::new()))
    }

    /// Ids are unique across restarts: a cached id from an earlier process can never name a newer result.
    fn next_id() -> String {
        static PROCESS: OnceLock<u64> = OnceLock::new();
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let process = *PROCESS.get_or_init(|| crate::js::now_ms() as u64);
        format!("r{process:x}-{}", NEXT.fetch_add(1, Ordering::Relaxed))
    }

    fn insert(id: String, json: String) {
        if let Ok(mut s) = store().lock() {
            if s.len() >= CAPACITY {
                s.pop_front();
            }
            s.push_back(Entry { id, json, views: None });
        }
    }

    /// Keeps a just-finished result and returns its JSON with `"resultId"` added.
    pub fn keep(json: String) -> String {
        let id = next_id();
        let tagged = match json.trim_start().strip_prefix('{') {
            Some(rest) if rest.trim_start().starts_with('}') => format!("{{\"resultId\":\"{id}\"}}"),
            Some(rest) => format!("{{\"resultId\":\"{id}\",{rest}"),
            None => return json, // not an object: nothing to keep
        };
        insert(id, tagged.clone());
        tagged
    }

    /// Keeps a result the engine no longer has (restored from the interface's cache); returns its new id.
    pub fn register(result: &Value) -> String {
        let id = next_id();
        insert(id.clone(), result.to_string());
        id
    }

    /// The display views of a kept result (computed on first request), or `None` if the engine does not have it.
    pub fn views(id: &str) -> Option<Value> {
        let mut s = store().lock().ok()?;
        let pos = s.iter().position(|e| e.id == id)?;
        let mut entry = s.remove(pos)?;
        if entry.views.is_none() {
            let result: Value = serde_json::from_str(&entry.json).unwrap_or(Value::Null);
            entry.views = Some(crate::result_views::extract_result_views(&result));
        }
        let views = entry.views.clone();
        s.push_back(entry); // most recently used
        views
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use serde_json::json;

        /// The store is global: these tests take turns so one cannot evict the other's results.
        static SERIAL: Mutex<()> = Mutex::new(());

        #[test]
        fn keeps_tags_and_serves_views() {
            let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
            let tagged = keep(json!({"success": true, "relations": [{"name": "A"}]}).to_string());
            let v: Value = serde_json::from_str(&tagged).unwrap();
            let id = v["resultId"].as_str().unwrap().to_string();
            assert_eq!(v["success"], json!(true), "the result itself is unchanged");
            let v = views(&id).expect("kept");
            assert_eq!(v["erdRelations"][0]["name"], json!("A"));
            assert!(views(&format!("{id}-unknown")).is_none());
            assert!(keep("{}".into()).contains("resultId"));
        }

        #[test]
        fn registers_restored_results_and_bounds_memory() {
            let _turn = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
            let first = register(&json!({"relations": [{"name": "Old"}]}));
            assert_eq!(views(&first).unwrap()["erdRelations"][0]["name"], json!("Old"));
            for _ in 0..CAPACITY {
                register(&json!({}));
            }
            assert!(views(&first).is_none(), "least recently used result was dropped");
        }
    }
}
