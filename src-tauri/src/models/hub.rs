//! The gateway to Hugging Face: search, file lists, and downloads that can be resumed and are checked.

use super::{token, Installed, Kind, RECOMMENDED};
use reqwest::header::{AUTHORIZATION, RANGE};
use reqwest::StatusCode;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

const HUB: &str = "https://huggingface.co";
const STALLED: Duration = Duration::from_secs(60);
const RETRIES: usize = 8;

pub type Report<'a> = dyn Fn(&str, u64, u64) + Send + Sync + 'a;

pub fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent("dbe2")
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(STALLED)
        .build()
        .map_err(|e| e.to_string())
}

/// `owner/name`, as Hugging Face allows it; also accepts the repository's address.
fn repo_id(text: &str) -> Result<String, String> {
    let t = text.trim().trim_start_matches(HUB).trim_matches('/');
    let ok = |p: &str| {
        !p.is_empty()
            && !p.starts_with('.')
            && p.len() <= 96
            && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    };
    match t.split('/').collect::<Vec<_>>()[..] {
        [owner, name] if ok(owner) && ok(name) => Ok(format!("{owner}/{name}")),
        _ => Err("a repository looks like owner/name".into()),
    }
}

/// A `.gguf` file inside the repository, with no way out of the download folder.
fn file_name(text: &str) -> Result<&str, String> {
    let safe = text.split('/').all(|p| {
        !p.is_empty() && !p.starts_with('.') && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.+".contains(&b))
    });
    if safe && text.to_lowercase().ends_with(".gguf") {
        Ok(text)
    } else {
        Err("only .gguf model files can be downloaded".into())
    }
}

fn refusal(status: StatusCode, repo: &str) -> String {
    match status.as_u16() {
        401 | 403 => format!("{repo} needs a Hugging Face token with access to it (or it does not exist)"),
        404 => format!("{repo} was not found on Hugging Face"),
        429 => "Hugging Face is limiting downloads from this address; wait, or add your token in Settings".into(),
        _ => format!("Hugging Face answered {status}"),
    }
}

async fn get_json(path: &str, query: &[(&str, &str)], repo: &str) -> Result<Value, String> {
    let mut r = client()?.get(format!("{HUB}{path}")).query(query);
    if let Some(t) = token::get() {
        r = r.bearer_auth(t);
    }
    let r = r
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|_| "Hugging Face cannot be reached; check the internet connection".to_string())?;
    if !r.status().is_success() {
        return Err(refusal(r.status(), repo));
    }
    r.json()
        .await
        .map_err(|e| format!("unexpected answer from Hugging Face: {e}"))
}

/// Whether Hugging Face knows this token.
pub async fn check_token(value: &str) -> Result<(), String> {
    let r = client()?
        .get(format!("{HUB}/api/whoami-v2"))
        .bearer_auth(value)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|_| "Hugging Face cannot be reached, so the token was not checked or saved".to_string())?;
    match r.status() {
        s if s.is_success() => Ok(()),
        s if s == StatusCode::UNAUTHORIZED => Err("Hugging Face does not accept this token".into()),
        s => Err(refusal(s, "the account")),
    }
}

/// Repositories with GGUF files, most downloaded first.
pub async fn search(query: &str, kind: Kind) -> Result<Value, String> {
    let text = match kind {
        Kind::Decision if query.trim().is_empty() => "vllm-d3".to_string(),
        _ => query.trim().to_string(),
    };
    let q = [
        ("search", text.as_str()),
        ("filter", "gguf"),
        ("sort", "downloads"),
        ("direction", "-1"),
        ("limit", "20"),
    ];
    let found = get_json("/api/models", &q, "the search").await?;
    let list: Vec<Value> = found
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| {
            let license = m["tags"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .find_map(|t| t.strip_prefix("license:"));
            json!({"repo": m["id"], "downloads": m["downloads"], "likes": m["likes"], "license": license,
                "gated": m["gated"] != json!(false) && !m["gated"].is_null()})
        })
        .collect();
    Ok(json!(list))
}

