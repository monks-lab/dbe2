//! Sends the engine's review questions (`dbe2_core::review`) to a language model and returns the accepted answers.
//!
//! Two providers, chosen in Settings:
//!   `local`   a model server on this machine or network: Ollama, or any server with the OpenAI chat API
//!             (LM Studio, llama.cpp). Nothing leaves the machine unless the user points it elsewhere.
//!   `claude`  the Claude API through the official SDK, which finds the credentials itself (`ANTHROPIC_API_KEY`, or an
//!             `ant auth login` profile). The app never sees or stores a key.
//! A review that fails never fails the run: the rules still clean the data, and the status says what happened.

use anthropic::types::beta::messages::{
    BetaEffortLevel, BetaFallbacksParam, BetaJsonOutputFormat, BetaMessageParam, BetaOutputConfig, BetaStopReason,
    MessageCreateParams,
};
use dbe2_core::review::{accept, schema, Request, SYSTEM};
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const LOCAL_URL: &str = "http://127.0.0.1:11434";
const CLAUDE_MODEL: &str = "claude-opus-5-6";
const MAX_TOKENS: i64 = 16_000;
/// A local model on a CPU can take minutes for one table.
const LOCAL_TIMEOUT: Duration = Duration::from_secs(600);

fn option<'a>(options: &'a Value, key: &str) -> Option<&'a str> {
    options
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

enum Model {
    Ollama {
        http: reqwest::Client,
        url: String,
        name: String,
    },
    OpenAi {
        http: reqwest::Client,
        url: String,
        name: String,
    },
    Claude {
        client: anthropic::Client,
        name: String,
    },
}

impl Model {
    fn name(&self) -> &str {
        match self {
            Model::Ollama { name, .. } | Model::OpenAi { name, .. } | Model::Claude { name, .. } => name,
        }
    }
}

async fn get_json(http: &reqwest::Client, url: String) -> Option<Value> {
    let r = http.get(url).timeout(Duration::from_secs(5)).send().await.ok()?;
    r.error_for_status().ok()?.json().await.ok()
}

/// The configured model, or the first installed one that can chat.
fn pick(list: Option<&Value>, key: &str, wanted: Option<&str>) -> Result<String, String> {
    if let Some(w) = wanted {
        return Ok(w.to_string());
    }
    list.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|m| m.get(key).and_then(Value::as_str))
        .find(|n| !n.to_lowercase().contains("embed"))
        .map(str::to_string)
        .ok_or_else(|| "the model server has no chat model installed".into())
}

async fn connect(options: &Value) -> Result<Model, String> {
    if option(options, "aiReview") == Some("claude") {
        let client = anthropic::Client::from_env().map_err(|e| format!("Claude is not set up: {e}"))?;
        let name = option(options, "aiClaudeModel").unwrap_or(CLAUDE_MODEL).to_string();
        return Ok(Model::Claude { client, name });
    }
    let url = option(options, "aiLocalUrl").unwrap_or(LOCAL_URL).trim_end_matches('/');
    let url = url.strip_suffix("/v1").unwrap_or(url).to_string();
    let wanted = option(options, "aiLocalModel");
    let http = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(2))
        .build()
        .map_err(|e| e.to_string())?;
    if let Some(tags) = get_json(&http, format!("{url}/api/tags"))
        .await
        .filter(|v| v["models"].is_array())
    {
        let name = pick(tags.get("models"), "name", wanted)?;
        return Ok(Model::Ollama { http, url, name });
    }
    match get_json(&http, format!("{url}/v1/models")).await {
        Some(models) => {
            let name = pick(models.get("data"), "id", wanted)?;
            Ok(Model::OpenAi { http, url, name })
        }
        None => Err(format!("no model server answers at {url}")),
    }
}

async fn post(http: &reqwest::Client, url: String, body: Value) -> Result<Value, String> {
    let r = http
        .post(url)
        .timeout(LOCAL_TIMEOUT)
        .json(&body)
        .send()
        .await
        .map_err(|e| format!("the model server did not answer: {e}"))?;
    let status = r.status();
    if !status.is_success() {
        let text: String = r.text().await.unwrap_or_default().chars().take(200).collect();
        return Err(format!("the model server answered {status}: {text}"));
    }
    r.json()
        .await
        .map_err(|e| format!("the model server's answer could not be read: {e}"))
}

async fn ask(model: &Model, prompt: &str) -> Result<String, String> {
    let messages = json!([{"role": "system", "content": SYSTEM}, {"role": "user", "content": prompt}]);
    match model {
        Model::Ollama { http, url, name } => {
            // Ollama cuts a prompt that is longer than its context, so ask for room (about three bytes per token).
            let context = (prompt.len() / 3 + 6_000).clamp(8_192, 65_536);
            let body = json!({"model": name, "messages": messages, "stream": false, "format": schema(),
                "options": {"temperature": 0, "num_ctx": context}});
            let v = post(http, format!("{url}/api/chat"), body).await?;
            Ok(v["message"]["content"].as_str().unwrap_or_default().to_string())
        }
        Model::OpenAi { http, url, name } => {
            let format = json!({"type": "json_schema",
                "json_schema": {"name": "review", "strict": true, "schema": schema()}});
            let body = json!({"model": name, "messages": messages, "stream": false, "temperature": 0,
                "response_format": format});
            let v = post(http, format!("{url}/v1/chat/completions"), body).await?;
            Ok(v["choices"][0]["message"]["content"]
                .as_str()
                .unwrap_or_default()
                .to_string())
        }
        Model::Claude { client, name } => {
            let output = BetaOutputConfig::new()
                .effort(BetaEffortLevel::Medium)
                .format(BetaJsonOutputFormat::new(schema()));
            let params = MessageCreateParams::new(name.as_str(), [BetaMessageParam::user(prompt)], MAX_TOKENS)
                .system(SYSTEM)
                .output_config(output)
                .add_beta("server-side-fallback-2026-07-01")
                .fallbacks(BetaFallbacksParam::Default);
            let message = client
                .beta()
                .messages()
                .create(params)
                .await
                .map_err(|e| e.to_string())?;
            match message.stop_reason {
                Some(BetaStopReason::EndTurn) => Ok(message.text().to_string()),
                Some(other) => Err(format!("Claude stopped early ({})", other.as_str())),
                None => Err("Claude gave no complete answer".into()),
            }
        }
    }
}

