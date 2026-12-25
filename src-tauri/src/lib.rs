//! DBE₂ — Tauri application entry point.
//!
//! All analysis (CSV and spreadsheet parsing, functional-dependency mining, normalization,
//! foreign-key detection, ERD/SQL/report generation) runs in the Rust engine
//! (`crates/dbe2-core`), linked natively here. The webview only renders the UI.
//!
//! A run is driven by four commands:
//!   `engine_upload`   one file's bytes (binary IPC body, or base64 text on Android; name in the `x-file-name`
//!                     header, run in `x-run-id`);
//!   `engine_prepare`  parse and analyse the uploads on a background thread, streaming progress;
//!   `engine_review`   before that: the cleaning agent works on the tables (`agent.rs`, with the models of `models/`);
//!   `engine_finish`   apply relation names from the language model and build every output;
//!   `engine_cancel`   stop a running `engine_prepare`.
//! `nl_resolve` turns a workflow-builder sentence into a plan in the backend (native MiniLM, desktop and Android);
//! `nl_warm` loads the model ahead of the first request.
//! `engine_call` exposes any single engine function (JSON in, JSON out). It is the interface's one way into the
//! engine for everything but runs, uploads and the models: the workflow graph (`workflow.dispatch`), result views
//! (`result.views`), diagrams, file-list rules. The WebAssembly engine is never loaded in the app.
//!
//! Files opened from the operating system ("Open with DBE₂", a file association, or a file dropped on the app's icon)
//! reach the UI through `take_opened_paths` and `read_opened_file`. Only paths the OS handed over can be read: the app
//! gets no general permission to read the disk.

#[cfg(desktop)]
pub mod agent;
mod embed_model;
mod export;
mod files;
#[cfg(desktop)]
pub mod models;
mod nl;
mod resources;
mod shell;

use base64::Engine as _;
use dbe2_core::analysis::Progress;
use dbe2_core::pipeline::InputFile;
use export::{copy_allowed_file, export_files_to_folder};
#[cfg(desktop)]
use files::openable;
#[cfg(target_os = "macos")]
use files::OPENABLE;
#[cfg(desktop)]
use files::{deliver_opened, paths_from_args};
use files::{
    pick_data_files, read_allowed_file, read_capped, read_opened_file, take_opened_files, take_opened_paths,
    OpenedPaths, MAX_OPEN_BYTES,
};
use percent_encoding::percent_decode_str;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tauri::ipc::{Channel, InvokeBody, InvokeResponseBody, Request, Response};
#[cfg(desktop)]
use tauri::Manager;
use tauri::State;

#[derive(Default)]
pub(crate) struct Engine {
    /// Uploaded files by id, with the run they belong to (so a cancelled run's files are dropped).
    uploads: Mutex<HashMap<u64, (String, InputFile)>>,
    cancels: Mutex<HashMap<String, Arc<AtomicBool>>>,
    /// Paths explicitly granted by the OS (drag-drop, file dialog, "Open with") for zero-copy Rust reads.
    allowed_paths: Mutex<HashSet<PathBuf>>,
    next_upload: AtomicU64,
}

impl Engine {
    pub(crate) fn allow_paths(&self, paths: &[PathBuf]) {
        if let Ok(mut set) = self.allowed_paths.lock() {
            for p in paths {
                set.insert(p.clone());
            }
        }
    }

    pub(crate) fn is_allowed(&self, path: &Path) -> bool {
        self.allowed_paths.lock().map(|set| set.contains(path)).unwrap_or(false)
    }
}

fn decode_name(raw: &str) -> String {
    percent_decode_str(raw).decode_utf8_lossy().into_owned()
}

/// Decodes standard base64 (with or without padding); `None` if the text is not base64.
fn decode_base64(text: &str) -> Option<Vec<u8>> {
    base64::engine::general_purpose::STANDARD_NO_PAD
        .decode(text.trim_end_matches('='))
        .ok()
}

/// The uploaded file's bytes. The desktop webviews send them as a binary body. Android's WebView cannot pass a
/// request body to the app, so Tauri sends the call as JSON there: the app sends base64 text (a byte array is
/// accepted too).
enum UploadPayload {
    Raw(Vec<u8>),
    Base64(String),
    ByteArray(Vec<Value>),
}