/// The commit `main` points to now, and the GGUF files in it.
async fn listing(repo: &str) -> Result<(String, Vec<(String, u64, String)>), String> {
    let info = get_json(&format!("/api/models/{repo}"), &[], repo).await?;
    let commit = info["sha"]
        .as_str()
        .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("Hugging Face gave no commit for this repository")?
        .to_string();
    let tree = get_json(
        &format!("/api/models/{repo}/tree/{commit}"),
        &[("recursive", "true")],
        repo,
    )
    .await?;
    let files = tree
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let path = f["path"].as_str()?;
            file_name(path).ok()?;
            Some((
                path.to_string(),
                f["size"].as_u64()?,
                f["lfs"]["oid"].as_str()?.to_string(),
            ))
        })
        .collect();
    Ok((commit, files))
}

/// The model files of a repository: whole models only (no projectors, no split parts).
pub async fn files(repo: &str) -> Result<Value, String> {
    let repo = repo_id(repo)?;
    let (_, mut files) = listing(&repo).await?;
    files.retain(|(p, ..)| {
        let p = p.to_lowercase();
        !p.contains("mmproj") && !p.contains("-of-0") && !p.contains("imatrix")
    });
    files.sort_by_key(|f| f.1);
    let list: Vec<Value> = files
        .iter()
        .map(|(p, size, _)| json!({"file": p, "size": size}))
        .collect();
    Ok(json!({"repo": repo, "files": list}))
}

fn manifest(root: &Path) -> PathBuf {
    root.join("models.json")
}

fn model_path(root: &Path, repo: &str, file: &str) -> PathBuf {
    root.join("models")
        .join(repo.replace('/', "--"))
        .join(file.replace('/', "--"))
}

pub fn path_of(root: &Path, m: &Installed) -> PathBuf {
    model_path(root, &m.repo, &m.file)
}

/// Downloaded models whose file is still there.
pub fn installed(root: &Path) -> Vec<Installed> {
    let list: Vec<Installed> = std::fs::read(manifest(root))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    list.into_iter()
        .filter(|m| {
            // The list is a file on disk: take nothing from it that could name a path elsewhere.
            repo_id(&m.repo).is_ok()
                && file_name(&m.file).is_ok()
                && std::fs::metadata(path_of(root, m)).is_ok_and(|f| f.len() == m.size)
        })
        .collect()
}

/// Held while the model list is read, changed and written: two downloads can finish at once.
static LIST: Mutex<()> = Mutex::new(());

fn save(root: &Path, list: &[Installed]) -> Result<(), String> {
    let text = serde_json::to_vec_pretty(list).map_err(|e| e.to_string())?;
    let tmp = root.join("models.json.tmp");
    std::fs::write(&tmp, text)
        .and_then(|()| std::fs::rename(&tmp, manifest(root)))
        .map_err(|e| format!("the model list could not be saved: {e}"))
}

pub fn delete(root: &Path, id: &str) -> Result<(), String> {
    let _held = LIST.lock().map_err(|e| e.to_string())?;
    let mut list = installed(root);
    let Some(i) = list.iter().position(|m| m.id == id) else {
        return Err("this model is not downloaded".into());
    };
    let m = list.remove(i);
    std::fs::remove_file(path_of(root, &m)).map_err(|e| format!("the model file could not be deleted: {e}"))?;
    save(root, &list)
}

/// Checks a finished file's SHA-256, off the async threads.
async fn sha256(path: PathBuf) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut f = std::fs::File::open(&path).map_err(|e| e.to_string())?;
        let mut h = Sha256::new();
        std::io::copy(&mut f, &mut HashWriter(&mut h)).map_err(|e| e.to_string())?;
        Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
    })
    .await
    .map_err(|e| e.to_string())?
}

struct HashWriter<'a>(&'a mut Sha256);