async fn until_cancelled(cancel: &AtomicBool) {
    while !cancel.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Ask every question; returns `{decisions, status}` for the engine's `reviewDecisions` and `reviewStatus` options.
pub async fn run(
    requests: &[Request],
    options: &Value,
    cancel: &AtomicBool,
    progress: &(dyn Fn(usize, &str) + Sync),
) -> Value {
    let provider = option(options, "aiReview").unwrap_or("local").to_string();
    let mut decisions = Map::new();
    let mut errors: Vec<String> = Vec::new();
    let mut name = None;
    let mut connected = false;
    let work = async {
        let model = match connect(options).await {
            Ok(m) => m,
            Err(e) => {
                errors.push(e);
                return;
            }
        };
        connected = true;
        name = Some(model.name().to_string());
        for (i, r) in requests.iter().enumerate() {
            progress(i, &r.table);
            match ask(&model, &r.prompt).await.and_then(|text| accept(r, &text)) {
                Ok(d) => {
                    decisions.insert(r.table.clone(), json!(d));
                }
                Err(e) => errors.push(format!("{}: {e}", r.table)),
            }
        }
    };
    tokio::select! {
        () = work => {}
        () = until_cancelled(cancel) => {}
    }
    let status = json!({
        "provider": provider, "model": name, "connected": connected,
        "tables": decisions.len(), "asked": requests.len(),
        "error": (!errors.is_empty()).then(|| errors.join("; ")),
    });
    json!({"decisions": decisions, "status": status})
}

#[cfg(test)]
mod tests {
    use super::*;
    use dbe2_core::pipeline::{review_requests, InputFile};
    use std::io::{Read, Write};

    fn questions() -> Vec<Request> {
        let mut csv = String::from("order_id,customer_id,city\n");
        for i in 0..24 {
            let city = if i == 0 {
                "NYC"
            } else {
                ["New York", "Boston", "Austin", "Denver"][i % 4]
            };
            csv.push_str(&format!("{i},C{},{city}\n", i % 4));
        }
        let file = InputFile {
            name: "orders.csv".into(),
            bytes: csv.into_bytes(),
        };
        // Keep the engine's own repair of row 0 out of the way: this test is about the model's answer.
        let options = json!({"keptOriginals": ["orders/conflict/city/NYC/New York"]});
        review_requests(vec![file], &["Data Cleaner".into()], &options, &|| false)
    }

    /// A server that speaks just enough of Ollama's API and answers every chat with `content`.
    fn server(content: &'static str) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut s = stream.unwrap();
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let n = s.read(&mut chunk).unwrap();
                    buf.extend_from_slice(&chunk[..n]);
                    let text = String::from_utf8_lossy(&buf).to_lowercase();
                    let Some(head) = text.find("\r\n\r\n") else { continue };
                    let length = text
                        .split("content-length: ")
                        .nth(1)
                        .and_then(|t| t.split("\r\n").next()?.parse::<usize>().ok())
                        .unwrap_or(0);
                    if n == 0 || buf.len() >= head + 4 + length {
                        break;
                    }
                }
                let body = if buf.starts_with(b"GET /api/tags") {
                    json!({"models": [{"name": "nomic-embed-text"}, {"name": "test-model"}]})
                } else {
                    json!({"message": {"role": "assistant", "content": content}})
                }
                .to_string();
                write!(s, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        url
    }

    fn review(url: &str) -> Value {
        let options = json!({"aiReview": "local", "aiLocalUrl": url});
        tauri::async_runtime::block_on(run(&questions(), &options, &AtomicBool::new(false), &|_, _| ()))
    }

    #[test]
    fn a_local_model_decides_what_the_rules_cannot() {
        let url = server(
            r#"{"merges":[{"column":"city","from":"NYC","to":"New York","reason":"Abbreviation"}],"dependencies":[]}"#,
        );
        let out = review(&url);
        assert_eq!(out["status"]["model"], json!("test-model"), "{out}");
        assert_eq!(
            out["decisions"]["orders"]["merges"][0]["to"],
            json!("New York"),
            "{out}"
        );
        assert_eq!(out["status"]["error"], Value::Null);
    }

    #[test]
    fn a_missing_or_confused_model_only_reports() {
        let out = review("http://127.0.0.1:9");
        assert_eq!(out["status"]["connected"], json!(false));
        assert!(out["status"]["error"].is_string());
        let out = review(&server("no idea"));
        assert_eq!(
            (&out["status"]["connected"], &out["decisions"]),
            (&json!(true), &json!({}))
        );
        assert!(out["status"]["error"].as_str().unwrap().contains("JSON"));
    }
}
