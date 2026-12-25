//! Functional-dependency mining by partition refinement (TANE-style lattice search),
//! plus sampled mining with full-data validation (HyFD-style).

use crate::js;
use crate::table::{Cell, Table};
use crate::types::Fd;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NullSemantics {
    #[default]
    Equal,
    Distinct,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MinedFd {
    pub lhs: Vec<String>,
    pub rhs: String,
    pub confidence: f64,
    pub coverage: f64,
    pub violations: f64,
    pub unique_groups: f64,
}

impl MinedFd {
    pub fn to_fd(&self) -> Fd {
        Fd::new(
            self.lhs.clone(),
            self.rhs.clone(),
            self.confidence,
            self.coverage,
            self.violations,
            self.unique_groups,
        )
    }
}

/// Whether a set of columns is unique on the full data.
pub type KeyCheck<'a> = dyn Fn(&[String]) -> bool + Sync + 'a;

/// Evaluate candidate RHS columns for a determinant that happened to be unique in the sample
/// (but is not a superkey on the full data), returning `(rhs_index, confidence, violations, unique_groups, coverage)`
/// for every RHS meeting `min_confidence`.
pub type FullEvalFn<'a> = dyn Fn(&[usize], &[usize], f64) -> Vec<(usize, f64, f64, f64, f64)> + Sync + 'a;

#[derive(Clone, Default)]
pub struct MineOptions<'a> {
    pub max_lhs_size: Option<usize>,
    pub min_confidence: Option<f64>,
    pub null_semantics: NullSemantics,
    pub near_key_ratio: Option<f64>,
    pub complete_determinants_only: bool,
    pub near_key_min_rows: Option<usize>,
    pub min_rows_for_non_key_determinants: Option<usize>,
    pub aborted: Option<&'a dyn Fn() -> bool>,
    pub time_budget_ms: Option<f64>,
    /// Deterministic cap on candidate LHS->RHS combinations evaluated (avoids wall-clock jitter).
    pub max_combinations: Option<u64>,
    pub sample_size: Option<usize>,
    pub max_rounds: Option<usize>,
    pub seed: Option<u32>,
    /// Distinct-value ratio of each column on the full data, when `mine` runs on a sample. A column that
    /// looks nearly unique in a sample (e.g. an order id with three lines per order) may not be.
    pub full_distinct_ratio: Option<std::sync::Arc<HashMap<String, f64>>>,
    /// When `mine` runs on a sample: whether a set of columns is unique on the full data.
    pub full_key_check: Option<&'a KeyCheck<'a>>,
    /// When `mine` runs on a sample and a determinant is unique in the sample but not on the full data:
    /// checks the candidate RHS columns directly against the full encoded data so valid FDs are never missed.
    pub full_eval: Option<&'a FullEvalFn<'a>>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SamplingInfo {
    pub sampled: bool,
    pub total_rows: usize,
    pub sample_size: usize,
    pub rounds: usize,
    pub rows_added: usize,
    pub refuted: usize,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MineResult {
    pub fds: Vec<MinedFd>,
    pub duration_ms: f64,
    pub combinations_evaluated: u64,
    pub exact_count: usize,
    pub truncated: bool,
    pub level_reached: usize,
    pub partition_cache: Option<CacheStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sampling: Option<SamplingInfo>,
}

fn cell_key(c: &Cell) -> std::borrow::Cow<'_, str> {
    match c {
        Cell::Num(n) => std::borrow::Cow::Owned(js::num_to_string(*n)),
        Cell::Str(s) => std::borrow::Cow::Borrowed(&**s),
        other => std::borrow::Cow::Owned(other.json_key()),
    }
}

/// Integer-encode columns. Returns codes per column and the dictionary size per column.
fn encode_columns(data: &Table, attributes: &[String], ns: NullSemantics) -> Vec<(Vec<u32>, usize)> {
    crate::par_map(attributes, |attr| {
        let col = data.col(attr);
        let mut codes = Vec::with_capacity(data.len());
        let mut dict: HashMap<std::borrow::Cow<'_, str>, u32> = HashMap::new();
        let mut next: u32 = 0;
        let mut null_code: Option<u32> = None;
        for r in 0..data.len() {
            let raw = data.get_idx(r, col);
            if raw.is_missing() {
                let c = match ns {
                    NullSemantics::Distinct => {
                        next += 1;
                        next - 1
                    }
                    NullSemantics::Equal => *null_code.get_or_insert_with(|| {
                        next += 1;
                        next - 1
                    }),
                };
                codes.push(c);
                continue;
            }
            let code = *dict.entry(cell_key(raw)).or_insert_with(|| {
                next += 1;
                next - 1
            });
            codes.push(code);
        }
        (codes, next as usize)
    })
}

#[derive(Clone, Default)]
struct Partition {
    groups: Vec<Vec<u32>>,
    class_count: usize,
}

fn partition_of_column(codes: &[u32], dict: usize, rows: usize) -> Partition {
    let mut by_code: Vec<Vec<u32>> = vec![Vec::new(); dict];
    for (r, &c) in codes.iter().enumerate() {
        by_code[c as usize].push(r as u32);
    }
    let mut covered = 0;
    let groups: Vec<Vec<u32>> = by_code
        .into_iter()
        .filter(|g| g.len() >= 2)
        .inspect(|g| covered += g.len())
        .collect();
    Partition {
        class_count: groups.len() + rows - covered,
        groups,
    }
}

/// `p` split further by the column `codes`.
fn refine(p: &Partition, codes: &[u32], dict: usize, rows: usize) -> Partition {
    thread_local! {
        /// Where each code of the current group goes (`MAX`: not seen in it), and the rows gathered there.
        static SCRATCH: std::cell::RefCell<(Vec<u32>, Vec<Vec<u32>>)> = const { std::cell::RefCell::new((Vec::new(), Vec::new())) };
    }
    SCRATCH.with_borrow_mut(|(slot, buckets)| {
        if slot.len() < dict {
            slot.resize(dict, u32::MAX);
        }
        let mut groups = Vec::new();
        let mut covered = 0usize;
        for group in &p.groups {
            let mut used = 0usize;
            for &r in group {
                let s = &mut slot[codes[r as usize] as usize];
                if *s == u32::MAX {
                    *s = used as u32;
                    if buckets.len() <= used {
                        buckets.push(Vec::new());
                    }
                    buckets[used].clear();
                    used += 1;
                }
                buckets[*s as usize].push(r);
            }
            for &r in group {
                slot[codes[r as usize] as usize] = u32::MAX;
            }
            for b in buckets[..used].iter().filter(|b| b.len() >= 2) {
                covered += b.len();
                groups.push(b.clone());
            }
        }
        let class_count = groups.len() + rows - covered;
        Partition { groups, class_count }
    })
}

/// Rows that must change for the column `codes` to follow from the partition's columns: in each group, all rows but
/// those with its most frequent value (0: the dependency holds). None as soon as the confidence is below `min_conf`,
/// which for an unrelated column takes a fraction of the rows.
fn split_rows(p: &Partition, codes: &[u32], dict: usize, rows: usize, min_conf: f64) -> Option<usize> {
    thread_local! {
        /// Occurrences of each code in the current group; all zero between groups.
        static SEEN: std::cell::RefCell<Vec<u32>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    SEEN.with_borrow_mut(|seen| {
        if seen.len() < dict {
            seen.resize(dict, 0);
        }
        let mut split = 0usize;
        for group in &p.groups {
            let first = codes[group[0] as usize];
            if group.iter().all(|&r| codes[r as usize] == first) {
                continue;
            }
            let mut largest = 0;
            for &r in group {
                let n = &mut seen[codes[r as usize] as usize];
                *n += 1;
                largest = largest.max(*n);
            }
            for &r in group {
                seen[codes[r as usize] as usize] = 0;
            }
            split += group.len() - largest as usize;
            if min_conf >= 1.0 || 1.0 - split as f64 / (rows as f64) < min_conf {
                return None;
            }
        }
        Some(split)
    })
}

/// Below this many cells to read, handing the work to other cores costs more than it saves.
const PARALLEL_CELLS: usize = 100_000;
const PARALLEL_ROWS: usize = 2_000;
/// Combinations computed ahead together; some turn out not to be needed.
const AHEAD: usize = 32;

/// Ascending index combinations of size `size` out of `n`.
fn combinations(n: usize, size: usize) -> Vec<Vec<usize>> {
    let mut out = Vec::new();
    if size == 0 || size > n {
        return out;
    }
    let mut idx: Vec<usize> = (0..size).collect();
    loop {
        out.push(idx.clone());
        let mut i = size as isize - 1;
        while i >= 0 && idx[i as usize] == n - size + i as usize {
            i -= 1;
        }
        if i < 0 {
            return out;
        }
        idx[i as usize] += 1;
        for j in i as usize + 1..size {
            idx[j] = idx[j - 1] + 1;
        }
    }
}

fn sort_fds(fds: &mut [MinedFd]) {
    fds.sort_by(|a, b| {
        b.confidence
            .partial_cmp(&a.confidence)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.lhs.len().cmp(&b.lhs.len()))
            .then(b.coverage.partial_cmp(&a.coverage).unwrap_or(std::cmp::Ordering::Equal))
    });
}

/// Mine functional dependencies from rows (uniform keys expected; attributes from the first row).
pub fn mine(data: &Table, options: &MineOptions) -> MineResult {
    let started = js::now_ms();
    let empty = MineResult::default();
    if data.is_empty() {
        return empty;
    }
    let attributes = data.keys();
    if attributes.len() < 2 {
        return empty;
    }
    let max_lhs = options.max_lhs_size.unwrap_or(4).min(attributes.len() - 1).max(1);
    let min_conf = options.min_confidence.unwrap_or(0.85);
    let encoded = encode_columns(data, &attributes, options.null_semantics);
    let rows = data.len();
    let near_key_ratio = options.near_key_ratio.unwrap_or(1.0);
    let mut nullable = HashSet::new();
    if options.complete_determinants_only {
        for (i, a) in attributes.iter().enumerate() {
            let col = data.col(a);
            if (0..rows).any(|r| data.get_idx(r, col).is_missing()) {
                nullable.insert(i);
            }
        }
    }
    let prune_near = near_key_ratio < 1.0 && rows >= options.near_key_min_rows.unwrap_or(200);
    let min_rows_nonkey = options.min_rows_for_non_key_determinants.unwrap_or(0);
    let out_of_budget = |evaluated: u64| {
        options.aborted.map(|f| f()).unwrap_or(false)
            || options.max_combinations.map(|cap| evaluated >= cap).unwrap_or(false)
            || options
                .time_budget_ms
                .filter(|&b| b != 0.0)
                .map(|b| js::now_ms() - started > b)
                .unwrap_or(false)
    };

    let base: Vec<Partition> = encoded.iter().map(|(c, d)| partition_of_column(c, *d, rows)).collect();
    let constant: HashSet<usize> = (0..base.len()).filter(|&i| base[i].class_count == 1).collect();

    let mut results: Vec<MinedFd> = Vec::new();
    let mut evaluated = 0u64;
    let mut exact = 0usize;
    let mut cache: HashMap<Vec<usize>, Partition> = HashMap::new();
    let (mut hits, mut misses) = (0u64, 0u64);
    for (a, p) in base.iter().enumerate() {
        cache.insert(vec![a], p.clone());
    }
    // Determinants whose supersets are skipped: superkeys and nearly unique sets.
    let mut superkeys: Vec<Vec<usize>> = Vec::new();
    let mut mined_by_rhs: HashMap<usize, Vec<(Vec<usize>, f64)>> = HashMap::new();
    let mut truncated = false;
    let mut level_reached = 0;

    // Attributes that may still appear in a determinant of the next level. A single attribute that is
    // a key, nearly unique, constant or has missing values (when those are excluded) can only make
    // supersets that are pruned anyway, so the lattice is generated over the remaining ones only.
    let mut alive: Vec<usize> = (0..attributes.len()).collect();
    'search: for level in 1..=max_lhs {
        if level >= 3 {
            cache.retain(|k, _| k.len() >= level - 1);
        }
        if level == 2 {
            alive.retain(|i| {
                !constant.contains(i) && !nullable.contains(i) && !superkeys.iter().any(|k| k.len() == 1 && k[0] == *i)
            });
            // Single attributes are no longer generated, so only larger pruned sets need checking.
            superkeys.retain(|k| k.len() > 1);
        }
        if alive.len() < level {
            break;
        }
        let combos: Vec<Vec<usize>> = combinations(alive.len(), level)
            .into_iter()
            .map(|c| c.into_iter().map(|i| alive[i]).collect())
            .collect();
        // Partitions of the next few combinations, computed ahead on all cores.
        let mut ready: HashMap<&[usize], Partition> = HashMap::new();
        for (at, combo) in combos.iter().enumerate() {
            if out_of_budget(evaluated) {
                truncated = true;
                break 'search;
            }
            if !nullable.is_empty() && combo.iter().any(|i| nullable.contains(i)) {
                continue;
            }
            if level > 1 && combo.iter().any(|i| constant.contains(i)) {
                continue;
            }
            if level > 1 && superkeys.iter().any(|k| k.iter().all(|a| combo.contains(a))) {
                continue;
            }
            if cache.contains_key(combo) {
                hits += 1;
            } else {
                misses += 1;
                match cache.contains_key(&combo[..level - 1]) {
                    true => hits += 1,
                    false => misses += 1,
                }
                if !ready.contains_key(combo.as_slice()) {
                    ready.clear();
                    let wanted = |c: &&Vec<usize>| {
                        *c == combo
                            || !(c.iter().any(|i| nullable.contains(i) || constant.contains(i))
                                || superkeys.iter().any(|k| k.iter().all(|a| c.contains(a))))
                    };
                    let ahead = if rows >= PARALLEL_ROWS { AHEAD } else { 1 };
                    let next: Vec<&Vec<usize>> = combos[at..].iter().filter(wanted).take(ahead).collect();
                    let none = Partition::default();
                    let made = crate::par_map(&next, |c| {
                        let (last, parent) = (c[level - 1], cache.get(&c[..level - 1]).unwrap_or(&none));
                        refine(parent, &encoded[last].0, encoded[last].1, rows)
                    });
                    ready.extend(next.into_iter().map(Vec::as_slice).zip(made));
                }
                cache.insert(combo.clone(), ready.remove(combo.as_slice()).unwrap_or_default());
            }
            let partition = &cache[combo];
            let base_count = partition.class_count;
            if base_count == 0 {
                continue;
            }
            let unique_in_data = base_count == rows;
            let is_superkey = unique_in_data
                && options
                    .full_key_check
                    .map(|f| f(&combo.iter().map(|&i| attributes[i].clone()).collect::<Vec<_>>()))
                    .unwrap_or(true);
            // A single column's uniqueness is judged on the full data when this is a sample: an id with
            // ten rows per value looks nearly unique in a sample of a million-row table, but is not.
            // For multi-column determinants on narrow tables (<= 24 cols), defer near-key pruning to
            // the full-data evaluator so sampled FDs (e.g. UCI `adult`) are never dropped early; on
            // wide tables (> 24 cols), keep sample near-key pruning to avoid O(C^2) accidental pairs.
            let on_sample = options.full_distinct_ratio.is_some();
            let near_key = if level == 1 {
                let ratio = options
                    .full_distinct_ratio
                    .as_ref()
                    .and_then(|m| m.get(&attributes[combo[0]]))
                    .copied()
                    .unwrap_or(base_count as f64 / rows as f64);
                ratio > near_key_ratio
            } else if on_sample && attributes.len() <= 24 {
                false
            } else {
                (base_count as f64 / rows as f64) > near_key_ratio
            };
            if prune_near && !is_superkey && near_key {
                // A nearly unique single column is not used, and neither are its supersets: on large tables
                // they are keys by accident (two unrelated measures together).
                if level == 1 {
                    superkeys.push(combo.clone());
                }
                continue;
            }
            if unique_in_data && !is_superkey {
                // Unique in this sample only, not a superkey on the full table. Some RHS columns may
                // still be functionally determined on every colliding group of the full table (e.g.
                // `adult`'s multi-column FDs); verify candidate RHSs directly against the full data.
                if let Some(full_eval) = options.full_eval {
                    if !(!is_superkey && rows < min_rows_nonkey) {
                        let rhs_candidates: Vec<usize> = (0..attributes.len())
                            .filter(|rhs| {
                                !combo.contains(rhs)
                                    && !mined_by_rhs
                                        .get(rhs)
                                        .map(|l| {
                                            l.iter()
                                                .any(|(c, conf)| *conf == 1.0 && c.iter().all(|a| combo.contains(a)))
                                        })
                                        .unwrap_or(false)
                            })
                            .collect();
                        if !rhs_candidates.is_empty() {
                            evaluated += rhs_candidates.len() as u64;
                            let names: Vec<String> = combo.iter().map(|&i| attributes[i].clone()).collect();
                            for (rhs, confidence, violations, unique_groups, coverage) in
                                full_eval(combo, &rhs_candidates, min_conf)
                            {
                                let holds = confidence >= 1.0;
                                let existing = mined_by_rhs.get(&rhs);
                                if !holds
                                    && existing
                                        .map(|l| {
                                            l.iter().any(|(c, conf)| {
                                                *conf >= confidence && c.iter().all(|a| combo.contains(a))
                                            })
                                        })
                                        .unwrap_or(false)
                                {
                                    continue;
                                }
                                if holds {
                                    exact += 1;
                                }
                                results.push(MinedFd {
                                    lhs: names.clone(),
                                    rhs: attributes[rhs].clone(),
                                    confidence: if holds { 1.0 } else { confidence },
                                    coverage,
                                    violations: if holds { 0.0 } else { violations },
                                    unique_groups,
                                });
                                mined_by_rhs.entry(rhs).or_default().push((combo.clone(), confidence));
                            }
                        }
                    }
                }
                continue;
            }
            if !is_superkey && rows < min_rows_nonkey {
                continue;
            }
            let names: Vec<String> = combo.iter().map(|&i| attributes[i].clone()).collect();
            let candidates: Vec<usize> = (0..attributes.len())
                .filter(|rhs| {
                    !combo.contains(rhs)
                        && !mined_by_rhs.get(rhs).is_some_and(|l| {
                            l.iter()
                                .any(|(c, conf)| *conf == 1.0 && c.iter().all(|a| combo.contains(a)))
                        })
                })
                .collect();
            evaluated += candidates.len() as u64;
            // Whether one column follows from `combo` says nothing about the others, so all cores can share the work.
            let test = |&rhs: &usize| match is_superkey {
                true => Some(0),
                false => split_rows(partition, &encoded[rhs].0, encoded[rhs].1, rows, min_conf),
            };
            let cells = partition.groups.iter().map(Vec::len).sum::<usize>() * candidates.len();
            let splits: Vec<Option<usize>> = if !is_superkey && cells >= PARALLEL_CELLS {
                crate::par_map(&candidates, test)
            } else {
                candidates.iter().map(test).collect()
            };
            for (rhs, split_rows) in candidates.into_iter().zip(splits) {
                let Some(split_rows) = split_rows else { continue };
                let holds = split_rows == 0;
                let confidence = 1.0 - split_rows as f64 / rows as f64;
                let existing = mined_by_rhs.get(&rhs);
                if !holds
                    && existing
                        .map(|l| {
                            l.iter()
                                .any(|(c, conf)| *conf >= confidence && c.iter().all(|a| combo.contains(a)))
                        })
                        .unwrap_or(false)
                {
                    continue;
                }
                if holds {
                    exact += 1;
                }
                results.push(MinedFd {
                    lhs: names.clone(),
                    rhs: attributes[rhs].clone(),
                    confidence: if holds { 1.0 } else { confidence },
                    coverage: base_count as f64 / rows as f64,
                    violations: if holds { 0.0 } else { split_rows as f64 },
                    unique_groups: base_count as f64,
                });
                mined_by_rhs.entry(rhs).or_default().push((combo.clone(), confidence));
            }
            if is_superkey {
                superkeys.push(combo.clone());
            }
        }
        level_reached = level;
    }
    sort_fds(&mut results);
    MineResult {
        fds: results,
        duration_ms: (js::now_ms() - started).round(),
        combinations_evaluated: evaluated,
        exact_count: exact,
        truncated,
        level_reached,
        partition_cache: Some(CacheStats { hits, misses }),
        sampling: None,
    }
}

