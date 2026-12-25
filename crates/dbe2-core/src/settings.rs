//! Application settings rules: defaults, limits, role presets, imports, and the mapping onto
//! processing options. The interface only stores what these functions return.

use serde_json::{json, Map, Value};

/// What lives outside the settings object: the applied theme and the naming switch.
fn env_str(env: &Value, key: &str, fallback: &str) -> String {
    env.get(key).and_then(Value::as_str).unwrap_or(fallback).to_string()
}

fn defaults() -> Map<String, Value> {
    let v = json!({
        "theme": "system", "compactDensity": false, "showMinimap": true, "confirmCloseWorkspace": true,
        "erdNotation": "crow", "erdDirection": "TB", "erdShowAttributes": "auto",
        "erdExportTheme": "match", "erdPngScale": 2,
        "skipPreambleRows": true, "mergeOverlappingFiles": false,
        "repairAnomalies": true, "aiReview": "models", "aiLlm": "", "aiDecision": "", "aiGpu": "off", "aiLocalUrl": "http://127.0.0.1:11434", "aiLocalModel": "",
        "aiClaudeModel": "claude-opus-5-6",
        "maxLhsSize": 4, "fdSampleSize": 10000, "nearKeyRatio": 0.9, "fdNullSemantics": "equal",
        "completeDeterminantsOnly": true, "acceptApproximateFDs": false, "minFdConfidence": 0.85,
        "minRowsForNonKeyDeterminants": 10, "deterministicFdBudget": false, "maxFdCombinations": 250000,
        "timeoutMs": 30000, "flagSpuriousFds": true,
        "namingMode": "model", "mvdMaxAttributes": 24, "mvdTimeoutMs": 15000,
        "losslessVerifyMaxRows": 2000000, "fkMinContainment": 0.95, "fkMinScore": 0.7,
        "sqlDialect": "sqlite", "sqlIncludeDropTable": false, "sqlIncludeFkIndexes": false,
        "sqlIncludeComments": true,
        "lowMemoryMode": false, "enableParallelProcessing": true, "maxParallelFiles": 0,
        "memoryBudgetMb": 0, "keepIntermediateRows": false,
        "teachingMode": false, "showTheoryExplanations": true
    });
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

/// Settings the role presets leave alone: how the app looks and behaves, not how it analyses.
/// Which model reviews the data is a choice about privacy, so a preset never changes it either.
const PRESET_KEEPS: [&str; 11] = [
    "theme",
    "compactDensity",
    "showMinimap",
    "confirmCloseWorkspace",
    "aiReview",
    "aiLlm",
    "aiDecision",
    "aiGpu",
    "aiLocalUrl",
    "aiLocalModel",
    "aiClaudeModel",
];

const PRESET_IDS: [&str; 5] = ["balanced", "researcher", "engineer", "student", "lowMemory"];

fn preset_info(id: &str) -> (&'static str, &'static str, &'static str, Value) {
    match id {
        "researcher" => (
            "Researcher",
            "Exact & Reproducible",
            "Full-data FD scan, deterministic budget, no near-key pruning, 24-col 4NF, and print-ready B&W SVG exports.",
            json!({"fdSampleSize": 0, "nearKeyRatio": 1.0, "fdNullSemantics": "distinct",
                "deterministicFdBudget": true, "maxFdCombinations": 500000, "timeoutMs": 0,
                "flagSpuriousFds": true, "mvdMaxAttributes": 24, "losslessVerifyMaxRows": 2000000,
                "erdExportTheme": "print", "erdPngScale": 3, "showTheoryExplanations": true}),
        ),
        "engineer" => (
            "Engineer",
            "Production DDL",
            "PostgreSQL DDL with FK indexes and comments, Crow’s foot diagrams, and parallel multi-file processing.",
            json!({"sqlDialect": "postgresql", "sqlIncludeFkIndexes": true, "sqlIncludeComments": true,
                "erdNotation": "crow", "erdShowAttributes": "always", "enableParallelProcessing": true,
                "lowMemoryMode": false, "fkMinContainment": 0.95, "fkMinScore": 0.7}),
        ),
        "student" => (
            "Student",
            "Guided Learning",
            "Teaching hints, theory explanations, Chen textbook notation, spurious-FD warnings, and instant rule-based naming.",
            json!({"teachingMode": true, "showTheoryExplanations": true, "flagSpuriousFds": true,
                "erdNotation": "chen", "erdShowAttributes": "always", "namingMode": "rules",
                "sqlIncludeComments": true}),
        ),
        "lowMemory" => (
            "Low Memory",
            "Laptops & Huge CSVs",
            "Serializes multi-file analysis, caps memory budget, releases intermediate rows early, and names tables from their keys.",
            json!({"lowMemoryMode": true, "maxParallelFiles": 1, "memoryBudgetMb": 2048,
                "keepIntermediateRows": false, "namingMode": "rules", "fdSampleSize": 5000}),
        ),
        _ => (
            "Balanced",
            "Default",
            "Fast parallel analysis, smart near-key pruning, and interactive Crow’s foot ERDs.",
            json!({}),
        ),
    }
}

/// The allowed values of a text setting.
fn allowed(key: &str) -> Option<&'static [&'static str]> {
    Some(match key {
        "theme" => &["system", "light", "dark"],
        "erdNotation" => &["crow", "chen", "barker", "uml", "all"],
        "erdDirection" => &["TB", "LR"],
        "erdShowAttributes" => &["auto", "always", "never"],
        "erdExportTheme" => &["match", "light", "dark", "print"],
        "fdNullSemantics" => &["equal", "distinct"],
        "namingMode" => &["model", "rules"],
        "aiReview" => &["models", "server", "claude", "off"],
        "aiGpu" => &["off", "cuda", "vulkan"],
        "sqlDialect" => &["sqlite", "postgresql", "mysql", "ansi", "all"],
        _ => return None,
    })
}

