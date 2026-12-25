//! Hybrid NL workflow resolver: vector math, cosine scoring, two-step async resolve
//! (`prepare_resolve` -> JS/ONNX embedding lookup -> `finalize_resolve`), and deterministic
//! bag-of-words fake embeddings for offline tests and evals.

use crate::nl::anchors::fnv1a_32_js;
use crate::nl::input_prep::prepare_input;
use crate::nl::lexical::{resolve_lexical, split_clauses, LexicalResult, NlOptions};
use crate::workflow::operations::all_operation_names;
use crate::workflow::planner::{dependency_closure, plan_for, PlanError};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct CandidateScore {
    pub operation: String,
    pub score: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct Thresholds {
    pub accept: f64,
    pub margin: f64,
    pub floor: f64,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            accept: 0.4,
            margin: 0.02,
            floor: 0.3,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct Resolution {
    pub targets: Vec<String>,
    pub excluded: Vec<String>,
    pub plan: Vec<String>,
    pub added_as_dependencies: Vec<String>,
    /// For each operation in `added_as_dependencies`, the requested target that needs it.
    pub required_by: IndexMap<String, String>,
    pub options: NlOptions,
    pub confidence: String,
    pub candidates: Vec<CandidateScore>,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, ts(optional))]
    pub message: Option<String>,
}