fn imul(a: u32, b: u32) -> u32 {
    a.wrapping_mul(b)
}

/// Deterministic PRNG (mulberry32), same sequence as the JavaScript engine.
fn mulberry32(seed: u32) -> impl FnMut() -> f64 {
    let mut a = seed;
    move || {
        a = a.wrapping_add(0x6d2b_79f5);
        let mut t = a;
        t = imul(t ^ (t >> 15), t | 1);
        t ^= t.wrapping_add(imul(t ^ (t >> 7), t | 61));
        (t ^ (t >> 14)) as f64 / 4_294_967_296.0
    }
}

pub fn reservoir_sample_indices(total: usize, size: usize, seed: u32) -> Vec<usize> {
    if size >= total {
        return (0..total).collect();
    }
    let mut rand = mulberry32(seed);
    let mut res: Vec<usize> = (0..size).collect();
    for i in size..total {
        let j = (rand() * (i + 1) as f64).floor() as usize;
        if j < size {
            res[j] = i;
        }
    }
    res.sort_unstable();
    res
}

pub struct Validation {
    pub fd: MinedFd,
    pub witness: Vec<usize>,
}

/// Group id of every row for one determinant (rows agreeing on all `cols` share an id).
/// Uses stack-allocated packed keys for 1–4 columns to avoid per-row heap allocations on million-row tables.
fn group_ids(cols: &[&Vec<u32>], rows: usize) -> (Vec<u32>, usize) {
    match cols.len() {
        0 => (vec![0; rows], usize::from(rows > 0)),
        1 => {
            let mut map: HashMap<u32, u32> = HashMap::new();
            let ids = cols[0]
                .iter()
                .map(|&c| {
                    let n = map.len() as u32;
                    *map.entry(c).or_insert(n)
                })
                .collect();
            (ids, map.len())
        }
        2 => {
            let (c0, c1) = (cols[0], cols[1]);
            let mut map: HashMap<u64, u32> = HashMap::new();
            let mut ids = Vec::with_capacity(rows);
            for r in 0..rows {
                let k = ((c0[r] as u64) << 32) | (c1[r] as u64);
                let n = map.len() as u32;
                ids.push(*map.entry(k).or_insert(n));
            }
            (ids, map.len())
        }
        3 => {
            let (c0, c1, c2) = (cols[0], cols[1], cols[2]);
            let mut map: HashMap<[u32; 3], u32> = HashMap::new();
            let mut ids = Vec::with_capacity(rows);
            for r in 0..rows {
                let k = [c0[r], c1[r], c2[r]];
                let n = map.len() as u32;
                ids.push(*map.entry(k).or_insert(n));
            }
            (ids, map.len())
        }
        4 => {
            let (c0, c1, c2, c3) = (cols[0], cols[1], cols[2], cols[3]);
            let mut map: HashMap<[u32; 4], u32> = HashMap::new();
            let mut ids = Vec::with_capacity(rows);
            for r in 0..rows {
                let k = [c0[r], c1[r], c2[r], c3[r]];
                let n = map.len() as u32;
                ids.push(*map.entry(k).or_insert(n));
            }
            (ids, map.len())
        }
        _ => {
            let mut map: HashMap<Vec<u32>, u32> = HashMap::new();
            let mut key = Vec::with_capacity(cols.len());
            let ids = (0..rows)
                .map(|r| {
                    key.clear();
                    key.extend(cols.iter().map(|c| c[r]));
                    if let Some(&id) = map.get(&key) {
                        id
                    } else {
                        let n = map.len() as u32;
                        map.insert(key.clone(), n);
                        n
                    }
                })
                .collect();
            (ids, map.len())
        }
    }
}

