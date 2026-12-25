//! Language and decision models the user downloads from Hugging Face, and the program that runs them.
//!
//! Nothing is bundled and nothing is fetched on its own: every download starts with a click in Settings. A model is a
//! single GGUF file (weights and metadata, no code); its SHA-256 must match what Hugging Face lists for the pinned
//! commit. Models run in llama.cpp's server ([`runtime`]), a separate process that listens on this machine only.

pub mod gpu;
pub mod hub;
pub mod runtime;
pub mod token;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State};

/// What a model is used for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Writes text and calls tools: drives data cleaning and names tables.
    Llm,
    /// Answers typed questions with probabilities in one pass: rates rules and repairs.
    Decision,
}

/// A downloaded model.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Installed {
    /// `<owner>/<repo>/<file>`.
    pub id: String,
    pub repo: String,
    pub file: String,
    pub commit: String,
    pub sha256: String,
    pub size: u64,
    pub kind: Kind,
}

/// A model suggested in Settings, for people who do not want to search.
pub struct Recommended {
    pub kind: Kind,
    pub repo: &'static str,
    pub file: &'static str,
    pub commit: &'static str,
    pub sha256: &'static str,
    pub size: u64,
    pub license: &'static str,
    pub label: &'static str,
    pub note: &'static str,
}

pub const RECOMMENDED: &[Recommended] = &[
    Recommended {
        kind: Kind::Llm,
        repo: "unsloth/Qwen3.5-2B-GGUF",
        file: "Qwen3.5-2B-Q4_K_M.gguf",
        commit: "f6d5376be1edb4d416d56da11e5397a961aca8ae",
        sha256: "aaf42c8b7c3cab2bf3d69c355048d4a0ee9973d48f16c731c0520ee914699223",
        size: 1_280_835_840,
        license: "Apache-2.0",
        label: "Qwen3.5 2B",
        note: "Small and quick. Runs on most computers with 8 GB of memory.",
    },
    Recommended {
        kind: Kind::Llm,
        repo: "unsloth/Qwen3.5-4B-GGUF",
        file: "Qwen3.5-4B-Q4_K_M.gguf",
        commit: "e87f176479d0855a907a41277aca2f8ee7a09523",
        sha256: "00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4",
        size: 2_740_937_888,
        license: "Apache-2.0",
        label: "Qwen3.5 4B",
        note:
            "Finds more errors than the 2B, but takes several times longer. Best with a graphics card of 6 GB or more.",
    },
    Recommended {
        kind: Kind::Decision,
        repo: "ggml-org/vllm-d3-lite-GGUF",
        file: "vllm-d3-lite-Q8_0.gguf",
        commit: "0d544132bc35075d6346013f56454ea6dc19e640",
        sha256: "14e1d3ad398bdc245b5afe42e4e2a90e12b17fac699d3ab28c3b7632aaacc827",
        size: 1_082_017_408,
        license: "Apache-2.0",
        label: "vLLM D3 Lite",
        note: "Gives the language model a second opinion on each open question.",
    },
];

/// Models, downloads in progress and running servers.
#[derive(Default)]
pub struct Models {
    downloads: Mutex<HashMap<String, Arc<AtomicBool>>>,
    pub servers: runtime::Servers,
}

pub fn root(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_local_data_dir()
        .map_err(|e| format!("no data folder: {e}"))?;
    Ok(dir.join("ai"))
}

/// The chosen model of a kind, or the first downloaded one.
pub fn choose(root: &std::path::Path, kind: Kind, wanted: &str) -> Option<Installed> {
    let all = hub::installed(root);
    let mut of_kind = all.into_iter().filter(|m| m.kind == kind);
    let list: Vec<Installed> = of_kind.by_ref().collect();
    list.iter().find(|m| m.id == wanted).or(list.first()).cloned()
}

