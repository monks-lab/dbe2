//! Result-view normalization: derives a uniform UI view model from either a single-table
//! or multi-table engine result (relations at every normal form, ERD relations, FDs with
//! plausibility and confidence assessments, keys, MVDs, QA checks, SQL DDL text, and
//! Markdown report text).

use serde_json::{json, Value};
use std::collections::HashMap;

/// Tables with fewer than this many rows trigger small-table FD plausibility warnings.
pub const SMALL_TABLE_ROWS: usize = 100;
/// Strict lower bound for "high" FD confidence tier (> 98%).
pub const HIGH_CONFIDENCE_THRESHOLD: f64 = 0.98;
/// Strict lower bound for "medium" FD confidence tier (90–98%).
pub const MEDIUM_CONFIDENCE_THRESHOLD: f64 = 0.90;

/// Classify a functional dependency's confidence into `"high"`, `"medium"`, or `"low"`.
pub fn confidence_tier(confidence: f64) -> &'static str {
    if confidence > HIGH_CONFIDENCE_THRESHOLD {
        "high"
    } else if confidence > MEDIUM_CONFIDENCE_THRESHOLD {
        "medium"
    } else {
        "low"
    }
}

/// Human-readable interpretation for a confidence tier.
pub fn fd_interpretation(tier: &str) -> &'static str {
    match tier {
        "high" => "This dependency is highly reliable and recommended for normalization. It shows a strong deterministic relationship between the left-hand side attributes and the right-hand side attribute.",
        "medium" => "This dependency has moderate confidence and may be useful for normalization. Consider reviewing the violations to understand data quality issues.",
        _ => "This dependency has low confidence and should be reviewed carefully. High violation count suggests potential data quality issues or complex relationships.",
    }
}

/// Heuristic plausibility warning for FDs that may hold only by coincidence on small or wide tables.
pub fn spurious_risk_reason(lhs_len: usize, coverage: f64, row_count: Option<usize>) -> Option<String> {
    if let Some(rc) = row_count {
        if rc > 0 && rc < SMALL_TABLE_ROWS && lhs_len >= 2 {
            return Some(format!(
                "Composite determinant ({lhs_len} columns) on a small table ({rc} rows) may hold by chance."
            ));
        }
    }
    if (0.85..1.0).contains(&coverage) && lhs_len >= 2 {
        return Some(format!(
            "Determinant is {:.0}% unique across rows; verify this reflects a real domain rule rather than coincidental uniqueness.",
            coverage * 100.0
        ));
    }
    if lhs_len >= 3 && coverage >= 0.75 {
        return Some(format!(
            "Wide determinant ({lhs_len} columns) with high group uniqueness ({:.0}%); inspect before relying on it for schema splits.",
            coverage * 100.0
        ));
    }
    None
}

/// Annotate every FD with its confidence tier, plausibility risk warning, and interpretation,
/// and compute summary counts + small-table warning metadata.
pub fn assess_fds(
    fds: &[Value],
    table_rows: Option<&HashMap<String, usize>>,
    single_table_rows: Option<usize>,
) -> Value {
    let mut high = 0usize;
    let mut medium = 0usize;
    let mut low = 0usize;
    let mut small_table_fd_count = 0usize;
    let mut tables_with_fds: std::collections::HashSet<String> = std::collections::HashSet::new();

    let annotated: Vec<Value> = fds
        .iter()
        .map(|fd| {
            let lhs_len = fd.get("lhs").and_then(Value::as_array).map(|a| a.len()).unwrap_or(1);
            let confidence = fd.get("confidence").and_then(Value::as_f64).unwrap_or(0.0);
            let coverage = fd.get("coverage").and_then(Value::as_f64).unwrap_or(0.0);
            let table_name = fd.get("table").and_then(Value::as_str);
            if let Some(t) = table_name {
                tables_with_fds.insert(t.to_string());
            }
            let row_count = match table_name {
                Some(t) => table_rows.and_then(|m| m.get(t).copied()),
                None => single_table_rows,
            };
            if let (Some(_), Some(rc)) = (table_name, row_count) {
                if rc < SMALL_TABLE_ROWS {
                    small_table_fd_count += 1;
                }
            }
            let tier = confidence_tier(confidence);
            match tier {
                "high" => high += 1,
                "medium" => medium += 1,
                _ => low += 1,
            }
            let risk = spurious_risk_reason(lhs_len, coverage, row_count);
            let interp = fd_interpretation(tier);

            if let Some(obj) = fd.as_object() {
                let mut copy = obj.clone();
                copy.insert("confidenceTier".into(), json!(tier));
                copy.insert("spuriousRiskReason".into(), json!(risk));
                copy.insert("interpretation".into(), json!(interp));
                Value::Object(copy)
            } else {
                fd.clone()
            }
        })
        .collect();

    let mut small_tables: Vec<Value> = Vec::new();
    if let Some(rows_map) = table_rows {
        let mut pairs: Vec<(&String, &usize)> = rows_map
            .iter()
            .filter(|(name, &rc)| rc < SMALL_TABLE_ROWS && tables_with_fds.contains(*name))
            .collect();
        pairs.sort_by(|a, b| a.0.cmp(b.0));
        for (name, &rc) in pairs {
            small_tables.push(json!({ "table": name, "rowCount": rc }));
        }
    }

    json!({
        "fds": annotated,
        "summary": {
            "smallTableRowsThreshold": SMALL_TABLE_ROWS,
            "counts": {
                "high": high,
                "medium": medium,
                "low": low,
            },
            "smallTables": small_tables,
            "smallTableFdCount": small_table_fd_count,
        }
    })
}