/// Fast uniqueness test on encoded columns using packed stack keys with early exit on first duplicate.
fn encoded_is_unique(cols: &[&Vec<u32>], rows: usize) -> bool {
    match cols.len() {
        0 => rows <= 1,
        1 => {
            let mut seen: HashSet<u32> = HashSet::with_capacity(rows);
            cols[0].iter().all(|&c| seen.insert(c))
        }
        2 => {
            let (c0, c1) = (cols[0], cols[1]);
            let mut seen: HashSet<u64> = HashSet::with_capacity(rows);
            (0..rows).all(|r| seen.insert(((c0[r] as u64) << 32) | (c1[r] as u64)))
        }
        3 => {
            let (c0, c1, c2) = (cols[0], cols[1], cols[2]);
            let mut seen: HashSet<[u32; 3]> = HashSet::with_capacity(rows);
            (0..rows).all(|r| seen.insert([c0[r], c1[r], c2[r]]))
        }
        4 => {
            let (c0, c1, c2, c3) = (cols[0], cols[1], cols[2], cols[3]);
            let mut seen: HashSet<[u32; 4]> = HashSet::with_capacity(rows);
            (0..rows).all(|r| seen.insert([c0[r], c1[r], c2[r], c3[r]]))
        }
        _ => {
            let mut seen: HashSet<Vec<u32>> = HashSet::with_capacity(rows);
            (0..rows).all(|r| seen.insert(cols.iter().map(|c| c[r]).collect()))
        }
    }
}

