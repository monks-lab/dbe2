//! llama.cpp's server, which runs the downloaded models.
//!
//! The release is pinned, and each archive must match the SHA-256 below. It runs as a separate process that listens on
//! 127.0.0.1 at a random port with a random key, never goes online (`--offline`), frees its memory when idle, and ends
//! with the app.

use super::gpu::Gpu;
use super::hub::{self, Report};
use super::Kind;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// llama.cpp v1.2.0.
const BUILD: &str = "b13368";
const RELEASES: &str = "https://github.com/ggml-org/llama.cpp/releases/download";
/// Loading a large model from a slow disk takes minutes.
const LOAD_TIMEOUT: Duration = Duration::from_secs(300);
/// The agent's conversation about one table; a decision model reads one question at a time.
const LLM_CONTEXT: usize = 16_384;
const DECISION_CONTEXT: usize = 8_192;

/// What computes: the processor, or a graphics card through CUDA or Vulkan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Backend {
    Cpu,
    Cuda,
    Vulkan,
}

impl Backend {
    pub fn parse(s: &str) -> Backend {
        match s {
            "cuda" => Backend::Cuda,
            "vulkan" => Backend::Vulkan,
            _ => Backend::Cpu,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Backend::Cpu => "cpu",
            Backend::Cuda => "cuda",
            Backend::Vulkan => "vulkan",
        }
    }
}

struct Archive {
    file: &'static str,
    size: u64,
    sha256: &'static str,
}

macro_rules! archive {
    ($file:literal, $size:literal, $sha256:literal $(,)?) => {
        Archive {
            file: $file,
            size: $size,
            sha256: $sha256,
        }
    };
}

/// The archives for this system and backend, or none if there is no build.
fn archives(backend: Backend) -> &'static [Archive] {
    match (std::env::consts::OS, std::env::consts::ARCH, backend) {
        ("windows", "x86_64", Backend::Cpu) => &[archive!(
            "llama-b13368-bin-win-cpu-x64.zip",
            27_446_602,
            "6ddc1b22f4d41c191097cb1474e6ccc64d76f006c2b178cb04c61e64cddc103f",
        )],
        ("windows", "aarch64", Backend::Cpu) => &[archive!(
            "llama-b13368-bin-win-cpu-arm64.zip",
            15_285_060,
            "657c75770f99e64ad1be8714244af0889e68fa77cb12fc080867e497286c7598",
        )],
        // Built with CUDA 12.4, which still has code for older cards (GTX 900 and 1000).
        ("windows", "x86_64", Backend::Cuda) => &[
            archive!(
                "llama-b13368-bin-win-cuda-12.4-x64.zip",
                389_543_210,
                "3295675782a69300436556f588fc56c3bd09200c6c9a259aca1114c0bcd56654",
            ),
            archive!(
                "cudart-llama-bin-win-cuda-12.4-x64.zip",
                391_443_627,
                "8c79a9b226de4b3cacfd1f83d24f962d0773be79f1e7b75c6af4ded7e32ae1d6",
            ),
        ],
        ("windows", "x86_64", Backend::Vulkan) => &[archive!(
            "llama-b13368-bin-win-vulkan-x64.zip",
            30_696_248,
            "77549767d85ad0fa04d8c5823394baad7b24ee032e2f444b065c65d51e125a07",
        )],
        ("linux", "x86_64", Backend::Cpu) => &[archive!(
            "llama-b13368-bin-ubuntu-x64.tar.gz",
            24_501_903,
            "20bc773e5520fd593df1cd7f51d9845f4b7e565296fbda940db739727358ba83",
        )],
        ("linux", "aarch64", Backend::Cpu) => &[archive!(
            "llama-b13368-bin-ubuntu-arm64.tar.gz",
            19_904_357,
            "d8d87879ea308f4f3e6bfcd2ed2b913e39da20d1da890958607be6aa51494580",
        )],
        ("linux", "x86_64", Backend::Cuda) => &[
            archive!(
                "llama-b13368-bin-ubuntu-cuda-12.8-x64.tar.gz",
                242_645_820,
                "ded84158a9ea5af84349398dee449a17ab266584a2aa77ddfd1cf8dd7729cf82",
            ),
            archive!(
                "cudart-llama-b13368-bin-ubuntu-cuda-12.8-x64.tar.gz",
                594_379_620,
                "c9bd3c9415eecbd5295e160845264d153e6715977be83b3469130d2900f5bc22",
            ),
        ],
        ("linux", "x86_64", Backend::Vulkan) => &[archive!(
            "llama-b13368-bin-ubuntu-vulkan-x64.tar.gz",
            29_003_767,
            "cf3808175fe69d93f2b5283a9585638603cb61a7b4e6bb7e03fc2f8994ebddd5",
        )],
        ("macos", "aarch64", Backend::Cpu) => &[archive!(
            "llama-b13368-bin-macos-arm64.tar.gz",
            17_629_551,
            "615d610946ca893197d29d6fe4fced29db4a65aafc06c6883617902cdf8b066c",
        )],
        _ => &[],
    }
}