/// The limits of a numeric setting, and whether it keeps two decimals instead of being whole.
fn range(key: &str) -> Option<(f64, f64, bool)> {
    Some(match key {
        "maxLhsSize" => (1.0, 6.0, false),
        "fdSampleSize" => (0.0, 500_000.0, false),
        "nearKeyRatio" => (0.5, 1.0, true),
        "minFdConfidence" => (0.5, 1.0, true),
        "minRowsForNonKeyDeterminants" => (0.0, 1000.0, false),
        "maxFdCombinations" => (10_000.0, 10_000_000.0, false),
        "timeoutMs" => (0.0, 600_000.0, false),
        "mvdMaxAttributes" => (6.0, 36.0, false),
        "mvdTimeoutMs" => (1_000.0, 120_000.0, false),
        "losslessVerifyMaxRows" => (10_000.0, 10_000_000.0, false),
        "fkMinContainment" => (0.5, 1.0, true),
        "fkMinScore" => (0.4, 0.95, true),
        "maxParallelFiles" => (0.0, 32.0, false),
        "memoryBudgetMb" => (0.0, 131_072.0, false),
        _ => return None,
    })
}

/// Complete, valid settings from anything stored, imported or typed.
pub fn sanitize(raw: &Value, env: &Value) -> Map<String, Value> {
    let mut out = defaults();
    out.insert("theme".into(), env_str(env, "theme", "system").into());
    out.insert("namingMode".into(), env_str(env, "namingMode", "model").into());
    let Some(src) = raw.as_object() else {
        return out;
    };
    for (key, slot) in out.iter_mut() {
        let Some(v) = src.get(key) else { continue };
        if key == "erdPngScale" {
            *slot = json!(if v.as_f64() == Some(3.0) { 3 } else { 2 });
        } else if let Some(list) = allowed(key) {
            if v.as_str().is_some_and(|s| list.contains(&s)) {
                *slot = v.clone();
            }
        } else if key == "aiLocalUrl" {
            // An emptied or unusable address falls back to the default.
            if let Some(u) = v
                .as_str()
                .map(str::trim)
                .filter(|u| re!(r"(?i)^https?://[^\s/]+").is_match(u))
            {
                *slot = u.into();
            }
        } else if ["aiLocalModel", "aiClaudeModel", "aiLlm", "aiDecision"].contains(&key.as_str()) {
            if let Some(m) = v.as_str().map(str::trim).filter(|m| m.len() <= 200) {
                if key != "aiClaudeModel" || !m.is_empty() {
                    *slot = m.into();
                }
            }
        } else if let Some((min, max, decimal)) = range(key) {
            let n = v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()));
            if let Some(n) = n.filter(|n| n.is_finite()) {
                let n = n.clamp(min, max);
                *slot = if decimal {
                    json!((n * 100.0).round() / 100.0)
                } else {
                    json!(n.round() as i64)
                };
            }
        } else if v.is_boolean() {
            *slot = v.clone();
        }
    }
    // Before v12, "local" meant a model server. Whoever set one up keeps it; the rest get downloaded models, which
    // fall back to a server at the usual address.
    if src.get("aiReview") == Some(&json!("local")) {
        let d = defaults();
        let own = ["aiLocalUrl", "aiLocalModel"].iter().any(|k| out[*k] != d[*k]);
        out.insert("aiReview".into(), if own { "server" } else { "models" }.into());
    }
    out
}