/// Validate a batch of FDs sharing pre-encoded column codes, parallelized across distinct determinants.
fn validate_encoded(by_name: &HashMap<&str, &Vec<u32>>, rows: usize, fds: &[MinedFd]) -> Vec<Validation> {
    if fds.is_empty() || rows == 0 {
        return vec![];
    }
    // Group FDs by determinant so each unique LHS is grouped once (in parallel across determinants).
    let mut by_lhs: indexmap::IndexMap<Vec<String>, Vec<usize>> = indexmap::IndexMap::new();
    for (i, fd) in fds.iter().enumerate() {
        by_lhs.entry(fd.lhs.clone()).or_default().push(i);
    }
    let lhs_jobs: Vec<(Vec<String>, Vec<usize>)> = by_lhs.into_iter().collect();
    let results_per_lhs: Vec<Vec<(usize, Validation)>> = crate::par_map(&lhs_jobs, |(lhs_names, indices)| {
        let lhs_cols: Option<Vec<&Vec<u32>>> = lhs_names.iter().map(|a| by_name.get(a.as_str()).copied()).collect();
        let Some(lhs_cols) = lhs_cols else {
            return indices
                .iter()
                .map(|&idx| {
                    (
                        idx,
                        Validation {
                            fd: fds[idx].clone(),
                            witness: vec![],
                        },
                    )
                })
                .collect();
        };
        let (ids, n_groups) = group_ids(&lhs_cols, rows);
        let g = n_groups as f64;
        let mut first: Vec<u32> = vec![u32::MAX; n_groups];
        let mut out = Vec::with_capacity(indices.len());
        for &idx in indices {
            let fd = &fds[idx];
            let Some(&rhs) = by_name.get(fd.rhs.as_str()) else {
                out.push((
                    idx,
                    Validation {
                        fd: fd.clone(),
                        witness: vec![],
                    },
                ));
                continue;
            };
            first.fill(u32::MAX);
            let mut conflict: Vec<usize> = vec![];
            for r in 0..rows {
                let gid = ids[r] as usize;
                let p = first[gid];
                if p == u32::MAX {
                    first[gid] = r as u32;
                } else if rhs[p as usize] != rhs[r] && conflict.is_empty() {
                    conflict = vec![p as usize, r];
                }
            }
            if conflict.is_empty() {
                out.push((
                    idx,
                    Validation {
                        fd: MinedFd {
                            confidence: 1.0,
                            violations: 0.0,
                            unique_groups: g,
                            coverage: g / rows as f64,
                            ..fd.clone()
                        },
                        witness: vec![],
                    },
                ));
                continue;
            }
            let mut counts: HashMap<(u32, u32), usize> = HashMap::new();
            for r in 0..rows {
                *counts.entry((ids[r], rhs[r])).or_insert(0) += 1;
            }
            let mut total = vec![0usize; n_groups];
            let mut max = vec![0usize; n_groups];
            for (&(gid, _), &n) in &counts {
                total[gid as usize] += n;
                max[gid as usize] = max[gid as usize].max(n);
            }
            let violations: usize = (0..n_groups).map(|i| total[i] - max[i]).sum();
            out.push((
                idx,
                Validation {
                    fd: MinedFd {
                        confidence: 1.0 - violations as f64 / rows as f64,
                        violations: violations as f64,
                        unique_groups: g,
                        coverage: g / rows as f64,
                        ..fd.clone()
                    },
                    witness: conflict,
                },
            ));
        }
        out
    });
    let mut ordered: Vec<Option<Validation>> = (0..fds.len()).map(|_| None).collect();
    for batch in results_per_lhs {
        for (idx, val) in batch {
            ordered[idx] = Some(val);
        }
    }
    ordered
        .into_iter()
        .enumerate()
        .map(|(i, v)| {
            v.unwrap_or_else(|| Validation {
                fd: fds[i].clone(),
                witness: vec![],
            })
        })
        .collect()
}