/// Whether models can run here at all (there is no engine for Macs with an Intel processor).
pub fn supported() -> bool {
    !archives(Backend::Cpu).is_empty()
}

/// Whether the engine's CUDA build runs on this card and driver.
fn cuda_fits(g: &Gpu) -> bool {
    let needs = if cfg!(windows) { 12_040 } else { 12_080 };
    g.driver_cuda.is_some_and(|v| v >= needs) && g.compute.is_some_and(|c| c >= 50)
}

/// The engines to offer: the processor's, and those that fit the graphics cards found.
pub fn engines(root: &Path, gpus: &[Gpu]) -> Vec<Value> {
    [Backend::Cpu, Backend::Cuda, Backend::Vulkan]
        .into_iter()
        .filter(|b| match b {
            Backend::Cpu => true,
            Backend::Cuda => gpus.iter().any(cuda_fits),
            // Works on NVIDIA cards too, and is a far smaller download than CUDA.
            Backend::Vulkan => !gpus.is_empty(),
        })
        .filter(|b| !archives(*b).is_empty())
        .map(|b| {
            let size: u64 = archives(b).iter().map(|a| a.size).sum();
            json!({"backend": b.name(), "size": size, "installed": server_path(root, b).is_some()})
        })
        .collect()
}

fn folder(root: &Path, backend: Backend) -> PathBuf {
    root.join("engine").join(format!("{BUILD}-{}", backend.name()))
}

const SERVER: &str = if cfg!(windows) {
    "llama-server.exe"
} else {
    "llama-server"
};

/// The installed server program. The marker is written last, so a half-unpacked engine does not count.
fn server_path(root: &Path, backend: Backend) -> Option<PathBuf> {
    let dir = folder(root, backend);
    let inside = std::fs::read_to_string(dir.join("installed")).ok()?;
    let path = dir.join(inside.trim());
    (path.file_name()? == SERVER && path.is_file()).then_some(path)
}