/// Everything the Settings page and the cleaning section show about models.
#[tauri::command]
pub async fn models_status(app: AppHandle) -> Result<Value, String> {
    let root = root(&app)?;
    let status = tauri::async_runtime::spawn_blocking(move || {
        let recommended: Vec<Value> = RECOMMENDED
            .iter()
            .map(|r| {
                json!({"id": format!("{}/{}", r.repo, r.file), "kind": r.kind, "repo": r.repo, "file": r.file,
                    "size": r.size, "license": r.license, "label": r.label, "note": r.note})
            })
            .collect();
        let gpus = gpu::detect();
        json!({
            "supported": runtime::supported(),
            "installed": hub::installed(&root),
            "recommended": recommended,
            "gpus": gpus,
            "engines": runtime::engines(&root, &gpus),
            "token": token::status(),
            "folder": root,
        })
    })
    .await
    .map_err(|e| e.to_string())?;
    Ok(status)
}

#[tauri::command]
pub async fn models_search(query: String, kind: Kind) -> Result<Value, String> {
    hub::search(&query, kind).await
}

#[tauri::command]
pub async fn models_files(repo: String) -> Result<Value, String> {
    hub::files(&repo).await
}

#[derive(Clone, Serialize)]
pub struct DownloadProgress {
    pub label: String,
    pub done: u64,
    pub total: u64,
}

/// Runs `work` as the cancellable download `id`.
async fn as_download<F>(models: &Models, id: &str, work: impl FnOnce(Arc<AtomicBool>) -> F) -> Result<(), String>
where
    F: std::future::Future<Output = Result<(), String>>,
{
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut all = models.downloads.lock().map_err(|e| e.to_string())?;
        if all.contains_key(id) {
            return Err("this download is already running".into());
        }
        all.insert(id.to_string(), cancel.clone());
    }
    let result = work(cancel).await;
    models.downloads.lock().map_err(|e| e.to_string())?.remove(id);
    result
}

/// Downloads a model, and the engine that runs it when that is still missing. A cancelled download can be resumed.
#[tauri::command]
pub async fn models_download(
    app: AppHandle,
    repo: String,
    file: String,
    kind: Kind,
    gpu: String,
    on_progress: Channel<DownloadProgress>,
    models: State<'_, Models>,
) -> Result<(), String> {
    let root = root(&app)?;
    as_download(&models, &format!("{repo}/{file}"), |cancel| async move {
        let report = |label: &str, done, total| {
            let _ = on_progress.send(DownloadProgress {
                label: label.to_string(),
                done,
                total,
            });
        };
        runtime::install(&root, runtime::Backend::parse(&gpu), &cancel, &report).await?;
        hub::download(&root, &repo, &file, kind, &cancel, &report).await
    })
    .await
}

/// Downloads the engine for a graphics card (or the processor).
#[tauri::command]
pub async fn models_install_engine(
    app: AppHandle,
    gpu: String,
    on_progress: Channel<DownloadProgress>,
    models: State<'_, Models>,
) -> Result<(), String> {
    let root = root(&app)?;
    as_download(&models, &format!("engine/{gpu}"), |cancel| async move {
        let report = |label: &str, done, total| {
            let _ = on_progress.send(DownloadProgress {
                label: label.to_string(),
                done,
                total,
            });
        };
        runtime::install(&root, runtime::Backend::parse(&gpu), &cancel, &report).await
    })
    .await
}

#[tauri::command]
pub fn models_cancel(id: String, models: State<'_, Models>) {
    if let Ok(all) = models.downloads.lock() {
        if let Some(flag) = all.get(&id) {
            flag.store(true, Ordering::Relaxed);
        }
    }
}

#[tauri::command]
pub async fn models_delete(app: AppHandle, id: String, models: State<'_, Models>) -> Result<(), String> {
    // A running server keeps its model file open.
    models.servers.stop_all().await;
    let root = root(&app)?;
    tauri::async_runtime::spawn_blocking(move || hub::delete(&root, &id))
        .await
        .map_err(|e| e.to_string())?
}

/// Stores the user's Hugging Face token in the system's credential store; an empty text removes it. It is never
/// handed back to the interface.
#[tauri::command]
pub async fn models_set_token(value: String) -> Result<Value, String> {
    let value = value.trim().to_string();
    if !value.is_empty() {
        hub::check_token(&value).await?;
    }
    tauri::async_runtime::spawn_blocking(move || token::set(&value))
        .await
        .map_err(|e| e.to_string())??;
    Ok(json!(token::status()))
}