impl Default for Resolution {
    fn default() -> Self {
        Self {
            targets: vec![],
            excluded: vec![],
            plan: vec![],
            added_as_dependencies: vec![],
            required_by: IndexMap::new(),
            options: NlOptions::default(),
            confidence: "none".into(),
            candidates: vec![],
            source: "lexical".into(),
            message: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedResolve {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_note: Option<String>,
    pub lexical: LexicalResult,
    pub need_embeddings: bool,
    pub queries: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub early_resolution: Option<Resolution>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmbedError {
    pub unavailable: bool,
    pub message: String,
}

pub fn l2_normalize(v: &[f64]) -> Vec<f64> {
    let sum: f64 = v.iter().map(|x| x * x).sum();
    let norm = sum.sqrt();
    let denom = if norm == 0.0 { 1.0 } else { norm };
    v.iter().map(|x| x / denom).collect()
}

pub fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b.iter()).map(|(x, y)| x * y).sum()
}

/// Deterministic hashed bag-of-words vectors matching `FakeEmbeddingProvider`.
pub fn fake_embed(texts: &[String], dim: usize) -> Vec<Vec<f64>> {
    let dim = dim.max(1);
    let prefix_re = re!(r"^task:[^|]*\| query: ");
    let split_re = re!(r"[^a-z0-9]+");

    texts
        .iter()
        .map(|text| {
            let mut v = vec![0.0f64; dim];
            let lower = text.to_lowercase();
            let stripped = prefix_re.replace(&lower, "");
            for w in split_re.split(&stripped).filter(|s| !s.is_empty()) {
                let h1 = fnv1a_32_js(w) as usize;
                v[h1 % dim] += 1.0;
                if w.chars().count() > 4 {
                    let prefix4: String = w.chars().take(4).collect();
                    let h2 = fnv1a_32_js(&prefix4) as usize;
                    v[h2 % dim] += 1.0;
                }
            }
            l2_normalize(&v)
        })
        .collect()
}

/// Score per operation = best cosine similarity over that operation's anchor phrases, sorted descending.
pub fn score_operations(query: &[f64], owners: &[String], vectors: &[Vec<f64>]) -> Vec<CandidateScore> {
    let mut best: IndexMap<String, f64> = IndexMap::new();
    for (i, v) in vectors.iter().enumerate() {
        let Some(op) = owners.get(i) else {
            continue;
        };
        let s = dot(query, v);
        match best.get_mut(op) {
            Some(prev) => {
                if s > *prev {
                    *prev = s;
                }
            }
            None => {
                best.insert(op.clone(), s);
            }
        }
    }
    let mut out: Vec<CandidateScore> = best
        .into_iter()
        .map(|(operation, score)| CandidateScore { operation, score })
        .collect();
    out.sort_by(|a, b| b.score.total_cmp(&a.score));
    out
}

pub fn prepare_resolve(raw_text: Option<&str>, mode: &str) -> PreparedResolve {
    let prepared = prepare_input(raw_text);
    if prepared.text.is_empty() {
        return PreparedResolve {
            text: String::new(),
            input_note: None,
            lexical: LexicalResult {
                targets: vec![],
                excluded: vec![],
                pending: vec![],
                options: NlOptions::default(),
                confidence: "none".into(),
            },
            need_embeddings: false,
            queries: vec![],
            early_resolution: Some(Resolution {
                message: Some(r#"Type what you want to do, for example "convert to 3NF and generate SQL"."#.into()),
                ..Resolution::default()
            }),
        };
    }

    let text = prepared.text;
    let input_note = if prepared.truncated {
        Some("Only the first 400 characters of the request were used.".into())
    } else {
        None
    };

    let lexical = if mode == "embedding" {
        let lex = resolve_lexical(&text);
        LexicalResult {
            targets: vec![],
            excluded: vec![],
            pending: vec![],
            options: lex.options,
            confidence: "none".into(),
        }
    } else {
        resolve_lexical(&text)
    };

    let need_embeddings = mode != "lexical"
        && (lexical.confidence == "none" || !lexical.pending.is_empty() || lexical.confidence == "medium");

    let queries = if need_embeddings {
        if lexical.confidence == "none" || lexical.pending.is_empty() {
            let joined = split_clauses(&text).join(" ");
            if joined.is_empty() {
                vec![]
            } else {
                vec![joined]
            }
        } else {
            lexical.pending.clone()
        }
    } else {
        vec![]
    };

    PreparedResolve {
        text,
        input_note,
        lexical,
        need_embeddings,
        queries,
        early_resolution: None,
    }
}

fn valid_vectors(vs: &[Vec<f64>], expected_len: usize) -> bool {
    vs.len() == expected_len && vs.iter().all(|v| !v.is_empty() && v.iter().all(|x| x.is_finite()))
}

pub fn finalize_resolve(
    prep: PreparedResolve,
    query_vectors: Option<Vec<Vec<f64>>>,
    anchor_owners: Option<Vec<String>>,
    anchor_vectors: Option<Vec<Vec<f64>>>,
    embed_error: Option<EmbedError>,
    thresholds: Thresholds,
) -> Resolution {
    if let Some(early) = prep.early_resolution {
        return early;
    }

    let mut targets = prep.lexical.targets.clone();
    let excluded = prep.lexical.excluded.clone();
    let mut candidates: Vec<CandidateScore> = Vec::new();
    let mut source = "lexical".to_string();
    let mut confidence = prep.lexical.confidence.clone();
    let mut note: Option<String> = None;

    if prep.need_embeddings {
        if let Some(err) = embed_error {
            if !err.unavailable {
                note = Some(format!(
                    "Embedding lookup failed ({}); using keywords only.",
                    err.message
                ));
            } else if prep.lexical.confidence == "none" {
                note = Some("Embeddings are offline; only keyword matching is available.".into());
            }
        } else {
            let owners = anchor_owners.unwrap_or_default();
            let a_vecs = anchor_vectors.unwrap_or_default();
            let q_vecs = query_vectors.unwrap_or_default();
            let expected_dim = a_vecs.first().map(|v| v.len()).unwrap_or(0);
            let q_dim = q_vecs.first().map(|v| v.len()).unwrap_or(0);

            if !valid_vectors(&q_vecs, prep.queries.len()) || expected_dim == 0 || q_dim != expected_dim {
                if prep.lexical.confidence == "none" {
                    note = Some("Embeddings are offline; only keyword matching is available.".into());
                }
            } else {
                let mut accepted = 0usize;
                let mut saw_low = false;
                for v in &q_vecs {
                    let ranked = score_operations(v, &owners, &a_vecs);
                    candidates = ranked.iter().take(3).cloned().collect();
                    let Some(first) = ranked.first() else {
                        continue;
                    };
                    if first.score < thresholds.floor {
                        continue;
                    }
                    let second_score = ranked.get(1).map(|c| c.score).unwrap_or(0.0);
                    let margin = first.score - second_score;
                    if first.score >= thresholds.accept && margin >= thresholds.margin {
                        if !targets.contains(&first.operation) && !excluded.contains(&first.operation) {
                            targets.push(first.operation.clone());
                        }
                        accepted += 1;
                    } else {
                        saw_low = true;
                    }
                }
                if accepted > 0 {
                    source = if !prep.lexical.targets.is_empty() {
                        "mixed".into()
                    } else {
                        "embedding".into()
                    };
                    if confidence == "none" || confidence == "high" {
                        confidence = "medium".into();
                    }
                } else if prep.lexical.targets.is_empty() {
                    confidence = if saw_low { "low".into() } else { "none".into() };
                }
            }
        }
    }

    let combined_note = match (note, prep.input_note) {
        (Some(a), Some(b)) => Some(format!("{a} {b}")),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };

    let base = Resolution {
        targets: vec![],
        excluded: excluded.clone(),
        plan: vec![],
        added_as_dependencies: vec![],
        required_by: IndexMap::new(),
        options: prep.lexical.options,
        confidence: confidence.clone(),
        candidates: candidates.clone(),
        source,
        message: None,
    };

    let both: Vec<String> = targets.iter().filter(|t| excluded.contains(t)).cloned().collect();
    if !both.is_empty() {
        return Resolution {
            targets,
            confidence: "low".into(),
            message: Some(format!("You both asked for and asked to skip: {}.", both.join(", "))),
            ..base
        };
    }

    let all_ops = all_operation_names();
    if targets.is_empty() {
        let msg = combined_note.unwrap_or_else(|| {
            if !candidates.is_empty() && confidence == "low" {
                "I am not sure what you mean. Did you mean one of these?".into()
            } else {
                format!(
                    "I couldn't match that to an operation. Available: {}.",
                    all_ops.join(", ")
                )
            }
        });
        return Resolution {
            confidence: if confidence == "low" {
                "low".into()
            } else {
                "none".into()
            },
            message: Some(msg),
            ..base
        };
    }

    let exclude_set: HashSet<String> = excluded.iter().cloned().collect();
    match plan_for(&targets, &exclude_set) {
        Ok(planned) => {
            let unique_count: HashSet<&String> = planned.plan.iter().collect();
            if planned.plan.iter().any(|p| !all_ops.contains(p)) || unique_count.len() != planned.plan.len() {
                return Resolution {
                    targets: vec![],
                    confidence: "none".into(),
                    message: Some("I could not build a valid pipeline from that request.".into()),
                    ..base
                };
            }
            let required_by = planned
                .added_as_dependencies
                .iter()
                .filter_map(|dep| {
                    targets
                        .iter()
                        .find(|t| dependency_closure(std::slice::from_ref(*t)).is_ok_and(|c| c.contains(dep.as_str())))
                        // Added for the diagram alone (see `plan_for`).
                        .or_else(|| targets.iter().find(|t| *t == "ERD Generator"))
                        .map(|t| (dep.clone(), t.clone()))
                })
                .collect();
            Resolution {
                targets,
                plan: planned.plan,
                added_as_dependencies: planned.added_as_dependencies,
                required_by,
                message: combined_note,
                ..base
            }
        }
        Err(PlanError::Conflict(conflict)) => {
            let why: Vec<String> = conflict
                .excluded
                .iter()
                .map(|x| {
                    let users = conflict
                        .needed_by
                        .get(x)
                        .filter(|v| !v.is_empty())
                        .unwrap_or(&conflict.targets);
                    format!("{} needs {x}, which you asked to skip", users.join(" and "))
                })
                .collect();
            Resolution {
                targets,
                confidence: "low".into(),
                message: Some(format!("{}.", why.join("; "))),
                ..base
            }
        }
        Err(PlanError::Unknown(msg)) => Resolution {
            targets: vec![],
            confidence: "none".into(),
            message: Some(msg),
            ..base
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexical_resolve_builds_valid_plan() {
        let prep = prepare_resolve(Some("normalize to 3nf and generate postgres sql"), "lexical");
        let res = finalize_resolve(prep, None, None, None, None, Thresholds::default());
        assert_eq!(res.confidence, "high");
        assert!(res.plan.contains(&"3NF".to_string()));
        assert!(res.plan.contains(&"SQL Generator".to_string()));
        assert_eq!(res.options.dialect.as_deref(), Some("postgresql"));
    }

    #[test]
    fn conflict_reports_required_excluded_step() {
        let prep = prepare_resolve(Some("generate sql without 2nf"), "lexical");
        let res = finalize_resolve(prep, None, None, None, None, Thresholds::default());
        assert_eq!(res.confidence, "low");
        assert!(res.plan.is_empty());
        assert!(res.message.unwrap_or_default().contains("needs 2NF"));
    }
}