/// Check dependencies against every row.
pub fn validate(data: &Table, fds: &[MinedFd], ns: NullSemantics) -> Vec<Validation> {
    if fds.is_empty() || data.is_empty() {
        return vec![];
    }
    let attributes = data.keys();
    let needed: Vec<String> = attributes
        .iter()
        .filter(|a| fds.iter().any(|f| f.rhs == **a || f.lhs.contains(a)))
        .cloned()
        .collect();
    let enc = encode_columns(data, &needed, ns);
    let by_name: HashMap<&str, &Vec<u32>> = needed
        .iter()
        .map(|s| s.as_str())
        .zip(enc.iter().map(|(c, _)| c))
        .collect();
    validate_encoded(&by_name, data.len(), fds)
}

/// Mine on a reservoir sample, then validate every reported dependency on all rows.
/// Pass `sample_size: Some(0)` to mine directly on all rows without sampling.
pub fn mine_sampled(data: &Table, options: &MineOptions) -> MineResult {
    let sample_size = options.sample_size.unwrap_or(10_000);
    if sample_size == 0 || data.len() <= sample_size {
        return mine(data, options);
    }
    let started = js::now_ms();
    let min_conf = options.min_confidence.unwrap_or(0.85);
    let max_rounds = options.max_rounds.unwrap_or(6);
    let mut chosen: std::collections::BTreeSet<usize> =
        reservoir_sample_indices(data.len(), sample_size, options.seed.unwrap_or(42))
            .into_iter()
            .collect();
    let (mut rows_added, mut refuted, mut rounds) = (0usize, 0usize, 0usize);
    let mut result = MineResult::default();
    let mut totals = CacheStats::default();
    // Encode every column on the full data ONCE: shared by distinct ratios, superkey checks,
    // sample-unique exact evaluation, and multi-round validation (never re-encoded).
    let full_attrs = data.keys();
    let full_rows = data.len();
    let full_codes = encode_columns(data, &full_attrs, options.null_semantics);
    let full_ratio: HashMap<String, f64> = full_attrs
        .iter()
        .zip(&full_codes)
        .map(|(a, (_, distinct))| (a.clone(), *distinct as f64 / full_rows as f64))
        .collect();
    let column_of: HashMap<&str, usize> = full_attrs.iter().enumerate().map(|(i, a)| (a.as_str(), i)).collect();
    let by_name: HashMap<&str, &Vec<u32>> = full_attrs
        .iter()
        .map(|s| s.as_str())
        .zip(full_codes.iter().map(|(c, _)| c))
        .collect();
    let checked: std::sync::Mutex<HashMap<Vec<String>, bool>> = Default::default();
    let full_key = |cols: &[String]| -> bool {
        if let Some(&known) = checked.lock().ok().and_then(|m| m.get(cols).copied()).as_ref() {
            return known;
        }
        let col_refs: Vec<&Vec<u32>> = cols
            .iter()
            .filter_map(|c| column_of.get(c.as_str()).map(|&i| &full_codes[i].0))
            .collect();
        let unique = col_refs.len() == cols.len() && encoded_is_unique(&col_refs, full_rows);
        if let Ok(mut m) = checked.lock() {
            m.insert(cols.to_vec(), unique);
        }
        unique
    };
    // Exact full-data evaluator for determinants that happen to be unique in the sample
    // (not a superkey on the full table): builds non-singleton colliding groups once (shared via Arc)
    // and checks all candidate RHS columns on those colliding groups only.
    type CollidingGroups = std::sync::Arc<(usize, Vec<Vec<u32>>)>;
    let near_key_ratio_full = options.near_key_ratio.unwrap_or(1.0);
    let prune_near_full = near_key_ratio_full < 1.0 && full_rows >= options.near_key_min_rows.unwrap_or(200);
    let full_eval_cache: std::sync::Mutex<HashMap<Vec<usize>, CollidingGroups>> = Default::default();
    let full_eval = |lhs_idx: &[usize], rhs_candidates: &[usize], min_c: f64| -> Vec<(usize, f64, f64, f64, f64)> {
        let cached = full_eval_cache.lock().ok().and_then(|m| m.get(lhs_idx).cloned());
        let entry = match cached {
            Some(c) => c,
            None => {
                let col_refs: Vec<&Vec<u32>> = lhs_idx.iter().map(|&i| &full_codes[i].0).collect();
                let (ids, ng) = group_ids(&col_refs, full_rows);
                let groups = if prune_near_full && (ng as f64 / full_rows as f64) > near_key_ratio_full {
                    Vec::new()
                } else {
                    let mut counts = vec![0u32; ng];
                    for &gid in &ids {
                        counts[gid as usize] += 1;
                    }
                    let mut group_slot = vec![u32::MAX; ng];
                    let mut groups: Vec<Vec<u32>> = Vec::new();
                    for (gid, &cnt) in counts.iter().enumerate() {
                        if cnt >= 2 {
                            group_slot[gid] = groups.len() as u32;
                            groups.push(Vec::with_capacity(cnt as usize));
                        }
                    }
                    for (r, &gid) in ids.iter().enumerate() {
                        let slot = group_slot[gid as usize];
                        if slot != u32::MAX {
                            groups[slot as usize].push(r as u32);
                        }
                    }
                    groups
                };
                let entry = std::sync::Arc::new((ng, groups));
                if let Ok(mut m) = full_eval_cache.lock() {
                    if m.len() < 4096 {
                        m.insert(lhs_idx.to_vec(), std::sync::Arc::clone(&entry));
                    }
                }
                entry
            }
        };
        let (n_groups, ref colliding_groups) = *entry;
        let unique_groups = n_groups as f64;
        let coverage = unique_groups / full_rows as f64;
        if prune_near_full && coverage > near_key_ratio_full {
            return Vec::new();
        }
        let mut out = Vec::new();
        for &rhs in rhs_candidates {
            let rhs_codes = &full_codes[rhs].0;
            let mut violations = 0usize;
            let mut exact = true;
            for grp in colliding_groups {
                let first_val = rhs_codes[grp[0] as usize];
                if grp.iter().skip(1).all(|&r| rhs_codes[r as usize] == first_val) {
                    continue;
                }
                exact = false;
                if min_c >= 1.0 {
                    break;
                }
                let mut freq: HashMap<u32, usize> = HashMap::new();
                let mut best = 0usize;
                for &r in grp {
                    let c = freq.entry(rhs_codes[r as usize]).or_insert(0);
                    *c += 1;
                    best = best.max(*c);
                }
                violations += grp.len() - best;
            }
            if exact {
                out.push((rhs, 1.0, 0.0, unique_groups, coverage));
            } else if min_c < 1.0 {
                let conf = 1.0 - violations as f64 / full_rows as f64;
                if conf >= min_c {
                    out.push((rhs, conf, violations as f64, unique_groups, coverage));
                }
            }
        }
        out
    };
    let options = &MineOptions {
        full_distinct_ratio: Some(std::sync::Arc::new(full_ratio)),
        full_key_check: Some(&full_key),
        full_eval: Some(&full_eval),
        ..options.clone()
    };
    let mut validated: Vec<Validation> = vec![];
    // One time budget for all rounds (each round used to start a fresh one).
    let budget_left = || {
        options
            .time_budget_ms
            .filter(|&b| b > 0.0)
            .map(|b| b - (js::now_ms() - started))
    };
    while rounds < max_rounds {
        if budget_left().is_some_and(|left| left <= 0.0) {
            result.truncated = true;
            break;
        }
        rounds += 1;
        let idx: Vec<usize> = chosen.iter().copied().collect();
        let sample = data.select_rows(&idx);
        let round_options = MineOptions {
            time_budget_ms: budget_left(),
            ..options.clone()
        };
        result = mine(&sample, &round_options);
        if let Some(c) = &result.partition_cache {
            totals.hits += c.hits;
            totals.misses += c.misses;
        }
        validated = validate_encoded(&by_name, full_rows, &result.fds);
        let failed: Vec<&Validation> = result
            .fds
            .iter()
            .zip(&validated)
            .filter(|(fd, v)| fd.confidence == 1.0 && v.fd.confidence < 1.0)
            .map(|(_, v)| v)
            .collect();
        if failed.is_empty() || result.truncated || options.aborted.map(|f| f()).unwrap_or(false) {
            break;
        }
        let mut added = 0;
        for f in failed {
            for &r in &f.witness {
                if chosen.insert(r) {
                    added += 1;
                }
            }
        }
        rows_added += added;
        if added == 0 {
            break;
        }
    }
    let mut final_fds = Vec::new();
    for (i, fd) in result.fds.iter().enumerate() {
        let v = validated.get(i).map(|v| v.fd.clone()).unwrap_or_else(|| fd.clone());
        if fd.confidence == 1.0 && v.confidence < 1.0 {
            refuted += 1;
        }
        if v.confidence == 1.0 || v.confidence >= min_conf {
            final_fds.push(v);
        }
    }
    sort_fds(&mut final_fds);
    let exact = final_fds.iter().filter(|f| f.confidence == 1.0).count();
    MineResult {
        fds: final_fds,
        exact_count: exact,
        duration_ms: (js::now_ms() - started).round(),
        partition_cache: Some(totals),
        sampling: Some(SamplingInfo {
            sampled: true,
            total_rows: full_rows,
            sample_size: chosen.len(),
            rounds,
            rows_added,
            refuted,
        }),
        ..result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mines_simple_dependency() {
        let rows: Vec<serde_json::Value> = (0..20)
            .map(|i| serde_json::json!({ "id": i.to_string(), "city": format!("c{}", i % 4), "zip": format!("z{}", i % 4) }))
            .collect();
        let t = Table::from_json_rows(rows);
        let r = mine(
            &t,
            &MineOptions {
                max_lhs_size: Some(2),
                ..Default::default()
            },
        );
        assert!(r
            .fds
            .iter()
            .any(|f| f.lhs == vec!["city".to_string()] && f.rhs == "zip" && f.confidence == 1.0));
        assert!(r.fds.iter().any(|f| f.lhs == vec!["id".to_string()] && f.rhs == "city"));
    }

    /// Every answer is what counting each group's most frequent value gives, on one core and on several.
    #[test]
    fn agrees_with_plain_counting_on_random_tables() {
        for (seed, rows) in [(1, 60), (2, 400), (3, 30_000)] {
            let mut next = mulberry32(seed);
            let sizes = [3usize, 7, 40, 4, 12, 2];
            let cells: Vec<Vec<usize>> = (0..rows)
                .map(|_| {
                    let mut row: Vec<usize> = sizes.iter().map(|&n| (next() * n as f64) as usize).collect();
                    // Column 3 follows from column 2, with a few exceptions; column 5 from columns 0 and 1.
                    if next() < 0.95 {
                        row[3] = row[2] % 4;
                    }
                    row[5] = (row[0] + row[1]) % 2;
                    row
                })
                .collect();
            let data = Table::from_json_rows(
                cells
                    .iter()
                    .map(|r| {
                        r.iter()
                            .enumerate()
                            .map(|(i, v)| (format!("c{i}"), serde_json::json!(format!("v{v}"))))
                            .collect()
                    })
                    .collect(),
            );
            let found = mine(
                &data,
                &MineOptions {
                    max_lhs_size: Some(2),
                    min_confidence: Some(0.85),
                    ..Default::default()
                },
            );
            let confidence = |lhs: &[usize], rhs: usize| {
                let mut groups: HashMap<Vec<usize>, HashMap<usize, usize>> = HashMap::new();
                for r in &cells {
                    *groups
                        .entry(lhs.iter().map(|&i| r[i]).collect())
                        .or_default()
                        .entry(r[rhs])
                        .or_default() += 1;
                }
                let kept: usize = groups.values().map(|g| *g.values().max().unwrap()).sum();
                1.0 - (rows - kept) as f64 / rows as f64
            };
            let index = |n: &String| n[1..].parse::<usize>().unwrap();
            for fd in &found.fds {
                let lhs: Vec<usize> = fd.lhs.iter().map(index).collect();
                assert_eq!(fd.confidence, confidence(&lhs, index(&fd.rhs)), "{:?}", fd.lhs);
            }
            for a in 0..6 {
                for b in (0..6).filter(|b| *b != a) {
                    let reported = found
                        .fds
                        .iter()
                        .any(|f| f.lhs == [format!("c{a}")] && f.rhs == format!("c{b}"));
                    assert_eq!(reported, confidence(&[a], b) >= 0.85, "c{a} -> c{b}");
                }
            }
            assert!(found
                .fds
                .iter()
                .any(|f| f.lhs == ["c0", "c1"] && f.rhs == "c5" && f.confidence == 1.0));
        }
    }

    #[test]
    fn mulberry_matches_js() {
        // First value of mulberry32(42) in JavaScript: 0.6011037519201636
        let mut r = mulberry32(42);
        assert!((r() - 0.6011037519201636).abs() < 1e-15);
    }

    #[test]
    fn sampled_mining_recovers_sample_unique_non_key_fds() {
        // Adult-like scenario: (a, b) is unique in the 100-row sample, has duplicates on all 500 rows
        // (so NOT a superkey), yet (a, b) -> c holds 100% on all 500 rows while (a, b) -> d fails.
        let mut t = Table::with_columns(&["a", "b", "c", "d"]);
        for r in 0..500usize {
            // Every row 0..490 has a distinct (a, b); rows 490..500 duplicate rows 0..10 on (a, b, c)
            // with different d so (a, b) is NOT a superkey, yet (a, b) -> c holds strictly.
            let base = if r >= 490 { r - 490 } else { r };
            let a = format!("A{}", base / 25);
            let b = format!("B{}", base % 25);
            let c = format!("C{}", (base * 7) % 13);
            let d = format!("D{r}");
            t.push_row(vec![Cell::str(a), Cell::str(b), Cell::str(c), Cell::str(d)]);
        }
        let full = mine(
            &t,
            &MineOptions {
                max_lhs_size: Some(2),
                min_confidence: Some(1.0),
                ..Default::default()
            },
        );
        let sampled = mine_sampled(
            &t,
            &MineOptions {
                max_lhs_size: Some(2),
                min_confidence: Some(1.0),
                sample_size: Some(100),
                ..Default::default()
            },
        );
        assert!(
            full.fds
                .iter()
                .any(|f| f.lhs == vec!["a", "b"] && f.rhs == "c" && f.confidence == 1.0),
            "full miner must find (a, b) -> c"
        );
        assert!(
            sampled
                .fds
                .iter()
                .any(|f| f.lhs == vec!["a", "b"] && f.rhs == "c" && f.confidence == 1.0),
            "sampled miner must not miss (a, b) -> c when (a, b) is unique in sample but not full data"
        );
        assert!(
            !sampled
                .fds
                .iter()
                .any(|f| f.lhs == vec!["a", "b"] && f.rhs == "d" && f.confidence == 1.0),
            "sampled miner must reject refuted (a, b) -> d"
        );
    }

    #[test]
    fn deterministic_combination_budget_gives_identical_results() {
        let mut t = Table::with_columns(&["k", "a", "b", "c", "d"]);
        for r in 0..300usize {
            t.push_row(vec![
                Cell::str(format!("{r}")),
                Cell::str(format!("{}", r % 10)),
                Cell::str(format!("{}", r % 10)),
                Cell::str(format!("{}", r % 7)),
                Cell::str(format!("{}", r % 5)),
            ]);
        }
        let opts = MineOptions {
            max_lhs_size: Some(3),
            max_combinations: Some(15),
            ..Default::default()
        };
        let r1 = mine(&t, &opts);
        let r2 = mine(&t, &opts);
        assert_eq!(r1.fds, r2.fds);
        assert!(r1.truncated);
    }
}
