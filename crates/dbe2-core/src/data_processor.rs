//! Data cleaning, atomicity (multi-valued column) detection and type profiling.

use crate::data_utils::{clean_value, infer_data_type};
use crate::js;
use crate::table::{Cell, Table};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// Remove empty rows and clean every value in place when the table has a uniform column layout
/// (avoiding a full duplicate table allocation on multi-million-row inputs), falling back to [`clean`]
/// for heterogeneous JSON rows.
pub fn clean_in_place(data: &mut Table) {
    if data.is_empty() {
        return;
    }
    let all_cols: Vec<String> = data.columns_raw().to_vec();
    let ordered: Vec<usize> = crate::table::js_key_order(&all_cols);
    let trimmed: Vec<String> = all_cols.iter().map(|c| js::trim(c).to_string()).collect();
    // Fast in-place path: every column name is already trimmed, non-empty, unique, in JS key order,
    // and every row has the full width without Absent cells.
    let unique_trimmed: std::collections::HashSet<&str> = trimmed.iter().map(|s| s.as_str()).collect();
    let uniform_headers = ordered.iter().enumerate().all(|(i, &c)| i == c)
        && trimmed.iter().zip(&all_cols).all(|(t, a)| !t.is_empty() && t == a)
        && unique_trimmed.len() == all_cols.len();
    let uniform_rows = uniform_headers
        && data
            .rows
            .iter()
            .all(|row| row.len() == all_cols.len() && row.iter().all(|c| !matches!(c, Cell::Absent)));
    if !uniform_rows {
        let cleaned = clean(data);
        *data = cleaned;
        return;
    }
    data.rows.retain_mut(|row| {
        let mut any_non_empty = false;
        for cell in row.iter_mut() {
            let cleaned = clean_value(cell);
            let unchanged = matches!(cell, Cell::Str(s) if s.as_str() == cleaned.as_str());
            if !unchanged {
                *cell = Cell::str(cleaned);
            }
            if let Cell::Str(s) = cell {
                if !s.is_empty() {
                    any_non_empty = true;
                }
            }
        }
        any_non_empty
    });
}

/// Remove empty rows and clean every value (`DataProcessor.clean`).
pub fn clean(data: &Table) -> Table {
    let mut out = Table::new();
    // Rows that have every column (the usual case) share one key order and one output layout.
    let all_cols: Vec<String> = data.columns_raw().to_vec();
    let ordered: Vec<usize> = crate::table::js_key_order(&all_cols);
    let full_layout: Vec<(usize, String)> = ordered
        .iter()
        .map(|&c| (c, js::trim(&all_cols[c]).to_string()))
        .collect();
    let mut full_targets: Option<Vec<Option<usize>>> = None;
    for r in 0..data.len() {
        let row = &data.rows[r];
        let complete = row.iter().all(|c| !matches!(c, Cell::Absent));
        let layout: std::borrow::Cow<'_, [(usize, String)]> = if complete {
            std::borrow::Cow::Borrowed(&full_layout)
        } else {
            let keys = data.keys_of(r);
            std::borrow::Cow::Owned(
                keys.iter()
                    .map(|k| (data.col(k).unwrap_or(0), js::trim(k).to_string()))
                    .collect(),
            )
        };
        let values: Vec<String> = layout.iter().map(|(c, _)| clean_value(&row[*c])).collect();
        if values.iter().all(|v| v.is_empty()) || layout.iter().all(|(_, k)| k.is_empty()) {
            continue;
        }
        if layout
            .iter()
            .zip(&values)
            .filter(|((_, k), _)| !k.is_empty())
            .all(|(_, v)| v.is_empty())
        {
            continue;
        }
        // Later duplicates of a trimmed key overwrite earlier ones (object assignment order).
        let targets: Vec<Option<usize>> = if complete && full_targets.is_some() {
            full_targets.clone().unwrap_or_default()
        } else {
            let t: Vec<Option<usize>> = layout
                .iter()
                .map(|(_, k)| {
                    if k.is_empty() {
                        None
                    } else {
                        Some(out.col_index_or_add(k))
                    }
                })
                .collect();
            if complete {
                full_targets = Some(t.clone());
            }
            t
        };
        let mut cells = vec![Cell::Absent; out.columns_raw().len()];
        for (t, v) in targets.iter().zip(values) {
            if let Some(i) = t {
                cells[*i] = Cell::str(v);
            }
        }
        out.push_row(cells);
    }
    out
}

/// Lists that name the levels of one place, from small to large: `12 High St, Leeds, England, UK`.
fn is_hierarchy(lists: &[Vec<String>]) -> bool {
    let first: HashSet<&String> = lists.iter().map(|l| &l[0]).collect();
    let last: HashSet<&String> = lists.iter().map(|l| &l[l.len() - 1]).collect();
    lists.len() >= 20 && last.len() * 4 <= first.len() && last.intersection(&first).count() * 5 < last.len().max(5)
}