fn preset_settings(id: &str, current: &Map<String, Value>, env: &Value) -> Map<String, Value> {
    // Merge over clean defaults so flags from an earlier preset never leak into this one.
    let mut next = defaults();
    next.insert("namingMode".into(), env_str(env, "namingDefault", "model").into());
    if let Value::Object(patch) = preset_info(id).3 {
        next.extend(patch);
    }
    for key in PRESET_KEEPS {
        if let Some(v) = current.get(key) {
            next.insert(key.into(), v.clone());
        }
    }
    sanitize(&Value::Object(next), env)
}

/// Numbers compare by value: `1` and `1.0` are the same setting.
fn same(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

fn matching_preset(settings: &Map<String, Value>, env: &Value) -> Option<&'static str> {
    PRESET_IDS.into_iter().find(|id| {
        preset_settings(id, settings, env)
            .iter()
            .all(|(k, v)| settings.get(k).is_some_and(|have| same(have, v)))
    })
}

/// Engine processing options for these settings.
fn processing_options(s: &Map<String, Value>) -> Value {
    let get = |k: &str| s.get(k).cloned().unwrap_or(Value::Null);
    let on = |k: &str| s.get(k).and_then(Value::as_bool).unwrap_or(false);
    let mut out = Map::new();
    for key in [
        "maxLhsSize",
        "fdSampleSize",
        "nearKeyRatio",
        "fdNullSemantics",
        "completeDeterminantsOnly",
        "acceptApproximateFDs",
        "minFdConfidence",
        "minRowsForNonKeyDeterminants",
        "namingMode",
        "mvdMaxAttributes",
        "mvdTimeoutMs",
        "losslessVerifyMaxRows",
        "fkMinContainment",
        "fkMinScore",
        "skipPreambleRows",
        "mergeOverlappingFiles",
        "repairAnomalies",
        "aiReview",
        "aiLlm",
        "aiDecision",
        "aiGpu",
        "aiLocalUrl",
        "aiLocalModel",
        "aiClaudeModel",
        "sqlIncludeDropTable",
        "sqlIncludeFkIndexes",
        "sqlIncludeComments",
        "lowMemoryMode",
        "enableParallelProcessing",
        "keepIntermediateRows",
    ] {
        out.insert(key.into(), get(key));
    }
    // Cleaning is the agent's work: without a language model the data stays as it is.
    out.insert("cleaningNeedsModel".into(), json!(true));
    let deterministic = on("deterministicFdBudget");
    out.insert(
        "timeout".into(),
        if deterministic { json!(0) } else { get("timeoutMs") },
    );
    if deterministic {
        out.insert("maxFdCombinations".into(), get("maxFdCombinations"));
    }
    // "All" renders every dialect; PostgreSQL, first on the SQL page, is the one shown first.
    let all = get("sqlDialect") == json!("all");
    out.insert(
        "sqlDialect".into(),
        if all { json!("postgresql") } else { get("sqlDialect") },
    );
    out.insert("sqlAllDialects".into(), json!(all));
    for key in ["maxParallelFiles", "memoryBudgetMb"] {
        if s.get(key).and_then(Value::as_f64).is_some_and(|n| n > 0.0) {
            out.insert(key.into(), get(key));
        }
    }
    Value::Object(out)
}