/// Download and unpack the engine, unless it is there.
pub async fn install(root: &Path, backend: Backend, cancel: &AtomicBool, report: &Report<'_>) -> Result<(), String> {
    // Two models downloaded at once both need the engine: the second waits for the first one's.
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = loop {
        if let Ok(guard) = ONE.try_lock() {
            break guard;
        }
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    if server_path(root, backend).is_some() {
        return Ok(());
    }
    let list = archives(backend);
    if list.is_empty() {
        return Err("there is no model engine for this kind of computer".into());
    }
    let total: u64 = list.iter().map(|a| a.size).sum();
    let (downloads, dir) = (root.join("downloads"), folder(root, backend));
    let mut before = 0;
    for a in list {
        let dest = downloads.join(a.file);
        if !std::fs::metadata(&dest).is_ok_and(|m| m.len() == a.size) {
            let url = format!("{RELEASES}/{BUILD}/{}", a.file);
            hub::fetch(&url, &dest, (a.size, a.sha256), None, cancel, &|done, _| {
                report("Model engine", before + done, total);
            })
            .await?;
        }
        before += a.size;
    }
    let paths: Vec<PathBuf> = list.iter().map(|a| downloads.join(a.file)).collect();
    tauri::async_runtime::spawn_blocking(move || {
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        for p in &paths {
            unpack(p, &dir).map_err(|e| format!("the engine could not be unpacked: {e}"))?;
        }
        let server = find_server(&dir).ok_or("the engine's archive has no server program")?;
        let inside = server.strip_prefix(&dir).map_err(|e| e.to_string())?;
        std::fs::write(dir.join("installed"), inside.to_string_lossy().as_bytes()).map_err(|e| e.to_string())?;
        for p in &paths {
            let _ = std::fs::remove_file(p);
        }
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Both unpackers refuse entries that point outside `dir`.
fn unpack(archive: &Path, dir: &Path) -> Result<(), String> {
    let f = std::fs::File::open(archive).map_err(|e| e.to_string())?;
    if archive.extension().is_some_and(|e| e == "zip") {
        zip::ZipArchive::new(f)
            .and_then(|mut z| z.extract(dir))
            .map_err(|e| e.to_string())
    } else {
        tar::Archive::new(flate2::read::GzDecoder::new(f))
            .unpack(dir)
            .map_err(|e| e.to_string())
    }
}

fn find_server(dir: &Path) -> Option<PathBuf> {
    let mut folders = vec![dir.to_path_buf()];
    while let Some(d) = folders.pop() {
        for e in std::fs::read_dir(d).ok()?.flatten() {
            let p = e.path();
            if p.is_dir() {
                folders.push(p);
            } else if e.file_name() == SERVER {
                return Some(p);
            }
        }
    }
    None
}

/// A running server.
pub struct Server {
    child: Child,
    pub url: String,
    pub key: String,
    /// What it runs: a different model or backend needs a new server.
    model: PathBuf,
    backend: Backend,
    /// Windows closes this with the app, however the app ends, and that ends the server.
    #[cfg(windows)]
    _job: Option<win32job::Job>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// At most one server per kind of model.
#[derive(Default, Clone)]
pub struct Servers(Arc<tokio::sync::Mutex<HashMap<Kind, Server>>>);

/// How to reach a running server.
#[derive(Clone, Debug)]
pub struct Endpoint {
    pub url: String,
    pub key: String,
}

fn random_key() -> Result<String, String> {
    let mut b = [0u8; 24];
    getrandom::fill(&mut b).map_err(|e| e.to_string())?;
    Ok(b.iter().map(|b| format!("{b:02x}")).collect())
}

impl Servers {
    pub async fn stop_all(&self) {
        self.0.lock().await.clear();
    }

    /// Ends one server, so that its memory (the graphics card's above all) is free for the next model.
    pub async fn stop(&self, kind: Kind) {
        self.0.lock().await.remove(&kind);
    }

    /// For the app's exit, where nothing can be awaited.
    pub fn stop_now(&self) {
        if let Ok(mut s) = self.0.try_lock() {
            s.clear();
        }
    }

    /// The server for `model`, started if it is not running.
    pub async fn endpoint(
        &self,
        root: &Path,
        kind: Kind,
        model: &Path,
        backend: Backend,
        cancel: &AtomicBool,
    ) -> Result<Endpoint, String> {
        let mut all = self.0.lock().await;
        if let Some(s) = all.get_mut(&kind) {
            let alive = matches!(s.child.try_wait(), Ok(None));
            if alive && s.model == model && s.backend == backend {
                return Ok(Endpoint {
                    url: s.url.clone(),
                    key: s.key.clone(),
                });
            }
            all.remove(&kind);
        }
        let program = server_path(root, backend)
            .ok_or("the model engine for this setting is not downloaded; open Settings, AI models")?;
        let server = start(root, &program, kind, model, backend, cancel).await?;
        let endpoint = Endpoint {
            url: server.url.clone(),
            key: server.key.clone(),
        };
        all.insert(kind, server);
        Ok(endpoint)
    }
}

async fn start(
    root: &Path,
    program: &Path,
    kind: Kind,
    model: &Path,
    backend: Backend,
    cancel: &AtomicBool,
) -> Result<Server, String> {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map_err(|e| format!("no free port: {e}"))?
        .port();
    let key = random_key()?;
    let log_path = root.join(if kind == Kind::Llm { "llm.log" } else { "decision.log" });
    let log = std::fs::File::create(&log_path).map_err(|e| e.to_string())?;
    let mut c = Command::new(program);
    c.arg("--model").arg(model);
    c.args(["--host", "127.0.0.1", "--port", &port.to_string()]);
    c.args(["--parallel", "1", "--no-ui", "--offline", "--sleep-idle-seconds", "300"]);
    match kind {
        Kind::Llm => c.args(["--ctx-size", &LLM_CONTEXT.to_string(), "--jinja", "--reasoning", "off"]),
        // The whole question has to fit in one batch.
        Kind::Decision => {
            let n = DECISION_CONTEXT.to_string();
            c.args(["--ctx-size", &n, "--batch-size", &n, "--ubatch-size", &n])
        }
    };
    // Apple's build uses the graphics cores on its own; elsewhere the layers that fit go to the card.
    if backend == Backend::Cpu && !cfg!(target_os = "macos") {
        c.args(["--gpu-layers", "0"]);
    }
    // Free memory to leave on the card, in MiB. The usual 1024 keeps a quarter of a 4 GB card empty.
    c.args(["--fit-target", "400"]);
    // One core stays free for the window. Not on the command line, where other programs could read it: the key.
    let cores = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
    c.args(["--threads", &(cores / 2).max(1).to_string()]);
    c.args(["--threads-batch", &cores.saturating_sub(1).max(1).to_string()]);
    c.env("LLAMA_API_KEY", &key);
    c.env_remove("HF_TOKEN");
    c.current_dir(program.parent().unwrap_or(root));
    c.stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: prctl is async-signal-safe and only asks the kernel to end this child with its parent.
        unsafe {
            c.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                Ok(())
            });
        }
    }
    let child = c.spawn().map_err(|e| format!("the model engine did not start: {e}"))?;
    #[cfg(windows)]
    let job = {
        use std::os::windows::io::AsRawHandle;
        let mut limits = win32job::ExtendedLimitInfo::new();
        limits.limit_kill_on_job_close();
        win32job::Job::create_with_limit_info(&limits)
            .ok()
            .filter(|j| j.assign_process(child.as_raw_handle() as isize).is_ok())
    };
    // From here on, an early return drops the server, which ends the process.
    let mut server = Server {
        child,
        url: format!("http://127.0.0.1:{port}"),
        key,
        model: model.to_path_buf(),
        backend,
        #[cfg(windows)]
        _job: job,
    };
    let http = hub::client()?;
    let began = std::time::Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        if let Ok(Some(status)) = server.child.try_wait() {
            return Err(format!(
                "the model could not be loaded ({status}): {}",
                last_error(&log_path)
            ));
        }
        let health = http
            .get(format!("{}/health", server.url))
            .timeout(Duration::from_secs(2))
            .send()
            .await;
        if health.is_ok_and(|r| r.status().is_success()) {
            if kind == Kind::Decision && !decides(&http, &server).await {
                return Err(
                    "the chosen file is not a decision model the engine can run; choose another in Settings".into(),
                );
            }
            return Ok(server);
        }
        if began.elapsed() > LOAD_TIMEOUT {
            return Err("the model took too long to load".into());
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// Whether the running model can answer decision questions: the engine lists that among its outputs. Many models are
/// called decision models and need a program of their own.
async fn decides(http: &reqwest::Client, server: &Server) -> bool {
    let request = http
        .get(format!("{}/v1/models", server.url))
        .bearer_auth(&server.key)
        .timeout(Duration::from_secs(5));
    let Ok(answer) = request.send().await else { return false };
    let models: serde_json::Value = answer.json().await.unwrap_or_default();
    models["data"][0]["architecture"]["output_modalities"]
        .as_array()
        .is_some_and(|m| m.iter().any(|v| v == "decisions"))
}

/// The last line of the server's log that names a problem.
fn last_error(log: &Path) -> String {
    let text = std::fs::read(log)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let line = text
        .lines()
        .rev()
        .find(|l| {
            let l = l.to_lowercase();
            l.contains("error") || l.contains("failed") || l.contains("unable")
        })
        .or_else(|| text.lines().last())
        .unwrap_or("no message");
    line.chars().take(200).collect()
}