/// Lists whose items recur all over the column, like languages or genres.
fn shares_vocabulary(lists: &[Vec<String>], singles: &HashMap<String, usize>) -> bool {
    let mut seen: HashMap<&str, usize> = singles.iter().map(|(v, n)| (v.as_str(), *n)).collect();
    for item in lists.iter().flatten() {
        *seen.entry(item).or_default() += 1;
    }
    let (mut recurring, mut alone, mut all) = (0, 0, 0);
    for item in lists.iter().flatten() {
        all += 1;
        recurring += usize::from(seen[item.as_str()] >= 5);
        // `Austin, TX` recurs too, but no cell says just `TX`.
        alone += usize::from(singles.contains_key(item));
    }
    lists.len() >= 20 && recurring * 5 >= all * 4 && alone * 5 >= all
}

/// Split `text` into list items if it looks like a list, else `None`.
pub fn list_tokens(text: &str) -> Option<Vec<String>> {
    if re!(r"^\[.*\]$").is_match(text) {
        if let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(text) {
            return Some(items.iter().map(crate::table::json_to_js_string).collect());
        }
    }
    // An array as databases print it: {"Ann Lee","Bo Chen"}.
    if text.starts_with("{\"") && text.ends_with("\"}") {
        let array = format!("[{}]", &text[1..text.len() - 1]);
        if let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(&array) {
            return Some(items.iter().map(crate::table::json_to_js_string).collect());
        }
    }
    // `379,998` is a number, and `14 user,33 critic` are two measurements.
    if re!(r"^[^0-9]?[0-9]{1,3}(,[0-9]{3})+(\.[0-9]+)?$|^[0-9]+ [a-z]+(, ?[0-9]+ [a-z]+)+$").is_match(text) {
        return None;
    }
    for d in [";", "|", ",", " / "] {
        if !text.contains(d) {
            continue;
        }
        // `;Guatemala; Antigua`: an empty first level, so the parts are levels of one path.
        if matches!(d, ";" | "|") && text.starts_with(d) && !text.ends_with(d) {
            return None;
        }
        let tokens: Vec<String> = text
            .split(d)
            .map(|t| js::trim(t).to_string())
            .filter(|t| !t.is_empty())
            .collect();
        // `11,5 cm` and `109 cm, 1200 [Haga]` are measurements.
        let measure = |t: &String| {
            re!(r"^[0-9][0-9.]*(\s*([x×]|mm|cm|dm|m|km|in|ft|g|kg|lb|oz|ml|l|[0-9.]+|\[.*\]))*$").is_match(t)
        };
        if d == "," && tokens.iter().all(measure) && text.contains(char::is_alphabetic) {
            return None;
        }
        // Commas without a space after them are not prose, so the items may be longer.
        let words = if d == "," && !text.contains(", ") { 5 } else { 3 };
        if tokens.len() >= 2 && tokens.iter().all(|t| re!(r"\s+").split(t).count() <= words) {
            return Some(tokens);
        }
    }
    None
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Violation {
    pub row: usize,
    pub value: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AtomicityResult {
    pub atomicity: IndexMap<String, bool>,
    pub violations: IndexMap<String, Vec<Violation>>,
}

fn free_text_column(name: &str) -> bool {
    re!(r"(?i)(^|[_\s-])(name|address|street|city|location|place|locality|origin|site|venue|desc|description|comment|note|notes|title|text|remark|remarks|phone|email|url|summary|bio)($|[_\s-])")
        .is_match(name)
}

/// A column for one person or organization, where a comma is part of the name: `Dahlgren de Jordan, Barbro`.
fn one_party(name: &str) -> bool {
    re!(r"(?i)(^|[_\s-])(donor|seller|buyer|collector|owner|author|artist|creator|maker|painter|curator|editor|publisher|supplier|vendor|manufacturer|customer|client|person|contact|manager|employee|teacher|instructor|director|purchaser|sender|recipient)$")
        .is_match(name)
}

pub fn check_atomicity(data: &Table) -> AtomicityResult {
    let mut res = AtomicityResult::default();
    if data.is_empty() {
        return res;
    }
    for attr in data.keys() {
        let mut list_like = Vec::new();
        let mut non_empty = 0usize;
        let mut token_words = 0usize;
        let mut token_count = 0usize;
        let mut tight = 0usize;
        let mut lists = Vec::new();
        let mut singles: HashMap<String, usize> = HashMap::new();
        let col = data.col(&attr);
        for r in 0..data.len() {
            let v = data.get_idx(r, col);
            if v.is_nullish() {
                continue;
            }
            let text = js::trim(&v.js_string()).to_string();
            if text.is_empty() {
                continue;
            }
            non_empty += 1;
            if let Some(tokens) = list_tokens(&text) {
                list_like.push(Violation {
                    row: r + 1,
                    value: js::substring16(&text, 100),
                });
                for t in &tokens {
                    token_count += 1;
                    token_words += re!(r"\s+").split(t).count();
                }
                tight += usize::from(text.contains(',') && !text.contains(", ") || text.starts_with('{'));
                lists.push(tokens);
            } else {
                *singles.entry(text).or_default() += 1;
            }
        }
        let share = if non_empty > 0 {
            list_like.len() as f64 / non_empty as f64
        } else {
            0.0
        };
        let avg_words = if token_count > 0 {
            token_words as f64 / token_count as f64
        } else {
            0.0
        };
        let prose = avg_words > 2.0 && tight * 20 < lists.len() * 19;
        let alone = lists.iter().flatten().any(|item| singles.contains_key(item));
        // Semicolons hardly occur inside a value, so a few cells are enough.
        let marked = list_like.iter().filter(|v| v.value.contains([';', '|'])).count();
        let party = one_party(&attr) && marked == 0 && tight == 0 && !alone;
        let free_text = free_text_column(&attr) || prose || party || is_hierarchy(&lists);
        let enough = share >= 0.3
            || (share >= 0.05 && shares_vocabulary(&lists, &singles))
            || (share >= 0.1 && marked >= 2 && marked == lists.len() && alone);
        let atomic = !enough || free_text;
        res.atomicity.insert(attr.clone(), atomic);
        if !atomic {
            list_like.truncate(5);
            res.violations.insert(attr, list_like);
        }
    }
    res
}

pub fn profile_data_types(data: &Table) -> IndexMap<String, String> {
    let mut types = IndexMap::new();
    if data.is_empty() {
        return types;
    }
    for attr in data.keys() {
        let vals: Vec<&Cell> = data
            .column(&attr)
            .into_iter()
            .filter(|v| !v.is_nullish() && !js::trim(&v.js_string()).is_empty())
            .collect();
        types.insert(attr, infer_data_type(&vals));
    }
    types
}

/// Evenly spaced sample of at most `target` rows (`getProgressiveSample`).
pub fn progressive_sample(data: &Table, target: usize) -> Table {
    if data.len() <= target {
        return data.clone();
    }
    let step = data.len() / target;
    let mut idx = Vec::new();
    let mut i = 0;
    while i < data.len() && idx.len() < target {
        idx.push(i);
        i += step;
    }
    data.select_rows(&idx)
}

#[cfg(test)]
mod list_tests {
    use super::*;

    fn atomic(name: &str, cells: impl Iterator<Item = String>) -> bool {
        let mut t = Table::with_columns(&[name]);
        cells.for_each(|c| t.push_row(vec![Cell::str(c)]));
        check_atomicity(&t).atomicity[name]
    }

    #[test]
    fn lists_are_told_from_numbers_and_addresses() {
        assert!(atomic("votes", (0..60).map(|i| format!("{},{:03}", 1 + i, i * 7))));
        assert!(atomic("reviews", (0..60).map(|i| format!("{i} user,{} critic", i + 1))));
        assert!(atomic(
            "filming_places",
            (0..60).map(|i| format!("{i} High St, Leeds, {}", ["UK", "USA"][i % 2]))
        ));
        assert!(!atomic(
            "cast",
            (0..60).map(|i| format!("Ann B. Lee{i},Bo Chen,Cy{i} de la Cruz"))
        ));
        assert!(!atomic(
            "authors",
            (0..60).map(|i| format!("{{\"A. Lee{i}\",\"B. Chen{i}\"}}"))
        ));
        assert!(atomic("Width", (0..9).map(|i| format!("{i}1,5 cm, 1{i}00 [Haga]"))));
        assert!(atomic("Collector", (0..9).map(|i| format!("Jordan{i}, Barbro"))));
        assert!(atomic("Place 2", (0..9).map(|i| format!("Oaxaca{i}, Mexico"))));
        assert!(atomic("culture", (0..9).map(|i| format!(";Guatemala; Antigua{i}"))));
        assert!(!atomic("skills", (0..3).map(|i| format!("Java{i}, Python"))));
        assert!(!atomic("contacts", (0..3).map(|i| format!("555-123{i}, 555-987{i}"))));
        let medium =
            |i: usize| ["hout ; veren", "hout", "klei", "hout ; riet", "klei", "klei", "wol"][i % 7].to_string();
        assert!(!atomic("Medium", (0..14).map(medium)));
        // One film in six has several languages, all of which other films have alone.
        let language = |i: usize| match i % 6 {
            0 => "English,French".to_string(),
            n => ["English", "French", "Hindi"][n % 3].to_string(),
        };
        assert!(!atomic("language", (0..180).map(language)));
    }
}