fn non_empty_array(v: Option<&Value>) -> Option<&Vec<Value>> {
    v.and_then(Value::as_array).filter(|arr| !arr.is_empty())
}

fn flat_map_tables(tables: &[Value], field: &str) -> Vec<Value> {
    let mut out = Vec::new();
    for t in tables {
        if let Some(arr) = t.get(field).and_then(Value::as_array) {
            out.extend(arr.iter().cloned());
        }
    }
    out
}

fn text_from_file_or_fallback(found_content: Option<&Value>, fallback: Option<&Value>) -> String {
    let raw = match found_content {
        Some(v) if !v.is_null() && v.as_str() != Some("") => Some(v),
        _ => match fallback {
            Some(v) if !v.is_null() && v.as_str() != Some("") => Some(v),
            _ => None,
        },
    };
    match raw {
        None => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

/// Extract the unified view model consumed by both the desktop Output screen and mobile Results screen.
pub fn extract_result_views(results: &Value) -> Value {
    let is_multi_table = results.get("isMultiTable").and_then(Value::as_bool).unwrap_or(false);
    let multi_tables: Vec<Value> = results
        .get("tables")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let cross_table_relationships: Vec<Value> = results
        .get("crossTableRelationships")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let relation_data: Vec<Value> = if let Some(arr) = non_empty_array(results.get("relations")) {
        arr.clone()
    } else if !multi_tables.is_empty() {
        flat_map_tables(&multi_tables, "thirdNormalForm")
    } else {
        vec![]
    };

    let relations_1nf: Vec<Value> = if let Some(arr) = non_empty_array(results.get("relations1NF")) {
        arr.clone()
    } else if !multi_tables.is_empty() {
        flat_map_tables(&multi_tables, "firstNormalForm")
    } else {
        vec![]
    };

    let relations_2nf: Vec<Value> = if let Some(arr) = non_empty_array(results.get("relations2NF")) {
        arr.clone()
    } else if !multi_tables.is_empty() {
        flat_map_tables(&multi_tables, "secondNormalForm")
    } else {
        vec![]
    };

    let relations_bcnf: Vec<Value> = if let Some(arr) = non_empty_array(results.get("bcnf")) {
        arr.clone()
    } else if !multi_tables.is_empty() {
        flat_map_tables(&multi_tables, "bcnf")
    } else {
        vec![]
    };

    let relations_4nf: Vec<Value> = if let Some(arr) = non_empty_array(results.get("relations4NF")) {
        arr.clone()
    } else if !multi_tables.is_empty() {
        flat_map_tables(&multi_tables, "fourthNormalForm")
    } else {
        vec![]
    };

    let mvds: Vec<Value> = if let Some(arr) = results.get("multivaluedDependencies").and_then(Value::as_array) {
        arr.clone()
    } else {
        flat_map_tables(&multi_tables, "multivaluedDependencies")
    };

    let erd_relations: Vec<Value> = if let Some(arr) = non_empty_array(results.get("relations")) {
        arr.clone()
    } else {
        // The furthest normal form the run reached: a diagram of first-normal-form tables is still a diagram.
        [&relations_bcnf, &relation_data, &relations_2nf, &relations_1nf]
            .into_iter()
            .find(|r| !r.is_empty())
            .cloned()
            .unwrap_or_default()
    };

    let erd_content = results
        .get("erdContent")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .or_else(|| results.get("erdDiagram").and_then(Value::as_str))
        .unwrap_or("")
        .to_string();

    let cardinality_analysis = results
        .get("cardinalityAnalysis")
        .filter(|v| !v.is_null())
        .cloned()
        .unwrap_or_else(|| json!({}));
    let lossless_check = results.get("losslessCheck").cloned().unwrap_or(Value::Null);
    let dependency_preservation = results.get("dependencyPreservation").cloned().unwrap_or(Value::Null);

    let output_files = results.get("outputFiles").and_then(Value::as_array);

    let fd_data: Vec<Value> = if let Some(arr) = results.get("functionalDependencies").and_then(Value::as_array) {
        arr.clone()
    } else if !multi_tables.is_empty() {
        let mut out = Vec::new();
        for t in &multi_tables {
            let table_name = t.get("tableName").cloned().unwrap_or(Value::Null);
            if let Some(fds) = t.get("functionalDependencies").and_then(Value::as_array) {
                for fd in fds {
                    if let Some(obj) = fd.as_object() {
                        let mut copy = obj.clone();
                        copy.insert("table".into(), table_name.clone());
                        out.push(Value::Object(copy));
                    } else {
                        out.push(fd.clone());
                    }
                }
            }
        }
        out
    } else if let Some(files) = output_files {
        files
            .iter()
            .find(|f| {
                f.get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|n| n.contains("functional_dependencies"))
                    && f.get("type").and_then(Value::as_str) == Some("json")
            })
            .and_then(|f| f.get("content"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    } else {
        vec![]
    };

    let key_data: Value = if results.get("candidateKeys").is_some_and(|v| !v.is_null())
        || results.get("primaryKey").is_some_and(|v| !v.is_null())
    {
        let keys: Vec<Value> = results
            .get("candidateKeys")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .map(|k| k.get("attributes").cloned().unwrap_or_else(|| k.clone()))
                    .collect()
            })
            .unwrap_or_default();
        json!({ "candidateKeys": keys, "superkeys": [] })
    } else if !multi_tables.is_empty() {
        let keys = flat_map_tables(&multi_tables, "candidateKeys");
        if !keys.is_empty() {
            let mapped: Vec<Value> = keys
                .into_iter()
                .map(|k| k.get("attributes").cloned().unwrap_or(k))
                .collect();
            json!({ "candidateKeys": mapped, "superkeys": [] })
        } else if let Some(files) = output_files {
            files
                .iter()
                .find(|f| {
                    f.get("name")
                        .and_then(Value::as_str)
                        .is_some_and(|n| n.contains("keys_analysis"))
                        && f.get("type").and_then(Value::as_str) == Some("json")
                })
                .and_then(|f| f.get("content"))
                .cloned()
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        }
    } else if let Some(files) = output_files {
        files
            .iter()
            .find(|f| {
                f.get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|n| n.contains("keys_analysis"))
                    && f.get("type").and_then(Value::as_str) == Some("json")
            })
            .and_then(|f| f.get("content"))
            .cloned()
            .unwrap_or(Value::Null)
    } else {
        Value::Null
    };

    let sql_found = output_files
        .and_then(|files| {
            files
                .iter()
                .find(|f| f.get("type").and_then(Value::as_str) == Some("sql"))
        })
        .and_then(|f| f.get("content"));
    let sql_content = text_from_file_or_fallback(sql_found, results.get("sqlStatements"));

    let report_found = output_files
        .and_then(|files| {
            files.iter().find(|f| {
                f.get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|n| n.contains("report"))
            })
        })
        .and_then(|f| f.get("content"));
    let report_content = text_from_file_or_fallback(report_found, results.get("reportMarkdown"));

    let table_rows_map: Option<HashMap<String, usize>> = if is_multi_table {
        let mut m = HashMap::new();
        for t in &multi_tables {
            if let (Some(name), Some(rc)) = (
                t.get("tableName").and_then(Value::as_str),
                t.get("rowCount").and_then(Value::as_u64),
            ) {
                m.insert(name.to_string(), rc as usize);
            }
        }
        Some(m)
    } else {
        None
    };
    let single_table_rows: Option<usize> = if !is_multi_table {
        results
            .get("stats")
            .and_then(|s| s.get("cleanedRows").or_else(|| s.get("originalRows")))
            .and_then(Value::as_u64)
            .map(|n| n as usize)
    } else {
        None
    };
    let assessed = assess_fds(&fd_data, table_rows_map.as_ref(), single_table_rows);
    let assessed_fds = assessed.get("fds").cloned().unwrap_or_else(|| json!([]));
    let fd_summary = assessed.get("summary").cloned().unwrap_or_else(|| json!({}));

    json!({
        "isMultiTable": is_multi_table,
        "multiTables": multi_tables,
        "crossTableRelationships": cross_table_relationships,
        "relationData": relation_data,
        "relations1NF": relations_1nf,
        "relations2NF": relations_2nf,
        "relationsBCNF": relations_bcnf,
        "relations4NF": relations_4nf,
        "mvds": mvds,
        "erdRelations": erd_relations,
        "erdContent": erd_content,
        "cardinalityAnalysis": cardinality_analysis,
        "losslessCheck": lossless_check,
        "dependencyPreservation": dependency_preservation,
        "fdData": assessed_fds,
        "fdSummary": fd_summary,
        "keyData": key_data,
        "sqlFile": { "content": sql_content },
        "reportFile": { "content": report_content },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_empty_and_multi_table_views() {
        let empty = extract_result_views(&Value::Null);
        assert_eq!(empty["isMultiTable"], json!(false));
        assert_eq!(empty["sqlFile"]["content"], json!(""));
        assert_eq!(empty["reportFile"]["content"], json!(""));

        let multi = json!({
            "isMultiTable": true,
            "tables": [
                {
                    "tableName": "orders",
                    "thirdNormalForm": [{ "name": "orders" }],
                    "functionalDependencies": [{ "lhs": ["id"], "rhs": ["total"] }],
                    "candidateKeys": [{ "attributes": ["id"] }]
                }
            ],
            "outputFiles": [
                { "name": "schema.sql", "type": "sql", "content": "CREATE TABLE orders (id INT);" }
            ]
        });
        let views = extract_result_views(&multi);
        assert_eq!(views["relationData"].as_array().unwrap().len(), 1);
        assert_eq!(views["fdData"][0]["table"], json!("orders"));
        assert_eq!(views["keyData"]["candidateKeys"], json!([["id"]]));
        assert_eq!(views["sqlFile"]["content"], json!("CREATE TABLE orders (id INT);"));
    }

    #[test]
    fn the_diagram_shows_the_furthest_normal_form_reached() {
        let drawn = |v: Value| extract_result_views(&v)["erdRelations"][0]["name"].clone();
        assert_eq!(
            drawn(json!({"relations": [], "relations1NF": [{"name": "one"}]})),
            json!("one")
        );
        let two = json!({"relations1NF": [{"name": "one"}], "relations2NF": [{"name": "two"}]});
        assert_eq!(drawn(two), json!("two"));
        let three = json!({"relations": [{"name": "three"}], "relations2NF": [{"name": "two"}]});
        assert_eq!(drawn(three), json!("three"));
    }

    #[test]
    fn assesses_fd_confidence_tiers_and_spurious_risks() {
        assert_eq!(confidence_tier(1.0), "high");
        assert_eq!(confidence_tier(0.95), "medium");
        assert_eq!(confidence_tier(0.80), "low");
        assert!(spurious_risk_reason(2, 0.5, Some(50))
            .unwrap()
            .contains("small table (50 rows)"));
        assert!(spurious_risk_reason(2, 0.9, Some(500)).unwrap().contains("90% unique"));
        assert!(spurious_risk_reason(3, 0.8, Some(500))
            .unwrap()
            .contains("Wide determinant"));
        assert!(spurious_risk_reason(1, 0.95, Some(50)).is_none());

        let fds = vec![
            json!({ "lhs": ["a", "b"], "rhs": "c", "confidence": 1.0, "coverage": 0.5, "table": "small_t" }),
            json!({ "lhs": ["x"], "rhs": "y", "confidence": 0.85, "coverage": 0.5, "table": "big_t" }),
        ];
        let mut rows = HashMap::new();
        rows.insert("small_t".into(), 42);
        rows.insert("big_t".into(), 500);
        let assessed = assess_fds(&fds, Some(&rows), None);
        assert_eq!(assessed["fds"][0]["confidenceTier"], json!("high"));
        assert!(assessed["fds"][0]["spuriousRiskReason"]
            .as_str()
            .unwrap()
            .contains("small table"));
        assert_eq!(assessed["fds"][1]["confidenceTier"], json!("low"));
        assert!(assessed["fds"][1]["spuriousRiskReason"].is_null());
        assert_eq!(assessed["summary"]["smallTableRowsThreshold"], json!(SMALL_TABLE_ROWS));
        assert_eq!(assessed["summary"]["smallTableFdCount"], json!(1));
        assert_eq!(assessed["summary"]["counts"]["high"], json!(1));
        assert_eq!(assessed["summary"]["counts"]["low"], json!(1));
    }
}
