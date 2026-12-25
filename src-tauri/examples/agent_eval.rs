//! Runs the cleaning agent with a real model on messy files, and writes what it decided for `erd_eval` to score.
//!
//! `cargo run --release -p dbe2 --example agent_eval -- <folder> <answers folder> <options JSON> [name…]`
//!
//! The folder holds `<name>-dirty.csv`. The options are the app's (`aiReview`, `aiLocalUrl`, `aiLlm`, `aiGpu`, …);
//! downloaded models are looked for in `DBE2_AI`, the app's `ai` folder. Then:
//! `cargo run --release -p dbe2-core --example erd_eval -- <folder> <answers folder>`.
#[cfg(desktop)]
fn main() {
    use dbe2_core::pipeline::{benches, InputFile};
    use dbe2_lib::{agent, models::runtime::Servers};
    use serde_json::Value;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let [folder, answers, options, only @ ..] = &args[..] else {
        panic!("usage: agent_eval <folder> <answers folder> <options JSON> [name…]");
    };
    let options: Value = serde_json::from_str(options).expect("options are JSON");
    let root = PathBuf::from(std::env::var("DBE2_AI").unwrap_or_default());
    let servers = Servers::default();
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .expect("a folder")
        .flatten()
        .filter_map(|e| Some(e.file_name().to_str()?.strip_suffix("-dirty.csv")?.to_string()))
        .filter(|n| only.is_empty() || only.contains(n))
        .collect();
    names.sort();
    for name in names {
        let bytes = std::fs::read(Path::new(folder).join(format!("{name}-dirty.csv"))).unwrap();
        let file = InputFile {
            name: format!("{name}.csv"),
            bytes,
        };
        let start = std::time::Instant::now();
        let b = benches(vec![file], &["Data Cleaner".into()], &options, &|| false);
        println!("== {name}: ready in {:.1?}", start.elapsed());
        let host = agent::Host {
            root: &root,
            servers: &servers,
        };
        let stop = AtomicBool::new(false);
        let run = agent::run(b, &options, &host, &stop, &|m| eprintln!("  … {m}"));
        let out = tauri::async_runtime::block_on(run);
        let status = &out["status"];
        println!(
            "{:.0?}, model {}, rated {}, error {}",
            start.elapsed(),
            status["model"],
            status["rated"],
            status["error"]
        );
        for log in status["log"].as_array().into_iter().flatten() {
            for s in log["steps"].as_array().into_iter().flatten() {
                let mark = if s["ok"] == true { " " } else { "!" };
                println!(
                    "  {mark} {}: {}",
                    s["tool"].as_str().unwrap_or(""),
                    s["text"].as_str().unwrap_or("")
                );
            }
            println!("  = done");
        }
        if let Some(d) = out["decisions"].get(&name) {
            std::fs::write(Path::new(answers).join(format!("{name}.json")), d.to_string()).unwrap();
        }
    }
    tauri::async_runtime::block_on(servers.stop_all());
}

#[cfg(not(desktop))]
fn main() {}