impl Write for HashWriter<'_> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.update(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Download `url` to `dest`, continuing an earlier attempt, and keep it only if it is exactly the expected file.
pub async fn fetch(
    url: &str,
    dest: &Path,
    want: (u64, &str),
    auth: Option<&str>,
    cancel: &AtomicBool,
    report: &(dyn Fn(u64, u64) + Send + Sync),
) -> Result<(), String> {
    let (size, sum) = want;
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("the folder could not be created: {e}"))?;
    }
    // The checksum in the name keeps a newer version from continuing an older one's file.
    let part = dest.with_extension(format!("{}.part", &sum[..12]));
    let http = client()?;
    let mut failures = 0;
    loop {
        let have = std::fs::metadata(&part).map_or(0, |m| m.len());
        if have >= size {
            break;
        }
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let result = piece(&http, url, &part, have, size, auth, cancel, report).await;
        let now = std::fs::metadata(&part).map_or(0, |m| m.len());
        match result {
            Ok(()) if now > have => failures = 0,
            Err(Stop::Final(e)) => return Err(e),
            other => {
                let e = match other {
                    Err(Stop::Retry(e)) => e,
                    _ => "the server sent nothing".into(),
                };
                // Progress since the last failure means the connection works, only badly.
                failures = if now > have { 1 } else { failures + 1 };
                if failures > RETRIES {
                    return Err(format!("the download stopped: {e}. Start it again to continue"));
                }
                tokio::time::sleep(Duration::from_secs(failures.min(5) as u64)).await;
            }
        }
    }
    report(size, size);
    let got = sha256(part.clone()).await?;
    if got != sum {
        let _ = std::fs::remove_file(&part);
        return Err("the downloaded file is damaged or not the listed one, so it was removed; try again".into());
    }
    std::fs::rename(&part, dest).map_err(|e| format!("the file could not be saved: {e}"))
}

enum Stop {
    Final(String),
    Retry(String),
}

#[allow(clippy::too_many_arguments)]
async fn piece(
    http: &reqwest::Client,
    url: &str,
    part: &Path,
    have: u64,
    size: u64,
    auth: Option<&str>,
    cancel: &AtomicBool,
    report: &(dyn Fn(u64, u64) + Send + Sync),
) -> Result<(), Stop> {
    let mut request = http.get(url).header(RANGE, format!("bytes={have}-"));
    if let Some(t) = auth {
        // reqwest drops this header when the download is redirected to another host.
        request = request.header(AUTHORIZATION, format!("Bearer {t}"));
    }
    let mut r = request
        .send()
        .await
        .map_err(|e| Stop::Retry(e.without_url().to_string()))?;
    let status = r.status();
    if status.is_server_error() {
        return Err(Stop::Retry(format!("the server answered {status}")));
    }
    if !status.is_success() {
        return Err(Stop::Final(refusal(status, "this file")));
    }
    let append = status == StatusCode::PARTIAL_CONTENT;
    let mut done = if append { have } else { 0 };
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(append)
        .truncate(!append)
        .open(part)
        .map_err(|e| Stop::Final(format!("the file could not be written: {e}")))?;
    let mut last = std::time::Instant::now();
    while let Some(bytes) = r.chunk().await.map_err(|e| Stop::Retry(e.without_url().to_string()))? {
        if cancel.load(Ordering::Relaxed) {
            return Err(Stop::Final("cancelled".into()));
        }
        done += bytes.len() as u64;
        if done > size {
            drop(f);
            let _ = std::fs::remove_file(part);
            return Err(Stop::Final("the server sent more than the listed file".into()));
        }
        f.write_all(&bytes)
            .map_err(|e| Stop::Final(format!("the file could not be written (is the disk full?): {e}")))?;
        if last.elapsed() > Duration::from_millis(200) {
            report(done, size);
            last = std::time::Instant::now();
        }
    }
    Ok(())
}