fn state_of(settings: Map<String, Value>, env: &Value) -> Value {
    json!({
        "activePreset": matching_preset(&settings, env),
        "processingOptions": processing_options(&settings),
        "settings": settings,
    })
}

/// The defaults and the presets to offer.
pub fn catalog() -> Value {
    let presets: Vec<Value> = PRESET_IDS
        .iter()
        .map(|id| {
            let (label, audience, description, _) = preset_info(id);
            json!({"id": id, "label": label, "audience": audience, "description": description})
        })
        .collect();
    json!({"defaults": defaults(), "presets": presets})
}

/// `{settings, activePreset, processingOptions}` for stored or edited settings.
pub fn state(raw: &Value, env: &Value) -> Value {
    state_of(sanitize(raw, env), env)
}

/// The state after applying a preset over `current`; an unknown id changes nothing.
pub fn apply_preset(id: &str, current: &Value, env: &Value) -> Value {
    let current = sanitize(current, env);
    if PRESET_IDS.contains(&id) {
        state_of(preset_settings(id, &current, env), env)
    } else {
        state_of(current, env)
    }
}

/// Reads an exported settings file. Settings the file leaves out keep their value in `base`.
pub fn import(text: &str, base: &Value, env: &Value) -> Result<Value, String> {
    let parsed: Value = serde_json::from_str(text).map_err(|_| "Invalid settings file".to_string())?;
    let obj = parsed.as_object().ok_or("Invalid settings file")?;
    let inner = obj.get("settings").and_then(Value::as_object).unwrap_or(obj);
    let mut merged = sanitize(base, env);
    merged.extend(inner.clone());
    Ok(state(&Value::Object(merged), env))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> Value {
        json!({"theme": "dark", "namingMode": "rules", "namingDefault": "rules"})
    }

    #[test]
    fn clamps_and_rejects() {
        let s = sanitize(
            &json!({"maxLhsSize": 99, "erdNotation": "nope", "fkMinScore": 0.123, "compactDensity": "yes"}),
            &env(),
        );
        assert_eq!(s["maxLhsSize"], json!(6));
        assert_eq!(s["erdNotation"], json!("crow"));
        assert_eq!(s["fkMinScore"], json!(0.4));
        assert_eq!(s["compactDensity"], json!(false));
        assert_eq!(s["theme"], json!("dark"));
    }

    #[test]
    fn presets_match_and_map() {
        let st = apply_preset("researcher", &json!({"theme": "light"}), &env());
        assert_eq!(st["activePreset"], json!("researcher"));
        assert_eq!(st["settings"]["theme"], json!("light"));
        assert_eq!(st["processingOptions"]["timeout"], json!(0));
        assert_eq!(st["processingOptions"]["maxFdCombinations"], json!(500000));
        assert!(st["processingOptions"].get("memoryBudgetMb").is_none());
    }

    #[test]
    fn older_ai_choices_carry_over() {
        let review = |v: Value| sanitize(&v, &env())["aiReview"].clone();
        assert_eq!(review(json!({"aiReview": "local"})), json!("models"));
        assert_eq!(
            review(json!({"aiReview": "local", "aiLocalModel": "qwen3"})),
            json!("server")
        );
        assert_eq!(review(json!({"aiReview": "claude"})), json!("claude"));
    }

    #[test]
    fn import_keeps_the_rest() {
        let st = import(
            r#"{"settings":{"erdNotation":"uml"}}"#,
            &json!({"sqlDialect": "all"}),
            &env(),
        )
        .unwrap();
        assert_eq!(st["settings"]["erdNotation"], json!("uml"));
        assert_eq!(st["processingOptions"]["sqlAllDialects"], json!(true));
        assert!(import("[]", &Value::Null, &env()).is_err());
    }
}
