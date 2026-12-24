//! Compares the engine's ER diagram of messy files with one designed by hand.
//!
//! `cargo run --release -p dbe2-core --example erd_eval -- <folder> [answers folder]`
//!
//! The folder holds `<name>-dirty.csv` for each design in `examples/erd-eval/designs.json`, and `<name>-clean.csv` with
//! the true values if they are known, to count the cells the repairs got right and wrong. With an answers folder,
//! `<name>.json` there is a language model's answer to the review question, which is written to `<name>.prompt.txt`.
use dbe2_core::cleaning::Decisions;
use dbe2_core::csv::parse_streaming;
use dbe2_core::data_processor::clean_in_place;
use dbe2_core::pipeline::{process, review_requests, InputFile};
use dbe2_core::review::{accept, schema, SYSTEM};
use dbe2_core::table::Table;
use serde_json::{json, Value};
use std::collections::BTreeSet;

const OPS: [&str; 17] = [
    "Data Loader",
    "Data Cleaner",
    "Atomicity Checker",
    "Data Type Profiler",
    "Column Classifier",
    "1NF",
    "FD Miner",
    "Key Discovery",
    "Cardinality Analyzer",
    "2NF",
    "3NF",
    "Lossless Check",
    "Dependency Preservation",
    "Relation Detector",
    "ERD Generator",
    "Relation Generator",
    "Report Generator",
];

fn set(v: &Value) -> BTreeSet<String> {
    let list = v.as_array().into_iter().flatten();
    // `Sub-Category` and `sub_category` are the same column.
    list.filter_map(|x| x.as_str().map(|x| x.to_lowercase().replace([' ', '-'], "_")))
        .collect()
}

/// `6:55 a.m.` as `06:55`, the way the engine writes times; other text as it is.
fn canonical(s: &str) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let time = s
        .strip_suffix(" a.m.")
        .map(|t| (t, 0))
        .or(s.strip_suffix(" p.m.").map(|t| (t, 12)));
    match time.and_then(|(t, half)| Some((t.split_once(':')?, half))) {
        Some(((h, m), half)) => format!("{:02}:{m}", h.parse::<u32>().unwrap_or(0) % 12 + half),
        None => s,
    }
}