impl UploadPayload {
    fn from_body(body: &InvokeBody) -> Result<Self, String> {
        match body {
            InvokeBody::Raw(bytes) => Ok(Self::Raw(bytes.clone())),
            InvokeBody::Json(Value::String(text)) => Ok(Self::Base64(text.clone())),
            InvokeBody::Json(Value::Array(items)) => Ok(Self::ByteArray(items.clone())),
            InvokeBody::Json(_) => Err("expected the file bytes as the request body".into()),
        }
    }

    fn into_bytes(self) -> Result<Vec<u8>, String> {
        match self {
            Self::Raw(bytes) => Ok(bytes),
            Self::Base64(text) => decode_base64(&text).ok_or_else(|| "the file bytes are not valid base64".to_string()),
            Self::ByteArray(items) => items
                .iter()
                .map(|v| v.as_u64().and_then(|n| u8::try_from(n).ok()))
                .collect::<Option<Vec<u8>>>()
                .ok_or_else(|| "the file bytes are not a byte array".to_string()),
        }
    }
}

#[cfg(test)]
fn upload_bytes(body: &InvokeBody) -> Result<Vec<u8>, String> {
    UploadPayload::from_body(body)?.into_bytes()
}

/// Async so the copy of a large file never runs on the main thread (Tauri runs plain commands there, and the
/// window cannot repaint or take input while one is busy).
#[tauri::command]
async fn engine_upload(request: Request<'_>, engine: State<'_, Engine>) -> Result<u64, String> {
    let payload = UploadPayload::from_body(request.body())?;
    let name = request
        .headers()
        .get("x-file-name")
        .and_then(|v| v.to_str().ok())
        .map(decode_name)
        .unwrap_or_else(|| "data.csv".into());
    let run = request
        .headers()
        .get("x-run-id")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let bytes = match payload {
        UploadPayload::Raw(bytes) => bytes,
        json_payload => tauri::async_runtime::spawn_blocking(move || json_payload.into_bytes())
            .await
            .map_err(|e| e.to_string())??,
    };
    let id = engine.next_upload.fetch_add(1, Ordering::Relaxed) + 1;
    engine
        .uploads
        .lock()
        .map_err(|e| e.to_string())?
        .insert(id, (run, InputFile { name, bytes }));
    Ok(id)
}

