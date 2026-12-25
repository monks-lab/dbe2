//! Pipeline DAG planner (dependency closure, conflict detection, prerequisite expansion,
//! extension checks) and mobile pipeline goal/toggle helpers.

use crate::workflow::operations::{get_operation, is_normalization_node, mobile_goals, MobileGoal};
use indexmap::{IndexMap, IndexSet};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct PlanResult {
    pub plan: Vec<String>,
    pub added_as_dependencies: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct PlanConflict {
    pub excluded: Vec<String>,
    pub targets: Vec<String>,
    pub needed_by: IndexMap<String, Vec<String>>,
    pub message: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct PrerequisitesResult {
    pub add: Vec<String>,
    pub prerequisites: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
#[cfg_attr(test, ts(rename_all = "camelCase"))]
#[serde(rename_all = "camelCase")]
pub struct ToggleResult {
    pub steps: Vec<String>,
    pub also_changed: Vec<String>,
}

pub fn dependency_closure(targets: &[String]) -> Result<IndexSet<String>, String> {
    let mut seen: IndexSet<String> = IndexSet::new();
    fn visit(name: &str, seen: &mut IndexSet<String>) -> Result<(), String> {
        if seen.contains(name) {
            return Ok(());
        }
        let op = get_operation(name).ok_or_else(|| format!("Unknown operation: {name}"))?;
        seen.insert(name.to_string());
        for dep in op.dependencies {
            visit(dep, seen)?;
        }
        Ok(())
    }
    for t in targets {
        visit(t, &mut seen)?;
    }
    Ok(seen)
}

#[derive(Clone, Debug)]
pub enum PlanError {
    Conflict(Box<PlanConflict>),
    Unknown(String),
}

/// The normal form a diagram gets when none was asked for: "draw an ER diagram" means tables and their links, not one
/// box with every column. Someone who names a normal form, or key discovery, gets a diagram of just that.
fn unasked_normal_form(targets: &[String], exclude: &HashSet<String>) -> Option<String> {
    let has = |f: &dyn Fn(&str) -> bool| targets.iter().any(|t| f(t));
    (has(&|t| t == "ERD Generator")
        && !has(&|t| t == "Key Discovery" || is_normalization_node(t))
        && !exclude.contains("3NF")
        && !exclude.contains("2NF"))
    .then(|| "3NF".to_string())
}

pub fn plan_for(targets: &[String], exclude: &HashSet<String>) -> Result<PlanResult, PlanError> {
    let mut wanted = targets.to_vec();
    wanted.extend(unasked_normal_form(targets, exclude));
    let closure = dependency_closure(&wanted).map_err(PlanError::Unknown)?;
    let conflicts: Vec<String> = closure
        .iter()
        .filter(|n| exclude.contains(n.as_str()))
        .cloned()
        .collect();
    if !conflicts.is_empty() {
        let mut needed_by: IndexMap<String, Vec<String>> = IndexMap::new();
        for c in &conflicts {
            let mut users = Vec::new();
            for t in targets {
                if t != c {
                    if let Ok(t_closure) = dependency_closure(std::slice::from_ref(t)) {
                        if t_closure.contains(c.as_str()) {
                            users.push(t.clone());
                        }
                    }
                }
            }
            needed_by.insert(c.clone(), users);
        }
        let message = format!("Excluded operation(s) are required: {}", conflicts.join(", "));
        return Err(PlanError::Conflict(Box::new(PlanConflict {
            excluded: conflicts,
            targets: targets.to_vec(),
            needed_by,
            message,
        })));
    }
    let mut plan: Vec<String> = closure.into_iter().collect();
    plan.sort_by_key(|op| get_operation(op).map(|d| d.order).unwrap_or(u32::MAX));
    let added_as_dependencies = plan.iter().filter(|n| !targets.contains(n)).cloned().collect();
    Ok(PlanResult {
        plan,
        added_as_dependencies,
    })
}

pub fn prerequisites_to_add(label: &str, placed: &[String]) -> Result<PrerequisitesResult, String> {
    // A normal form that is already there is the one the user chose.
    let chosen = placed
        .iter()
        .filter(|p| is_normalization_node(p) && p.as_str() != "1NF");
    let targets: Vec<String> = std::iter::once(label.to_string()).chain(chosen.cloned()).collect();
    let result = plan_for(&targets, &HashSet::new()).map_err(|e| match e {
        PlanError::Conflict(c) => c.message,
        PlanError::Unknown(msg) => msg,
    })?;
    let add: Vec<String> = result.plan.into_iter().filter(|p| !placed.contains(p)).collect();
    let prerequisites: Vec<String> = add.iter().filter(|p| p.as_str() != label).cloned().collect();
    Ok(PrerequisitesResult { add, prerequisites })
}

pub fn dependencies_met(label: &str, placed: &[String]) -> bool {
    get_operation(label)
        .map(|op| op.dependencies.iter().all(|d| placed.iter().any(|p| p == d)))
        .unwrap_or(true)
}

/// Operations still missing from the canvas, if `plan` can simply be appended after `placed`.
pub fn extension_for(placed: &[String], plan: &[String]) -> Option<Vec<String>> {
    if !placed.iter().all(|p| plan.contains(p)) {
        return None;
    }
    let last_order = placed
        .iter()
        .filter_map(|p| get_operation(p).map(|o| o.order))
        .max()
        .unwrap_or(0);
    let missing: Vec<String> = plan.iter().filter(|p| !placed.contains(p)).cloned().collect();
    if missing
        .iter()
        .all(|m| get_operation(m).map(|o| o.order > last_order).unwrap_or(false))
    {
        Some(missing)
    } else {
        None
    }
}

pub fn ordered_ops(ops: &[String]) -> Vec<String> {
    let mut set: IndexSet<String> = IndexSet::new();
    for o in ops {
        if get_operation(o).is_some() {
            set.insert(o.clone());
        }
    }
    let mut out: Vec<String> = set.into_iter().collect();
    out.sort_by_key(|o| get_operation(o).map(|d| d.order).unwrap_or(u32::MAX));
    out
}

pub fn plan_for_goal(goal: &MobileGoal) -> Vec<String> {
    plan_for(&goal.targets, &HashSet::new())
        .map(|r| r.plan)
        .unwrap_or_default()
}

pub fn goal_of(steps: &[String]) -> Option<MobileGoal> {
    let key = ordered_ops(steps).join("|");
    mobile_goals().into_iter().find(|g| plan_for_goal(g).join("|") == key)
}

pub fn toggle_step(steps: &[String], op: &str) -> ToggleResult {
    let current: IndexSet<String> = steps.iter().cloned().collect();
    if current.contains(op) {
        let removed: Vec<String> = current
            .iter()
            .filter(|s| {
                s.as_str() == op
                    || dependency_closure(std::slice::from_ref(*s))
                        .map(|c| c.contains(op))
                        .unwrap_or(false)
            })
            .cloned()
            .collect();
        let remaining: Vec<String> = current.iter().filter(|s| !removed.contains(s)).cloned().collect();
        let also: Vec<String> = removed.into_iter().filter(|s| s != op).collect();
        ToggleResult {
            steps: ordered_ops(&remaining),
            also_changed: ordered_ops(&also),
        }
    } else {
        let closure = dependency_closure(&[op.to_string()]).unwrap_or_default();
        let added: Vec<String> = closure.into_iter().filter(|s| !current.contains(s)).collect();
        let mut combined: Vec<String> = current.into_iter().collect();
        combined.extend(added.iter().cloned());
        let also: Vec<String> = added.into_iter().filter(|s| s != op).collect();
        ToggleResult {
            steps: ordered_ops(&combined),
            also_changed: ordered_ops(&also),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(targets: &[&str], exclude: &[&str]) -> Vec<String> {
        let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        plan_for(&list(targets), &list(exclude).into_iter().collect())
            .unwrap()
            .plan
    }

    #[test]
    fn a_diagram_is_drawn_from_normalized_tables_unless_asked_otherwise() {
        let has = |p: &[String], op: &str| p.iter().any(|x| x == op);
        assert!(has(&plan(&["ERD Generator"], &[]), "3NF"));
        assert!(!has(&plan(&["ERD Generator", "2NF"], &[]), "3NF"));
        assert!(!has(&plan(&["ERD Generator", "Key Discovery"], &[]), "2NF"));
        assert!(!has(&plan(&["ERD Generator"], &["3NF"]), "3NF"));
        let placed = plan(&["2NF"], &[]);
        let add = prerequisites_to_add("ERD Generator", &placed).unwrap().add;
        assert_eq!(add, ["Key Discovery", "ERD Generator"]);
    }
}