/// Compare the cells with the true ones, before and after the repairs.
fn check_cells(dirty: &[u8], clean: &[u8], decisions: &Decisions) {
    let read = |b: &[u8]| {
        let mut t = parse_streaming(&String::from_utf8_lossy(b), usize::MAX, None).0;
        clean_in_place(&mut t);
        t
    };
    let (before, truth) = (read(dirty), read(clean));
    let mut after = read(dirty);
    dbe2_core::cleaning::clean(&mut after, "t", decisions, &Default::default());
    if before.len() != truth.len() || after.len() != truth.len() {
        println!("  rows differ from the true file, so cells were not compared");
        return;
    }
    for (c, name) in before.columns_raw().iter().enumerate() {
        let text = |t: &Table, r: usize| canonical(t.rows[r].get(c).and_then(|x| x.as_str()).unwrap_or(""));
        let (mut wrong, mut left, mut broken) = (0, 0, 0);
        let mut examples = Vec::new();
        for r in 0..truth.len() {
            let (b, a, t) = (text(&before, r), text(&after, r), text(&truth, r));
            wrong += usize::from(b != t);
            left += usize::from(b != t && a != t);
            broken += usize::from(b == t && a != t);
            if a != t && examples.len() < 3 {
                examples.push(format!("{b} -> {a}, truth {t}"));
            }
        }
        if wrong + broken > 0 {
            println!("    {name}: {wrong} wrong cells, {left} left, {broken} broken {examples:?}");
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let folder = args.first().expect("a folder with <name>-dirty.csv files");
    // `ERD_EVAL_DESIGNS` names another file of designs, for data that is not in the list.
    let designs = match std::env::var("ERD_EVAL_DESIGNS") {
        Ok(path) => std::fs::read_to_string(path).unwrap(),
        Err(_) => include_str!("../../../examples/erd-eval/designs.json").to_string(),
    };
    let designs: Value = serde_json::from_str(&designs).unwrap();
    let ops: Vec<String> = OPS.iter().map(|s| s.to_string()).collect();
    for (name, design) in designs.as_object().unwrap() {
        let Ok(bytes) = std::fs::read(format!("{folder}/{name}-dirty.csv")) else {
            println!("== {name}: no file\n");
            continue;
        };
        let file = || InputFile {
            name: format!("{name}.csv"),
            bytes: bytes.clone(),
        };
        let mut options = json!({"namingMode": "rules"});
        if let Some(answers) = args.get(1) {
            // Of several tables in one file, only the main one is reviewed here.
            for r in review_requests(vec![file()], &ops, &options, &|| false)
                .into_iter()
                .take(1)
            {
                let text = format!("{SYSTEM}\n\n{}\n\nJSON schema: {}", r.prompt, schema());
                std::fs::write(format!("{answers}/{name}.prompt.txt"), text).unwrap();
                if let Ok(answer) = std::fs::read_to_string(format!("{answers}/{name}.json")) {
                    match accept(&r, &answer) {
                        Ok(d) => options["reviewDecisions"] = json!({ r.table: d }),
                        Err(e) => println!("answer not used: {e}"),
                    }
                }
            }
        }
        let decisions = options["reviewDecisions"][name].clone();
        let start = std::time::Instant::now();
        let result = process(vec![file()], ops.clone(), options);
        println!("== {name} ({:.1?})", start.elapsed());
        if result["success"] != json!(true) {
            println!("failed: {}\n", result["error"]);
            continue;
        }
        let made: Vec<(String, BTreeSet<String>, BTreeSet<String>)> = result["relations"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                let name = r["name"].as_str().unwrap_or("").to_string();
                (name, set(&r["attributes"]), set(&r["primaryKey"]))
            })
            .collect();
        // Attribute placements (entity, column): shared, designed, made.
        let (mut shared, mut designed) = (0, 0);
        let mut used = BTreeSet::new();
        let entities = design["entities"].as_object().unwrap();
        // The most similar pairs belong together.
        let mut pairs = Vec::new();
        for (entity, e) in entities {
            let (want, key) = (set(&e["attributes"]), set(&e["key"]));
            for (i, m) in made.iter().enumerate().filter(|(_, m)| !m.1.is_disjoint(&want)) {
                let alike = m.1.intersection(&want).count() * 1000 / m.1.union(&want).count();
                pairs.push((alike, usize::from(m.2 == key), entity, i));
            }
        }
        pairs.sort_by(|a, b| b.cmp(a));
        let mut partner: std::collections::BTreeMap<&String, usize> = Default::default();
        for (_, _, entity, i) in pairs {
            if !partner.contains_key(entity) && !partner.values().any(|p| *p == i) {
                partner.insert(entity, i);
            }
        }
        for (entity, e) in entities {
            let (want, key) = (set(&e["attributes"]), set(&e["key"]));
            designed += want.len();
            let Some(&i) = partner.get(entity) else {
                println!("  MISSING {entity} {want:?}");
                continue;
            };
            used.insert(i);
            let (n, have, pk) = &made[i];
            shared += have.intersection(&want).count();
            let (lost, extra): (Vec<_>, Vec<_>) = (want.difference(have).collect(), have.difference(&want).collect());
            if lost.is_empty() && extra.is_empty() && *pk == key {
                println!("  same    {entity}");
            } else {
                println!("  DIFFERS {entity} ~ {n}: without {lost:?}, also {extra:?}, key {pk:?}");
            }
        }
        for (i, (n, have, pk)) in made.iter().enumerate() {
            if !used.contains(&i) {
                println!("  EXTRA   {n} {have:?} key {pk:?}");
            }
        }
        let total: usize = made.iter().map(|m| m.1.len()).sum();
        println!(
            "  {} of {} tables, F1 {:.2}, lossless {}",
            made.len(),
            entities.len(),
            2.0 * shared as f64 / (designed + total) as f64,
            result["losslessCheck"]["isLossless"]
        );
        for t in result["dataCleaning"]["tables"].as_array().into_iter().flatten() {
            println!(
                "  cleaned {} cells, {} rows removed",
                t["cellsChanged"], t["rowsRemoved"]
            );
            if std::env::var("ERD_EVAL_VERBOSE").is_ok() {
                for r in t["repairs"].as_array().unwrap() {
                    println!(
                        "    {} {}: {} -> {} ({})",
                        r["kind"], r["column"], r["from"], r["to"], r["cells"]
                    );
                }
                for i in t["issues"].as_array().unwrap() {
                    println!("    ? {}: {}", i["column"], i["message"]);
                }
            }
        }
        if let Ok(truth) = std::fs::read(format!("{folder}/{name}-clean.csv")) {
            check_cells(&bytes, &truth, &serde_json::from_value(decisions).unwrap_or_default());
        }
        println!();
    }
}