/// Checks a workbook's bytes before the interface's legacy reader (SheetJS) opens it: file kind, and how far a zipped
/// workbook expands, so a compression bomb or a renamed file never reaches that reader. Name in `x-file-name`.
#[tauri::command]
async fn engine_check_workbook(request: Request<'_>) -> Result<(), String> {
    let payload = UploadPayload::from_body(request.body())?;
    let name = request
        .headers()
        .get("x-file-name")
        .and_then(|v| v.to_str().ok())
        .map(decode_name)
        .unwrap_or_else(|| "workbook".into());
    tauri::async_runtime::spawn_blocking(move || {
        let bytes = payload.into_bytes()?;
        dbe2_core::spreadsheet::check_workbook(&name, &bytes)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Zero-copy desktop upload: reads an OS-granted path directly from disk on a blocking thread
/// instead of copying bytes through the WebView and IPC.
#[tauri::command]
async fn engine_upload_path(
    path: String,
    name: Option<String>,
    run_id: String,
    engine: State<'_, Engine>,
) -> Result<u64, String> {
    let p = PathBuf::from(&path);
    if !engine.is_allowed(&p) {
        return Err("only files opened or dropped from the system can be read".into());
    }
    let file_name = name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| p.file_name().and_then(|n| n.to_str()).unwrap_or("data.csv").to_string());
    let bytes = tauri::async_runtime::spawn_blocking(move || read_capped(&p, MAX_OPEN_BYTES))
        .await
        .map_err(|e| e.to_string())??;
    let id = engine.next_upload.fetch_add(1, Ordering::Relaxed) + 1;
    engine
        .uploads
        .lock()
        .map_err(|e| e.to_string())?
        .insert(id, (run_id, InputFile { name: file_name, bytes }));
    Ok(id)
}

/// Lets the cleaning agent work on a run's uploads (which stay uploaded for `engine_prepare`).
/// Returns `{decisions, status}`, or null when there is nothing to clean or judge.
#[cfg(desktop)]
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn engine_review(
    app: tauri::AppHandle,
    run_id: String,
    uploads: Vec<u64>,
    operations: Vec<String>,
    options: Value,
    on_progress: Channel<Progress>,
    engine: State<'_, Engine>,
    models: State<'_, models::Models>,
) -> Result<Value, String> {
    let root = models::root(&app)?;
    let files: Vec<InputFile> = {
        let store = engine.uploads.lock().map_err(|e| e.to_string())?;
        uploads
            .iter()
            .filter_map(|id| store.get(id))
            .map(|(_, f)| InputFile {
                name: f.name.clone(),
                bytes: f.bytes.clone(),
            })
            .collect()
    };
    let flag = Arc::new(AtomicBool::new(false));
    engine
        .cancels
        .lock()
        .map_err(|e| e.to_string())?
        .insert(run_id.clone(), flag.clone());
    let report = |message: String| {
        let _ = on_progress.send(Progress {
            phase: "PREP".into(),
            operation: "data-cleaner".into(),
            progress: 1.0,
            message,
            ..Default::default()
        });
    };
    report("Looking for anomalies…".into());
    let (opts, stop) = (options.clone(), flag.clone());
    let benches = tauri::async_runtime::spawn_blocking(move || {
        dbe2_core::pipeline::benches(files, &operations, &opts, &|| stop.load(Ordering::Relaxed))
    })
    .await
    .map_err(|e| e.to_string());
    let host = agent::Host {
        root: &root,
        servers: &models.servers,
    };
    let result = match benches {
        Ok(b) if b.is_empty() => Ok(Value::Null),
        Ok(b) => Ok(agent::run(b, &options, &host, &flag, &report).await),
        Err(e) => Err(e),
    };
    engine.cancels.lock().map_err(|e| e.to_string())?.remove(&run_id);
    result
}

/// Phones run no language model, so nothing is cleaned.
#[cfg(mobile)]
#[tauri::command]
async fn engine_review() -> Result<Value, String> {
    Ok(
        json!({"decisions": {}, "status": {"provider": "off", "connected": false, "tables": 0, "asked": 0,
        "error": "phones cannot run a language model"}}),
    )
}

/// Whether a language model is available for these options, without loading one.
#[cfg(desktop)]
#[tauri::command]
async fn ai_status(app: tauri::AppHandle, options: Value, models: State<'_, models::Models>) -> Result<Value, String> {
    let root = models::root(&app)?;
    let host = agent::Host {
        root: &root,
        servers: &models.servers,
    };
    Ok(agent::status(&options, &host).await)
}

#[cfg(mobile)]
#[tauri::command]
async fn ai_status() -> Result<Value, String> {
    Ok(json!({"available": false, "provider": "off", "reason": "phones cannot run a language model"}))
}

#[tauri::command]
async fn engine_prepare(
    run_id: String,
    uploads: Vec<u64>,
    operations: Vec<String>,
    options: Value,
    on_progress: Channel<Progress>,
    engine: State<'_, Engine>,
) -> Result<Value, String> {
    let files: Vec<InputFile> = {
        let mut store = engine.uploads.lock().map_err(|e| e.to_string())?;
        uploads
            .iter()
            .filter_map(|id| store.remove(id).map(|(_, f)| f))
            .collect()
    };
    let flag = Arc::new(AtomicBool::new(false));
    engine
        .cancels
        .lock()
        .map_err(|e| e.to_string())?
        .insert(run_id.clone(), flag.clone());
    let result = tauri::async_runtime::spawn_blocking(move || {
        let progress = |p: Progress| {
            let _ = on_progress.send(p);
        };
        let cancelled = || flag.load(Ordering::Relaxed);
        let (session, naming) = dbe2_core::session::prepare(files, operations, options, &progress, &cancelled);
        json!({ "session": session, "naming": naming })
    })
    .await
    .map_err(|e| e.to_string());
    engine.cancels.lock().map_err(|e| e.to_string())?.remove(&run_id);
    result
}

#[cfg(desktop)]
#[derive(serde::Deserialize)]
struct NativeNamingItem {
    key: String,
    columns: Vec<String>,
}

#[cfg(desktop)]
#[derive(Clone, serde::Serialize)]
struct NativeNamingProgress {
    done: usize,
    total: usize,
}

#[cfg(desktop)]
#[tauri::command]
async fn engine_name_relations(
    app: tauri::AppHandle,
    run_id: String,
    items: Vec<NativeNamingItem>,
    options: Value,
    on_progress: Channel<NativeNamingProgress>,
    engine: State<'_, Engine>,
    models: State<'_, models::Models>,
) -> Result<HashMap<String, String>, String> {
    let root = models::root(&app)?;
    let flag = Arc::new(AtomicBool::new(false));
    engine
        .cancels
        .lock()
        .map_err(|e| e.to_string())?
        .insert(run_id.clone(), flag.clone());
    let pairs: Vec<(String, Vec<String>)> = items.into_iter().map(|i| (i.key, i.columns)).collect();
    let host = agent::Host {
        root: &root,
        servers: &models.servers,
    };
    let progress = |done: usize, total: usize| {
        let _ = on_progress.send(NativeNamingProgress { done, total });
    };
    let result = agent::name_relations(&pairs, &options, &host, &flag, &progress).await;
    engine.cancels.lock().map_err(|e| e.to_string())?.remove(&run_id);
    result
}

#[cfg(mobile)]
#[tauri::command]
async fn engine_name_relations() -> Result<HashMap<String, String>, String> {
    Err("phones cannot run a language model".into())
}

/// Resolves a natural-language request to a plan (keywords, native MiniLM embeddings, scoring, planning).
#[tauri::command]
async fn nl_resolve(app: tauri::AppHandle, text: String, mode: Option<String>) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let resolution = nl::resolve(&app, &text, mode.as_deref().unwrap_or("hybrid"));
        serde_json::to_value(resolution).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Loads the embedding model and its anchor vectors ahead of the first request; fails if the model is unavailable.
#[tauri::command]
async fn nl_warm(app: tauri::AppHandle) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || nl::warm(&app))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn engine_finish(
    session: u64,
    answers: Option<HashMap<String, String>>,
    namer_error: Option<String>,
    on_progress: Channel<Progress>,
) -> Result<Response, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let progress = |p: Progress| {
            let _ = on_progress.send(p);
        };
        // The result is already JSON text; hand it to the webview without re-encoding.
        dbe2_core::session::finish(session, answers, namer_error, &progress)
            .map(|json| Response::new(InvokeResponseBody::Json(json)))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn engine_cancel(run_id: String, engine: State<'_, Engine>) {
    if let Ok(c) = engine.cancels.lock() {
        if let Some(flag) = c.get(&run_id) {
            flag.store(true, Ordering::Relaxed);
        }
    }
    // Files uploaded for a run that was cancelled before it started would otherwise stay in memory.
    if let Ok(mut store) = engine.uploads.lock() {
        store.retain(|_, (run, _)| *run != run_id);
    }
}

#[tauri::command]
async fn engine_call(method: String, args: Value) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || dbe2_core::call(&method, args))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // One core stays free for the window, so tabs, dialogs and other workspaces respond during a large run.
    dbe2_core::reserve_cores(1);
    let builder = tauri::Builder::default();
    // A second launch (a file opened from Explorer/Finder while the app runs) hands its files to this window instead
    // of opening another one. It must be the first plugin.
    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, argv, cwd| {
        deliver_opened(app, paths_from_args(argv.into_iter().skip(1), Path::new(&cwd)));
    }));
    let builder = builder
        .manage(Engine::default())
        .manage(OpenedPaths::default())
        .plugin(
            tauri_plugin_log::Builder::new()
                .targets([
                    tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Stdout),
                    tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::LogDir { file_name: None }),
                    tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Webview),
                ])
                .level(log::LevelFilter::Info)
                .build(),
        )
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_store::Builder::new().build())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init());
    // The window opens where and how it was left (the config's `maximized` applies to the first launch only).
    #[cfg(desktop)]
    let builder = builder
        .manage(models::Models::default())
        .plugin(tauri_plugin_window_state::Builder::default().build())
        // In-app updates (checked from the page; see src/services/updater.ts) and the restart that applies one.
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init());
    builder
        .setup(|_app| {
            // The main window, with the material this OS supports (see shell.rs), and the macOS menu bar.
            shell::create_main_window(_app)?;
            #[cfg(target_os = "macos")]
            shell::install_menu(_app)?;
            // Files the app was launched with (Windows and Linux pass them as arguments).
            #[cfg(desktop)]
            {
                let cwd = std::env::current_dir().unwrap_or_default();
                let launch_paths = paths_from_args(std::env::args().skip(1), &cwd);
                _app.state::<Engine>().allow_paths(&launch_paths);
                _app.state::<OpenedPaths>().offer(launch_paths);
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            engine_upload,
            engine_upload_path,
            engine_check_workbook,
            engine_prepare,
            engine_review,
            engine_name_relations,
            ai_status,
            #[cfg(desktop)]
            models::models_status,
            #[cfg(desktop)]
            models::models_search,
            #[cfg(desktop)]
            models::models_files,
            #[cfg(desktop)]
            models::models_download,
            #[cfg(desktop)]
            models::models_install_engine,
            #[cfg(desktop)]
            models::models_cancel,
            #[cfg(desktop)]
            models::models_delete,
            #[cfg(desktop)]
            models::models_set_token,
            nl_resolve,
            nl_warm,
            engine_finish,
            engine_cancel,
            engine_call,
            pick_data_files,
            read_allowed_file,
            take_opened_paths,
            take_opened_files,
            read_opened_file,
            copy_allowed_file,
            export_files_to_folder
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_app, _event| {
            #[cfg(desktop)]
            if let tauri::RunEvent::Exit = _event {
                _app.state::<models::Models>().servers.stop_now();
            }
            // macOS hands opened files to the running app as an event, not as arguments.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Opened { urls } = _event {
                let paths = urls
                    .into_iter()
                    .filter_map(|u| u.to_file_path().ok())
                    .filter(|p| p.is_file() && openable(p))
                    .collect();
                deliver_opened(_app, paths);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_upload_bodies_from_every_webview() {
        let raw = InvokeBody::Raw(b"a,b\n1,2\n".to_vec());
        assert_eq!(upload_bytes(&raw).unwrap(), b"a,b\n1,2\n");
        // Android: base64 text, with and without padding, and every length remainder.
        for (text, bytes) in [
            ("", &b""[..]),
            ("YQ==", b"a"),
            ("YWI=", b"ab"),
            ("YWJj", b"abc"),
            ("YWJjZA", b"abcd"),
        ] {
            assert_eq!(upload_bytes(&InvokeBody::Json(json!(text))).unwrap(), bytes, "{text}");
        }
        let all: Vec<u8> = (0..=255).collect();
        let encoded = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8gISIjJCUmJygpKissLS4vMDEyMzQ1Njc4OTo7PD0+P0BBQkNERUZHSElKS0xNTk9QUVJTVFVWV1hZWltcXV5fYGFiY2RlZmdoaWprbG1ub3BxcnN0dXZ3eHl6e3x9fn+AgYKDhIWGh4iJiouMjY6PkJGSk5SVlpeYmZqbnJ2en6ChoqOkpaanqKmqq6ytrq+wsbKztLW2t7i5uru8vb6/wMHCw8TFxsfIycrLzM3Oz9DR0tPU1dbX2Nna29zd3t/g4eLj5OXm5+jp6uvs7e7v8PHy8/T19vf4+fr7/P3+/w==";
        assert_eq!(upload_bytes(&InvokeBody::Json(json!(encoded))).unwrap(), all);
        assert_eq!(upload_bytes(&InvokeBody::Json(json!([97, 98]))).unwrap(), b"ab");
        assert!(upload_bytes(&InvokeBody::Json(json!("not base64!"))).is_err());
        assert!(upload_bytes(&InvokeBody::Json(json!([300]))).is_err());
        assert!(upload_bytes(&InvokeBody::Json(json!({}))).is_err());
    }

    #[test]
    fn decodes_percent_encoded_names() {
        assert_eq!(decode_name("caf%C3%A9%20orders.csv"), "café orders.csv");
        assert_eq!(decode_name("plain.csv"), "plain.csv");
    }

    #[test]
    fn native_pipeline_runs() {
        let csv = "order_id,customer,city\n1,Ann,Paris\n2,Bob,Rome\n3,Ann,Paris\n";
        let result = dbe2_core::pipeline::process(
            vec![InputFile {
                name: "orders.csv".into(),
                bytes: csv.as_bytes().to_vec(),
            }],
            // A valid pipeline (the engine validates every run): 3NF and SQL with their prerequisites.
            dbe2_core::workflow::planner::plan_for(&["3NF".into(), "SQL Generator".into()], &Default::default())
                .expect("plannable")
                .plan,
            json!({}),
        );
        assert_eq!(result["success"], json!(true), "{result}");
        assert_eq!(result["engine"], json!("rust-native"));
    }
}