/// Download one model file. A recommended model is fetched at the commit it was tested at, others at today's.
pub async fn download(
    root: &Path,
    repo: &str,
    file: &str,
    kind: Kind,
    cancel: &AtomicBool,
    report: &Report<'_>,
) -> Result<(), String> {
    let repo = repo_id(repo)?;
    let file = file_name(file)?;
    let (commit, size, sum) = match RECOMMENDED.iter().find(|r| r.repo == repo && r.file == file) {
        Some(r) => (r.commit.to_string(), r.size, r.sha256.to_string()),
        None => {
            let (commit, files) = listing(&repo).await?;
            let (_, size, sum) = files
                .into_iter()
                .find(|(p, ..)| p == file)
                .ok_or_else(|| format!("{repo} has no file {file}"))?;
            if sum.len() != 64 || !sum.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err("Hugging Face lists no checksum for this file".into());
            }
            (commit, size, sum.to_lowercase())
        }
    };
    let dest = model_path(root, &repo, file);
    let known = installed(root)
        .iter()
        .any(|m| m.repo == repo && m.file == file && m.sha256 == sum);
    if !known {
        let url = format!("{HUB}/{repo}/resolve/{commit}/{file}");
        let label = file.to_string();
        fetch(&url, &dest, (size, &sum), token::get().as_deref(), cancel, &|d, t| {
            report(&label, d, t);
        })
        .await?;
    }
    let _held = LIST.lock().map_err(|e| e.to_string())?;
    let mut list = installed(root);
    list.retain(|m| m.repo != repo || m.file != file);
    list.push(Installed {
        id: format!("{repo}/{file}"),
        repo,
        file: file.to_string(),
        commit,
        sha256: sum,
        size,
        kind,
    });
    save(root, &list)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn names_cannot_leave_the_folder() {
        assert_eq!(
            repo_id(" https://huggingface.co/unsloth/Qwen3.5-2B-GGUF/ ").unwrap(),
            "unsloth/Qwen3.5-2B-GGUF"
        );
        for bad in ["", "a", "../b", "a/..", "a/b/c", "a/b?x=1", "a\\b/c"] {
            assert!(repo_id(bad).is_err(), "{bad}");
        }
        assert!(file_name("q4/model-Q4_K_M.gguf").is_ok());
        for bad in [
            "model.bin",
            "../x.gguf",
            "a/../x.gguf",
            "C:x.gguf",
            "/x.gguf",
            "a\\x.gguf",
        ] {
            assert!(file_name(bad).is_err(), "{bad}");
        }
    }

    /// Serves `body` with range support; the first answer breaks off half way.
    fn server(body: &'static [u8]) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for (i, stream) in listener.incoming().enumerate() {
                let mut s = stream.unwrap();
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap();
                let head = String::from_utf8_lossy(&buf[..n]).to_lowercase();
                let from: usize = head
                    .split("bytes=")
                    .nth(1)
                    .unwrap()
                    .split('-')
                    .next()
                    .unwrap()
                    .parse()
                    .unwrap();
                let rest = &body[from..];
                write!(
                    s,
                    "HTTP/1.1 206 Partial Content\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    rest.len()
                )
                .unwrap();
                s.write_all(if i == 0 { &rest[..rest.len() / 2] } else { rest })
                    .unwrap();
            }
        });
        url
    }

    #[test]
    fn a_broken_download_continues_and_a_wrong_file_is_removed() {
        let dir = std::env::temp_dir().join(format!("dbe2-hub-{}", std::process::id()));
        let dest = dir.join("m.gguf");
        let body: &[u8] = b"0123456789abcdef";
        let sum: String = Sha256::digest(body).iter().map(|b| format!("{b:02x}")).collect();
        let go = |sum: &str| {
            let (url, sum) = (server(body), sum.to_string());
            tauri::async_runtime::block_on(async {
                fetch(&url, &dest, (16, &sum), None, &AtomicBool::new(false), &|_, _| ()).await
            })
        };
        go(&sum).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), body);
        std::fs::remove_file(&dest).unwrap();
        assert!(go(&"0".repeat(64)).unwrap_err().contains("damaged"));
        assert!(!dest.exists());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "nothing is left behind");
        std::fs::remove_dir(&dir).unwrap();
    }
}
