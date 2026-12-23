//! Keys, closures, canonical cover, normal-form tests, 2NF/3NF/BCNF decomposition,
//! chase, dependency preservation and cardinality analysis.

use crate::fd_miner::{self, MineOptions, MineResult};
use crate::js;
use crate::naming::new_relation_id;
use crate::table::{Cell, Table};
use crate::types::{dedup, sorted, Fd, ForeignKey, Metadata, OriginalFd, Relation, Rhs, SFd};
use indexmap::{IndexMap, IndexSet};
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

// ---------------------------------------------------------------------------
// Dependency helpers
// ---------------------------------------------------------------------------

/// Every (lhs, rhs) pair of `fds` with one right-hand attribute, in order.
pub fn singletons(fds: &[Fd]) -> Vec<SFd> {
    let mut out = Vec::new();
    for fd in fds {
        for r in fd.rhs.list() {
            out.push(SFd {
                lhs: fd.lhs.clone(),
                rhs: r,
            });
        }
    }
    out
}

/// Non-trivial singleton dependencies whose attributes all lie in `attrs` (when given).
fn valid_within(fds: &[Fd], attrs: Option<&[String]>, require_rhs_in: bool) -> Vec<SFd> {
    let mut out = Vec::new();
    for fd in fds {
        if fd.lhs.is_empty() {
            continue;
        }
        if let Some(a) = attrs {
            if !fd.lhs.iter().all(|x| a.contains(x)) {
                continue;
            }
        }
        for r in fd.rhs.list() {
            if r.is_empty() || fd.lhs.contains(&r) {
                continue;
            }
            if require_rhs_in {
                if let Some(a) = attrs {
                    if !a.contains(&r) {
                        continue;
                    }
                }
            }
            out.push(SFd {
                lhs: fd.lhs.clone(),
                rhs: r,
            });
        }
    }
    out
}

/// Attribute closure X+ under `fds`.
pub fn closure(attrs: &[String], fds: &[SFd]) -> IndexSet<String> {
    let mut c: IndexSet<String> = attrs.iter().cloned().collect();
    let mut changed = true;
    while changed {
        changed = false;
        for fd in fds {
            if fd.lhs.iter().all(|a| c.contains(a)) && !fd.rhs.is_empty() && !c.contains(&fd.rhs) {
                c.insert(fd.rhs.clone());
                changed = true;
            }
        }
    }
    c
}

pub fn exact_fds(fds: &[Fd]) -> Vec<Fd> {
    fds.iter()
        .filter(|f| f.violations == Some(0.0) && f.confidence.unwrap_or(0.0) >= 1.0)
        .cloned()
        .collect()
}

#[cfg(test)]
fn subsets(arr: &[String], size: usize) -> Vec<Vec<String>> {
    if size == 0 || size > arr.len() {
        return vec![];
    }
    let mut out = Vec::new();
    let mut idx: Vec<usize> = (0..size).collect();
    loop {
        out.push(idx.iter().map(|&i| arr[i].clone()).collect());
        let mut i = size as isize - 1;
        while i >= 0 && idx[i as usize] == arr.len() - size + i as usize {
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

// ---------------------------------------------------------------------------
// Keys
// ---------------------------------------------------------------------------

/// Upper bound on the candidate keys listed for one relation (a pathological set of dependencies can
/// have exponentially many).
pub const MAX_CANDIDATE_KEYS: usize = 999;

/// All minimal candidate keys (L/R/B/N classification, then Lucchesi–Osborn enumeration).
pub fn find_candidate_keys(attributes: &[String], fds: &[Fd]) -> Vec<Vec<String>> {
    let all = sorted(dedup(attributes.iter().cloned()));
    if all.is_empty() {
        return vec![];
    }
    if all.len() == 1 {
        return vec![vec![all[0].clone()]];
    }
    let valid = valid_within(fds, Some(&all), true);
    let mut lhs_attrs = HashSet::new();
    let mut rhs_attrs = HashSet::new();
    for fd in &valid {
        for a in &fd.lhs {
            lhs_attrs.insert(a.clone());
        }
        rhs_attrs.insert(fd.rhs.clone());
    }
    let l: Vec<String> = all
        .iter()
        .filter(|a| lhs_attrs.contains(*a) && !rhs_attrs.contains(*a))
        .cloned()
        .collect();
    let n: Vec<String> = all
        .iter()
        .filter(|a| !lhs_attrs.contains(*a) && !rhs_attrs.contains(*a))
        .cloned()
        .collect();
    let core = sorted(dedup(l.into_iter().chain(n)));
    // Closure sizes on interned attributes, with dependencies grouped by left side.
    let imp = Implications::new(&valid);
    let index = imp.index();
    if imp.closure_len(&index, &core) == all.len() {
        return vec![if core.is_empty() { all.clone() } else { core }];
    }
    // Lucchesi–Osborn: every candidate key is reached from another one by swapping in the left side of
    // a dependency, so all keys are found with work polynomial in the number of keys (the former
    // lattice search over every subset ran out of memory on wide tables).
    let reduce = |set: Vec<String>| -> Vec<String> {
        let mut cur = sorted(set);
        let mut i = 0;
        while i < cur.len() {
            let mut without = cur.clone();
            without.remove(i);
            if imp.closure_len(&index, &without) == all.len() {
                cur = without;
            } else {
                i += 1;
            }
        }
        cur
    };
    let mut keys: Vec<Vec<String>> = vec![reduce(all.clone())];
    let mut i = 0;
    while i < keys.len() && keys.len() < MAX_CANDIDATE_KEYS {
        let key = keys[i].clone();
        for fd in &valid {
            if !key.contains(&fd.rhs) {
                continue;
            }
            let cand = sorted(dedup(
                fd.lhs
                    .iter()
                    .cloned()
                    .chain(key.iter().filter(|a| **a != fd.rhs).cloned()),
            ));
            if keys.iter().any(|k| k.iter().all(|x| cand.contains(x))) {
                continue;
            }
            keys.push(reduce(cand));
            if keys.len() >= MAX_CANDIDATE_KEYS {
                break;
            }
        }
        i += 1;
    }
    if keys.is_empty() {
        keys.push(all.clone());
    }
    keys.sort_by(|a, b| {
        a.len()
            .cmp(&b.len())
            .then_with(|| js::locale_compare(&a.join(","), &b.join(",")))
    });
    keys
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct KeyPhase {
    pub name: String,
    pub evaluated: usize,
    pub keys_found: usize,
    pub duration: f64,
    pub success: bool,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SearchMetrics {
    pub strategy: String,
    pub phases: Vec<KeyPhase>,
    pub total_evaluated: usize,
    pub total_duration: f64,
    pub final_strategy: String,
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct KeyResult {
    pub candidate_keys: Vec<Vec<String>>,
    pub superkeys: Vec<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub search_metrics: Option<SearchMetrics>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_key: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_choice: Option<crate::keys::KeyChoice>,
}

pub fn find_keys(attributes: &[String], fds: &[Fd]) -> KeyResult {
    let start = js::now_ms();
    let keys = find_candidate_keys(attributes, fds);
    let duration = (js::now_ms() - start).round();
    let name = "L/R/B/N Attribute Partitioning & Lattice Search".to_string();
    let success = !keys.is_empty();
    KeyResult {
        superkeys: keys.clone(),
        search_metrics: Some(SearchMetrics {
            strategy: "LRBN-lattice-closure".into(),
            phases: vec![KeyPhase {
                name: name.clone(),
                evaluated: keys.len(),
                keys_found: keys.len(),
                duration,
                success,
            }],
            total_evaluated: keys.len(),
            total_duration: duration,
            final_strategy: if success { name } else { "none".into() },
        }),
        candidate_keys: keys,
        primary_key: None,
        key_choice: None,
    }
}

/// Minimal keys out of a list of superkeys.
pub fn extract_candidate_keys(superkeys: &[Vec<String>]) -> Vec<Vec<String>> {
    if superkeys.is_empty() {
        return vec![];
    }
    let mut unique: Vec<Vec<String>> = dedup(superkeys.iter().map(|k| sorted(k.clone()).join("|")))
        .into_iter()
        .map(|s| s.split('|').map(String::from).collect())
        .collect();
    unique.sort_by_key(|k: &Vec<String>| k.len());
    let mut out: Vec<Vec<String>> = Vec::new();
    for key in unique {
        if !out
            .iter()
            .any(|c| c.iter().all(|a| key.contains(a)) && c.len() < key.len())
        {
            out.push(key);
        }
    }
    out
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct GroupedFd {
    pub lhs: Vec<String>,
    pub rhs: Vec<String>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CanonicalCover {
    pub singleton_cover: Vec<Fd>,
    pub grouped_cover: Vec<GroupedFd>,
    pub original_count: usize,
    pub canonical_count: usize,
    pub extraneous_attributes_removed: usize,
    #[serde(rename = "redundantFDsRemoved")]
    pub redundant_fds_removed: usize,
}

fn lc_join(a: &[String]) -> String {
    a.join(",")
}

/// Singleton dependencies over interned attributes, for repeated "do these attributes imply that one?" tests.
/// Dependencies with the same left side form one group: a left-side bitset and the bitset of every right side,
/// so a closure is a fixed point over the (few) distinct left sides rather than over every dependency, and it
/// stops as soon as the target is derived. Dependencies can be switched off and their left sides shrunk in place.
struct Implications {
    names: Vec<String>,
    /// 64-bit words per attribute set.
    words: usize,
    lhs: Vec<Vec<u32>>,
    rhs: Vec<u32>,
    alive: Vec<bool>,
    group_of: Vec<usize>,
    groups: HashMap<Vec<u32>, usize>,
    /// Per group: its left side, and the right sides of its live dependencies (`words` words each).
    glhs: Vec<u64>,
    grhs: Vec<u64>,
    /// Live dependencies per (group, right side): a right side leaves its group's bitset when this reaches 0.
    count: HashMap<(usize, u32), u32>,
}

/// Per-thread working memory for `Implications::implies`.
struct ImplScratch {
    closure: Vec<u64>,
    fired: Vec<bool>,
}

impl Implications {
    /// `fds` must have duplicate-free left sides.
    fn new(fds: &[SFd]) -> Self {
        let mut names: Vec<String> = Vec::new();
        let mut ids: HashMap<String, u32> = HashMap::new();
        let mut intern = |a: &str, names: &mut Vec<String>| -> u32 {
            if let Some(&i) = ids.get(a) {
                return i;
            }
            names.push(a.to_string());
            ids.insert(a.to_string(), (names.len() - 1) as u32);
            (names.len() - 1) as u32
        };
        let mut lhs = Vec::with_capacity(fds.len());
        let mut rhs = Vec::with_capacity(fds.len());
        for f in fds {
            lhs.push(f.lhs.iter().map(|a| intern(a, &mut names)).collect::<Vec<u32>>());
            rhs.push(intern(&f.rhs, &mut names));
        }
        let mut imp = Implications {
            words: names.len().div_ceil(64).max(1),
            names,
            alive: vec![true; fds.len()],
            group_of: vec![0; fds.len()],
            lhs,
            rhs,
            groups: HashMap::new(),
            glhs: Vec::new(),
            grhs: Vec::new(),
            count: HashMap::new(),
        };
        for f in 0..fds.len() {
            imp.group_of[f] = imp.group_for(f);
            imp.add(f);
        }
        imp
    }

    fn group_for(&mut self, f: usize) -> usize {
        let mut key = self.lhs[f].clone();
        key.sort_unstable();
        if let Some(&g) = self.groups.get(&key) {
            return g;
        }
        let g = self.groups.len();
        let w = self.words;
        self.glhs.resize((g + 1) * w, 0);
        self.grhs.resize((g + 1) * w, 0);
        for &a in &key {
            self.glhs[g * w + a as usize / 64] |= 1 << (a % 64);
        }
        self.groups.insert(key, g);
        g
    }

    fn add(&mut self, f: usize) {
        let (g, r) = (self.group_of[f], self.rhs[f]);
        *self.count.entry((g, r)).or_insert(0) += 1;
        self.grhs[g * self.words + r as usize / 64] |= 1 << (r % 64);
    }

    fn remove(&mut self, f: usize) {
        let (g, r) = (self.group_of[f], self.rhs[f]);
        let c = self.count.entry((g, r)).or_insert(1);
        *c -= 1;
        if *c == 0 {
            self.grhs[g * self.words + r as usize / 64] &= !(1 << (r % 64));
        }
    }

    fn kill(&mut self, f: usize) {
        if self.alive[f] {
            self.alive[f] = false;
            self.remove(f);
        }
    }

    fn drop_lhs_attr(&mut self, f: usize, attr: u32) {
        if self.alive[f] {
            self.remove(f);
        }
        self.lhs[f].retain(|&a| a != attr);
        self.group_of[f] = self.group_for(f);
        if self.alive[f] {
            self.add(f);
        }
    }

    /// The group right sides with the live dependencies of `range` left out.
    fn rhs_without(&self, range: std::ops::Range<usize>) -> Vec<u64> {
        let mut table = self.grhs.clone();
        let mut left: HashMap<(usize, u32), u32> = HashMap::new();
        for f in range.filter(|&f| self.alive[f]) {
            let (g, r) = (self.group_of[f], self.rhs[f]);
            let c = left.entry((g, r)).or_insert_with(|| self.count[&(g, r)]);
            *c -= 1;
            if *c == 0 {
                table[g * self.words + r as usize / 64] &= !(1 << (r % 64));
            }
        }
        table
    }

    fn scratch(&self) -> ImplScratch {
        ImplScratch {
            closure: vec![0; self.words],
            fired: Vec::new(),
        }
    }

    /// Whether `start` implies `target` under the group right sides `table` (`grhs` or `rhs_without`), with live
    /// dependency `skip` (when given) left out too.
    fn implies(&self, s: &mut ImplScratch, table: &[u64], start: &[u32], target: u32, skip: Option<usize>) -> bool {
        self.run(s, table, start, Some(target), skip)
    }

    /// The closure of `start` under every live dependency, as a bitset in `s.closure`.
    fn close(&self, s: &mut ImplScratch, start: &[u32]) {
        self.run(s, &self.grhs, start, None, None);
    }

    /// The closure of `start` (left in `s.closure`); with a target, stops and returns true once it is derived.
    fn run(&self, s: &mut ImplScratch, table: &[u64], start: &[u32], target: Option<u32>, skip: Option<usize>) -> bool {
        let w = self.words;
        let n_groups = self.glhs.len() / w;
        let c = &mut s.closure;
        c.clear();
        c.resize(w, 0);
        for &a in start {
            c[a as usize / 64] |= 1 << (a % 64);
        }
        let (tw, tb) = match target {
            Some(t) => (t as usize / 64, 1u64 << (t % 64)),
            None => (0, 0),
        };
        if c[tw] & tb != 0 {
            return true;
        }
        // The skipped dependency's right side leaves its group only if no other live one there has it.
        let masked = skip
            .filter(|&f| self.alive[f])
            .filter(|&f| self.count.get(&(self.group_of[f], self.rhs[f])) == Some(&1))
            .map(|f| (self.group_of[f], self.rhs[f] as usize / 64, 1u64 << (self.rhs[f] % 64)));
        s.fired.clear();
        s.fired.resize(n_groups, false);
        let mut changed = true;
        while changed {
            changed = false;
            for g in 0..n_groups {
                if s.fired[g] {
                    continue;
                }
                let l = &self.glhs[g * w..(g + 1) * w];
                if l.iter().zip(c.iter()).any(|(l, c)| l & !c != 0) {
                    continue;
                }
                s.fired[g] = true;
                let r = &table[g * w..(g + 1) * w];
                for k in 0..w {
                    let mut add = r[k];
                    if let Some((mg, mw, mb)) = masked {
                        if mg == g && mw == k {
                            add &= !mb;
                        }
                    }
                    let new = add & !c[k];
                    if new != 0 {
                        c[k] |= new;
                        changed = true;
                    }
                }
                if c[tw] & tb != 0 {
                    return true;
                }
            }
        }
        false
    }

    /// Each group's left side (ids), by group.
    fn group_lhs(&self) -> Vec<Vec<u32>> {
        let mut out = vec![Vec::new(); self.groups.len()];
        for (lhs, &g) in &self.groups {
            out[g] = lhs.clone();
        }
        out
    }

    /// The number of attributes in `closure(attrs, fds)` for duplicate-free `attrs` (attributes no dependency
    /// mentions count too, as the closure keeps them).
    fn closure_len(&self, index: &HashMap<&str, u32>, attrs: &[String]) -> usize {
        let mut known = Vec::with_capacity(attrs.len());
        let mut unknown = 0;
        for a in attrs {
            match index.get(a.as_str()) {
                Some(&i) => known.push(i),
                None => unknown += 1,
            }
        }
        let mut s = self.scratch();
        self.close(&mut s, &known);
        popcount(&s.closure) + unknown
    }

    fn index(&self) -> HashMap<&str, u32> {
        self.names
            .iter()
            .enumerate()
            .map(|(i, n)| (n.as_str(), i as u32))
            .collect()
    }
}

/// Canonical (minimal) cover.
pub fn canonical_cover(fds: &[Fd]) -> CanonicalCover {
    canonical_cover_in_blocks(fds, (crate::engine_threads() * 128).clamp(1024, 16_384))
}

/// Canonical cover, testing redundancy `block` dependencies at a time (any block size gives the same result).
fn canonical_cover_in_blocks(fds: &[Fd], block: usize) -> CanonicalCover {
    let block = block.max(1);
    if fds.is_empty() {
        return CanonicalCover {
            singleton_cover: vec![],
            grouped_cover: vec![],
            original_count: 0,
            canonical_count: 0,
            extraneous_attributes_removed: 0,
            redundant_fds_removed: 0,
        };
    }
    let mut extraneous = 0;
    let mut redundant = 0;
    let mut working: Vec<SFd> = Vec::new();
    for fd in fds {
        let lhs = sorted(dedup(fd.lhs.iter().cloned()));
        for r in fd.rhs.list() {
            if !r.is_empty() && !lhs.contains(&r) && !lhs.is_empty() {
                working.push(SFd {
                    lhs: lhs.clone(),
                    rhs: r,
                });
            }
        }
    }
    let mut seen = HashSet::new();
    working.retain(|f| seen.insert(format!("{}|{}", f.lhs.join(","), f.rhs)));
    // Keyed once per dependency: the same order as comparing with `locale_compare` pair by pair.
    working.sort_by_cached_key(|f| (js::locale_key(&lc_join(&f.lhs)), js::locale_key(&f.rhs)));

    // Extraneous left-side attributes, dependency by dependency (each reduction is seen by the later tests).
    // Until a dependency is reduced nothing changes, so for a block of dependencies the question "could one of its
    // left-side attributes go?" is answered in parallel against the state at the block's start. Those that cannot
    // are settled; at the first that can, the sequential step runs and the next block starts right after it.
    let mut imp = Implications::new(&working);
    let mut scratch = imp.scratch();
    let n = working.len();
    let threads = crate::engine_threads();
    let first = (threads * 4).min(block);
    let mut size = first;
    let mut from = 0;
    while from < n {
        let end = (from + size).min(n);
        let per = (end - from).div_ceil(threads).max(16);
        let starts: Vec<usize> = (from..end).step_by(per).collect();
        let imp_ref = &imp;
        let reducible: Vec<bool> = crate::par_map(&starts, |&lo| {
            let mut s = imp_ref.scratch();
            (lo..(lo + per).min(end))
                .map(|i| {
                    let lhs = &imp_ref.lhs[i];
                    lhs.len() > 1
                        && lhs.iter().any(|&attr| {
                            let test: Vec<u32> = lhs.iter().copied().filter(|a| *a != attr).collect();
                            imp_ref.implies(&mut s, &imp_ref.grhs, &test, imp_ref.rhs[i], None)
                        })
                })
                .collect::<Vec<bool>>()
        })
        .into_iter()
        .flatten()
        .collect();
        let mut next = end;
        for i in from..end {
            if !reducible[i - from] {
                continue;
            }
            let mut reduced = true;
            while reduced && imp.lhs[i].len() > 1 {
                reduced = false;
                let lhs = imp.lhs[i].clone();
                for &attr in &lhs {
                    let test: Vec<u32> = imp.lhs[i].iter().copied().filter(|a| *a != attr).collect();
                    if imp.implies(&mut scratch, &imp.grhs, &test, imp.rhs[i], None) {
                        imp.drop_lhs_attr(i, attr);
                        extraneous += 1;
                        reduced = true;
                        break;
                    }
                }
            }
            next = i + 1;
            break;
        }
        size = if next < end { first } else { (size * 2).min(block) };
        from = next;
    }
    for (f, lhs) in working.iter_mut().zip(&imp.lhs) {
        if f.lhs.len() != lhs.len() {
            f.lhs = lhs.iter().map(|&a| imp.names[a as usize].clone()).collect();
        }
    }
    let mut seen = HashSet::new();
    working.retain(|f| {
        if f.lhs.contains(&f.rhs) {
            return false;
        }
        seen.insert(format!("{}|{}", sorted(f.lhs.clone()).join(","), f.rhs))
    });
    // Redundant dependencies, in order: one is dropped when the others (without those already dropped) imply it.
    // Fewer dependencies never imply more. So, for a block of dependencies, two tests run in parallel against the
    // set as it stands at the block's start: one the set minus itself does not imply is kept whatever is dropped
    // before it, and one the set minus the whole block still implies is dropped whatever happens before it. Only those in between are re-tested one by one; the result is that of the sequential pass.
    let mut imp = Implications::new(&working);
    let n = working.len();
    let threads = crate::engine_threads();
    let mut scratch = imp.scratch();
    let mut start = 0;
    while start < n {
        let end = (start + block).min(n);
        let per = (end - start).div_ceil(threads).max(32);
        let starts: Vec<usize> = (start..end).step_by(per).collect();
        let imp_ref = &imp;
        // Lower bound: the whole block left out (its later members are still live at each test; leaving them out
        // too only makes the bound weaker).
        let without_block = imp.rhs_without(start..end);
        let without_block = &without_block;
        // 0: kept, 1: dropped, 2: undecided.
        let verdicts: Vec<u8> = crate::par_map(&starts, |&from| {
            let mut s = imp_ref.scratch();
            (from..(from + per).min(end))
                .map(|i| {
                    let (lhs, rhs) = (&imp_ref.lhs[i], imp_ref.rhs[i]);
                    if !imp_ref.implies(&mut s, &imp_ref.grhs, lhs, rhs, Some(i)) {
                        0
                    } else if imp_ref.implies(&mut s, without_block, lhs, rhs, None) {
                        1
                    } else {
                        2
                    }
                })
                .collect::<Vec<u8>>()
        })
        .into_iter()
        .flatten()
        .collect();
        for (k, v) in verdicts.into_iter().enumerate() {
            let i = start + k;
            let drop = match v {
                0 => false,
                1 => true,
                _ => imp.implies(&mut scratch, &imp.grhs, &imp.lhs[i], imp.rhs[i], Some(i)),
            };
            if drop {
                imp.kill(i);
                redundant += 1;
            }
        }
        start = end;
    }
    let mut alive = imp.alive.iter();
    working.retain(|_| *alive.next().unwrap_or(&true));
    let mut singleton: Vec<Fd> = working
        .iter()
        .map(|f| Fd::new(sorted(f.lhs.clone()), f.rhs.clone(), 1.0, 1.0, 0.0, 1.0))
        .collect();
    singleton.sort_by(|a, b| {
        js::locale_compare(&lc_join(&a.lhs), &lc_join(&b.lhs))
            .then_with(|| js::locale_compare(&a.rhs_name(), &b.rhs_name()))
    });
    let mut grouped: IndexMap<String, (Vec<String>, IndexSet<String>)> = IndexMap::new();
    for f in &working {
        let lhs = sorted(f.lhs.clone());
        let key = lhs.join(",");
        grouped
            .entry(key)
            .or_insert_with(|| (lhs, IndexSet::new()))
            .1
            .insert(f.rhs.clone());
    }
    let mut grouped_cover: Vec<GroupedFd> = grouped
        .into_values()
        .map(|(lhs, rhs)| GroupedFd {
            lhs,
            rhs: sorted(rhs.into_iter().collect()),
        })
        .collect();
    grouped_cover.sort_by(|a, b| js::locale_compare(&lc_join(&a.lhs), &lc_join(&b.lhs)));
    CanonicalCover {
        canonical_count: singleton.len(),
        singleton_cover: singleton,
        grouped_cover,
        original_count: fds.len(),
        extraneous_attributes_removed: extraneous,
        redundant_fds_removed: redundant,
    }
}

pub fn classify_prime(attributes: &[String], keys: &[Vec<String>]) -> (Vec<String>, Vec<String>, HashSet<String>) {
    let prime: IndexSet<String> = keys.iter().flatten().cloned().collect();
    let set: HashSet<String> = prime.iter().cloned().collect();
    let prime_attrs = sorted(prime.into_iter().collect());
    let non_prime = sorted(attributes.iter().filter(|a| !set.contains(*a)).cloned().collect());
    (prime_attrs, non_prime, set)
}

// ---------------------------------------------------------------------------
// Normal-form tests
// ---------------------------------------------------------------------------

fn violation(desc: &str, props: Value) -> Value {
    let mut m = match props {
        Value::Object(m) => m,
        _ => Map::new(),
    };
    m.insert("description".into(), Value::String(desc.into()));
    m.insert("__string".into(), Value::Bool(true));
    Value::Object(m)
}

pub fn is_1nf(rows: &Table, attributes: Option<&[String]>) -> Value {
    let attrs: Vec<String> = match attributes {
        Some(a) if !a.is_empty() => a.to_vec(),
        _ => rows.keys(),
    };
    if rows.is_empty() || attrs.is_empty() {
        return json!({"nf":"1NF","isNormalized":true,"is1NF":true,"violations":[],"violationDetails":[],
            "totalAttributes":attrs.len(),"atomicAttributes":attrs,"nonAtomicAttributes":[]});
    }
    let limit = rows.len().min(500);
    let mut non_atomic: IndexSet<String> = IndexSet::new();
    let mut violations = Vec::new();
    let mut details = Vec::new();
    for attr in &attrs {
        for r in 0..limit {
            let v = rows.get(r, attr);
            if v.is_empty_like() {
                continue;
            }
            let desc = match v {
                Cell::Json(j) if matches!(**j, Value::Array(_)) => {
                    Some(format!("Column '{attr}' contains nested array data."))
                }
                Cell::Json(_) => Some(format!("Column '{attr}' contains complex nested object data.")),
                Cell::Str(s) => {
                    let t = js::trim(s);
                    if (t.starts_with('[') && t.ends_with(']')) || (t.starts_with('{') && t.ends_with('}')) {
                        match serde_json::from_str::<Value>(t) {
                            Ok(Value::Array(_)) | Ok(Value::Object(_)) => {
                                Some(format!("Column '{attr}' contains serialized JSON arrays/objects."))
                            }
                            _ => None,
                        }
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some(desc) = desc {
                non_atomic.insert(attr.clone());
                let d = json!({"type":"1NF_NON_ATOMIC","culprit":attr,"description":desc,"sampleValue":v.to_json()});
                violations.push(violation(&desc, d.clone()));
                details.push(d);
                break;
            }
        }
    }
    let ok = details.is_empty();
    let non = sorted(non_atomic.iter().cloned().collect());
    let atomic = sorted(attrs.iter().filter(|a| !non_atomic.contains(*a)).cloned().collect());
    json!({"nf":"1NF","isNormalized":ok,"is1NF":ok,"violations":violations,"violationDetails":details,
        "totalAttributes":attrs.len(),"atomicAttributes":atomic,"nonAtomicAttributes":non})
}

pub fn is_2nf(attributes: &[String], fds: &[Fd], keys: Option<&[Vec<String>]>) -> Value {
    let keys: Vec<Vec<String>> = keys
        .map(|k| k.to_vec())
        .unwrap_or_else(|| find_candidate_keys(attributes, fds));
    let (prime, non_prime, is_prime) = classify_prime(attributes, &keys);
    let composite = keys.iter().any(|k| k.len() > 1);
    if non_prime.is_empty() || !composite {
        return json!({"nf":"2NF","isNormalized":true,"is2NF":true,"violations":[],"violationDetails":[],
            "partialDependencies":[],"primeAttributes":prime,"candidateKeys":keys});
    }
    let valid = valid_within(fds, Some(attributes), true);
    let (mut violations, mut details, mut partial) = (vec![], vec![], vec![]);
    for fd in &valid {
        if is_prime.contains(&fd.rhs) {
            continue;
        }
        for key in &keys {
            if !fd.lhs.is_empty() && fd.lhs.len() < key.len() && fd.lhs.iter().all(|a| key.contains(a)) {
                let desc = format!(
                    "Partial dependency: Non-prime attribute '{}' depends on {{{}}}, which is a proper subset of candidate key {{{}}}.",
                    fd.rhs,
                    fd.lhs.join(", "),
                    key.join(", ")
                );
                violations.push(violation(
                    &desc,
                    json!({"lhs":fd.lhs,"rhs":fd.rhs,"candidateKey":key,"type":"2NF_PARTIAL_DEPENDENCY"}),
                ));
                details.push(json!({"type":"2NF_PARTIAL_DEPENDENCY","culprit":format!("{{{}}} -> {}", fd.lhs.join(", "), fd.rhs),
                    "description":desc,"culpritFD":{"lhs":fd.lhs,"rhs":fd.rhs},"candidateKey":key,"attributes":[fd.rhs]}));
                partial.push(json!({"lhs":fd.lhs,"rhs":fd.rhs,"candidateKey":key,"description":desc}));
                break;
            }
        }
    }
    let ok = details.is_empty();
    json!({"nf":"2NF","isNormalized":ok,"is2NF":ok,"violations":violations,"violationDetails":details,
        "partialDependencies":partial,"primeAttributes":prime,"candidateKeys":keys})
}

pub fn is_3nf(attributes: &[String], fds: &[Fd], keys: Option<&[Vec<String>]>) -> Value {
    let keys: Vec<Vec<String>> = keys
        .map(|k| k.to_vec())
        .unwrap_or_else(|| find_candidate_keys(attributes, fds));
    let (prime, _, is_prime) = classify_prime(attributes, &keys);
    let r2 = is_2nf(attributes, fds, Some(&keys));
    if r2["isNormalized"] == Value::Bool(false) {
        let mut v = vec![Value::String("Relation violates 2NF.".into())];
        v.extend(r2["violations"].as_array().cloned().unwrap_or_default());
        return json!({"nf":"3NF","isNormalized":false,"is3NF":false,"violations":v,"violationDetails":r2["violationDetails"],
            "transitiveDependencies":r2["partialDependencies"],"primeAttributes":prime,"candidateKeys":keys});
    }
    let valid = valid_within(fds, Some(attributes), true);
    let (mut violations, mut details, mut trans) = (vec![], vec![], vec![]);
    for fd in &valid {
        if closure(&fd.lhs, &valid).len() == attributes.len() || is_prime.contains(&fd.rhs) {
            continue;
        }
        let desc = format!(
            "Transitive dependency: {{{}}} -> {} violates 3NF (determinant is not a superkey and '{}' is non-prime).",
            fd.lhs.join(", "),
            fd.rhs,
            fd.rhs
        );
        violations.push(violation(
            &desc,
            json!({"lhs":fd.lhs,"rhs":fd.rhs,"type":"3NF_TRANSITIVE_DEPENDENCY"}),
        ));
        details.push(
            json!({"type":"3NF_TRANSITIVE_DEPENDENCY","culprit":format!("{{{}}} -> {}", fd.lhs.join(", "), fd.rhs),
            "description":desc,"culpritFD":{"lhs":fd.lhs,"rhs":fd.rhs},"attributes":[fd.rhs]}),
        );
        trans.push(json!({"lhs":fd.lhs,"rhs":fd.rhs,"description":desc}));
    }
    let ok = details.is_empty();
    json!({"nf":"3NF","isNormalized":ok,"is3NF":ok,"violations":violations,"violationDetails":details,
        "transitiveDependencies":trans,"primeAttributes":prime,"candidateKeys":keys})
}

pub fn is_bcnf(attributes: &[String], fds: &[Fd], keys: Option<&[Vec<String>]>) -> Value {
    let keys: Vec<Vec<String>> = keys
        .map(|k| k.to_vec())
        .unwrap_or_else(|| find_candidate_keys(attributes, fds));
    let (prime, _, _) = classify_prime(attributes, &keys);
    let valid = valid_within(fds, Some(attributes), true);
    let (mut violations, mut details) = (vec![], vec![]);
    for fd in &valid {
        if closure(&fd.lhs, &valid).len() != attributes.len() {
            let desc = format!(
                "BCNF violation: {{{}}} -> {} determinant is not a superkey.",
                fd.lhs.join(", "),
                fd.rhs
            );
            violations.push(violation(
                &desc,
                json!({"lhs":fd.lhs,"rhs":fd.rhs,"type":"BCNF_NON_SUPERKEY_DETERMINANT"}),
            ));
            details.push(json!({"type":"BCNF_NON_SUPERKEY_DETERMINANT","culprit":format!("{{{}}} -> {}", fd.lhs.join(", "), fd.rhs),
                "description":desc,"culpritFD":{"lhs":fd.lhs,"rhs":fd.rhs},"attributes":[fd.rhs]}));
        }
    }
    let ok = details.is_empty();
    json!({"nf":"BCNF","isNormalized":ok,"isBCNF":ok,"violations":violations,"violationDetails":details,
        "primeAttributes":prime,"candidateKeys":keys})
}

pub fn is_bcnf_ok(attributes: &[String], fds: &[Fd]) -> bool {
    let valid = valid_within(fds, Some(attributes), true);
    if valid.is_empty() {
        return true;
    }
    // Every left side must reach all the attributes; dependencies sharing a left side are tested once.
    let imp = Implications::new(&valid);
    let mut s = imp.scratch();
    imp.group_lhs().iter().all(|lhs| {
        imp.close(&mut s, lhs);
        popcount(&s.closure) == attributes.len()
    })
}

fn popcount(bits: &[u64]) -> usize {
    bits.iter().map(|w| w.count_ones() as usize).sum()
}

pub fn determine_normal_form(attributes: &[String], fds: &[Fd], rows: &Table, keys: Option<&[Vec<String>]>) -> Value {
    let r1 = is_1nf(rows, Some(attributes));
    let r2 = is_2nf(attributes, fds, keys);
    let r3 = is_3nf(attributes, fds, keys);
    let rb = is_bcnf(attributes, fds, keys);
    let ok = |v: &Value| v["isNormalized"] == Value::Bool(true);
    let mut highest = "UNNORMALIZED";
    if ok(&r1) {
        highest = "1NF";
        if ok(&r2) {
            highest = "2NF";
            if ok(&r3) {
                highest = "3NF";
                if ok(&rb) {
                    highest = "BCNF";
                }
            }
        }
    }
    json!({"highestNormalForm":highest,"details":{"1NF":r1,"2NF":r2,"3NF":r3,"BCNF":rb}})
}

pub fn has_atomic_violations(value: &str) -> bool {
    if value.is_empty() {
        return false;
    }
    if re!(r"^\s*\[.*\]\s*$").is_match(value) || re!(r"^\s*\{.*\}\s*$").is_match(value) {
        if let Ok(v) = serde_json::from_str::<Value>(value) {
            if v.is_array() || v.is_object() || v.is_null() {
                return true;
            }
        }
    }
    re!(r";\s*[^;]").is_match(value) || re!(r"\|\s*[^|]").is_match(value)
}

// ---------------------------------------------------------------------------
// Relation data helpers
// ---------------------------------------------------------------------------

/// Distinct projection of `data` onto `attributes` (`row[attr] ?? ''`).
/// Uses hash-bucket row-index deduplication so wide/large relations avoid per-row `Vec<Cow<str>>` heap keys.
pub fn extract_relation_data(data: &Table, attributes: &[String]) -> Table {
    let cols: Vec<Option<usize>> = attributes.iter().map(|a| data.col(a)).collect();
    let mut out = Table::with_columns(attributes);
    let out_idx: Vec<usize> = attributes.iter().map(|a| out.col(a).unwrap_or(0)).collect();
    let mut buckets: HashMap<u64, Vec<usize>> = HashMap::with_capacity(data.len().min(65_536));
    for r in 0..data.len() {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for &c in &cols {
            let s = data.get_idx(r, c).text_or_empty();
            for &byte in s.as_bytes() {
                h = (h ^ byte as u64).wrapping_mul(0x0000_0100_0000_01b3);
            }
            h = (h ^ 0xff).wrapping_mul(0x0000_0100_0000_01b3);
        }
        let bucket = buckets.entry(h).or_default();
        let dup = bucket.iter().any(|&prev| {
            cols.iter()
                .all(|&c| data.get_idx(prev, c).text_or_empty() == data.get_idx(r, c).text_or_empty())
        });
        if !dup {
            bucket.push(r);
            let mut cells = vec![Cell::Absent; out.columns_raw().len()];
            for (&c, &o) in cols.iter().zip(&out_idx) {
                let v = data.get_idx(r, c);
                cells[o] = if v.is_nullish() { Cell::str("") } else { v.clone() };
            }
            out.push_row(cells);
        }
    }
    out
}

/// Legacy per-column type guess used for relation metadata.
pub fn legacy_infer_data_type(values: &[&Cell]) -> String {
    if values.is_empty() {
        return "string".into();
    }
    let sample = &values[..values.len().min(20)];
    let text: Vec<String> = sample.iter().map(|v| v.js_string()).collect();
    if text
        .iter()
        .all(|t| re!(r"(?i)^(true|false|yes|no|y|n|0|1|on|off)$").is_match(t))
    {
        return "boolean".into();
    }
    let numeric = sample.iter().zip(&text).all(|(v, t)| match v {
        Cell::Num(n) => !n.is_nan(),
        Cell::Bool(_) => false,
        _ => !js::is_nan_str(t) && !js::parse_float(t).is_nan(),
    });
    if numeric {
        return if text.iter().any(|t| t.contains('.')) {
            "decimal"
        } else {
            "integer"
        }
        .into();
    }
    // The strict calendar check the profiler uses, not JavaScript's lenient Date.parse (which reads "S001" as 2001).
    if text.iter().all(|t| crate::data_utils::is_date_value(js::trim(t))) {
        return "date".into();
    }
    "string".into()
}

pub fn infer_attribute_types(data: &Table, attributes: &[String]) -> IndexMap<String, String> {
    let n = data.len().min(50);
    let mut out = IndexMap::new();
    for a in attributes {
        let c = data.col(a);
        let vals: Vec<&Cell> = (0..n).map(|r| data.get_idx(r, c)).filter(|v| !v.is_nullish()).collect();
        out.insert(a.clone(), legacy_infer_data_type(&vals));
    }
    out
}

pub fn make_relation(name: String, attrs: Vec<String>, pk: Vec<String>, rows: Table, source: &str) -> Relation {
    let types = infer_attribute_types(&rows, &attrs);
    Relation {
        name,
        metadata: Metadata {
            row_count: rows.len() as f64,
            attribute_types: types,
        },
        attributes: attrs,
        primary_key: pk,
        rows,
        source_type: Some(source.into()),
        ..Default::default()
    }
}

fn analyze_cardinality(source_rows: &Table, target_pk: &[String], target_has_rows: bool) -> String {
    if source_rows.is_empty() || !target_has_rows {
        return "1:N".into();
    }
    let cols: Vec<Option<usize>> = target_pk.iter().map(|a| source_rows.col(a)).collect();
    let mut counts: HashMap<Vec<std::borrow::Cow<'_, str>>, usize> = HashMap::new();
    for r in 0..source_rows.len() {
        let key: Vec<std::borrow::Cow<'_, str>> = cols
            .iter()
            .map(|&c| {
                let v = source_rows.get_idx(r, c);
                if v.truthy() {
                    v.text()
                } else {
                    std::borrow::Cow::Borrowed("")
                }
            })
            .collect();
        // `parts.join('||').trim() !== ''`
        if key.iter().all(|k| js::trim(k).is_empty()) && key.len() <= 1 {
            continue;
        }
        *counts.entry(key).or_insert(0) += 1;
    }
    if counts.is_empty() {
        return "1:N".into();
    }
    let max = counts.values().copied().max().unwrap_or(0);
    let avg = counts.values().sum::<usize>() as f64 / counts.len() as f64;
    if max == 1 && avg == 1.0 {
        "1:1".into()
    } else if max > 1 {
        "1:N".into()
    } else {
        "N:M".into()
    }
}

/// Foreign keys between relations of one decomposition: R references S when S's key lies in R.
pub fn establish_foreign_keys(relations: &mut [Relation]) {
    let mut all_fks: Vec<Vec<ForeignKey>> = Vec::with_capacity(relations.len());
    for (i, rel) in relations.iter().enumerate() {
        let mut fks = Vec::new();
        for (j, other) in relations.iter().enumerate() {
            if i == j {
                continue;
            }
            let pk_in = other.primary_key.iter().all(|a| rel.attributes.contains(a));
            let same_pk = rel.primary_key.len() == other.primary_key.len()
                && rel.primary_key.iter().all(|a| other.primary_key.contains(a));
            if pk_in && !same_pk {
                fks.push(ForeignKey {
                    attributes: other.primary_key.clone(),
                    references: other.name.clone(),
                    referenced_key: other.primary_key.clone(),
                    cardinality: Some(analyze_cardinality(
                        &rel.rows,
                        &other.primary_key,
                        !other.rows.is_empty(),
                    )),
                });
            }
        }
        all_fks.push(fks);
    }
    for (rel, fks) in relations.iter_mut().zip(all_fks) {
        rel.foreign_keys = fks;
    }
}

// ---------------------------------------------------------------------------
// Decompositions
// ---------------------------------------------------------------------------

/// 1NF: non-destructive copy, or unnest of repeating groups.
pub fn apply_1nf(data: &Table, unnest: Option<(&[String], Option<&str>)>) -> Table {
    if data.is_empty() {
        return Table::new();
    }
    if let Some((cols, delimiter)) = unnest {
        if !cols.is_empty() {
            let mut current = data.clone();
            for col in cols {
                let mut next = Table::new();
                for c in current.columns_raw() {
                    next.col_index_or_add(c);
                }
                let ci = next.col_index_or_add(col);
                for r in 0..current.len() {
                    let v = current.get(r, col).clone();
                    let items: Vec<Cell> = match &v {
                        Cell::Json(j) => match &**j {
                            Value::Array(a) => a.iter().cloned().map(Cell::from_json).collect(),
                            _ => vec![],
                        },
                        Cell::Str(s) => match serde_json::from_str::<Value>(s) {
                            Ok(Value::Array(a)) => a.into_iter().map(Cell::from_json).collect(),
                            Ok(_) => vec![],
                            Err(_) => {
                                let parts: Vec<&str> = match delimiter {
                                    Some(d) => s.split(d).collect(),
                                    None => re!(r"[;|]").split(s).collect(),
                                };
                                parts
                                    .into_iter()
                                    .map(js::trim)
                                    .filter(|x| !x.is_empty())
                                    .map(Cell::str)
                                    .collect()
                            }
                        },
                        _ => vec![],
                    };
                    let mut base = current.rows[r].clone();
                    base.resize(next.columns_raw().len(), Cell::Absent);
                    if items.len() > 1 {
                        for it in items {
                            let mut row = base.clone();
                            row[ci] = it;
                            next.push_row(row);
                        }
                    } else {
                        next.push_row(base);
                    }
                }
                current = next;
            }
            return current;
        }
    }
    data.clone()
}

pub fn apply_2nf(data: &Table, fds: &[Fd]) -> Vec<Relation> {
    apply_2nf_preferring(data, fds, None)
}

/// Candidate keys with `preferred` (the key chosen for the table) moved to the front, so it becomes the
/// primary key of the relation that holds it rather than whichever key sorts first by name.
pub fn keys_preferring(keys: &[Vec<String>], preferred: Option<&[String]>) -> Vec<Vec<String>> {
    let mut out = keys.to_vec();
    if let Some(p) = preferred {
        if let Some(i) = out
            .iter()
            .position(|k| k.len() == p.len() && k.iter().all(|a| p.contains(a)))
        {
            let k = out.remove(i);
            out.insert(0, k);
        }
    }
    out
}

/// 2NF with the table's chosen key as the primary key where it is a candidate key.
pub fn apply_2nf_preferring(data: &Table, fds: &[Fd], preferred: Option<&[String]>) -> Vec<Relation> {
    if data.is_empty() {
        return vec![];
    }
    let attributes = data.keys();
    let keys = keys_preferring(&find_keys(&attributes, fds).candidate_keys, preferred);
    if keys.is_empty() {
        return vec![make_relation(
            new_relation_id(),
            attributes.clone(),
            attributes[..1.min(attributes.len())].to_vec(),
            data.clone(),
            "2NF_Fallback",
        )];
    }
    let pk = keys[0].clone();
    let (prime, _, _) = classify_prime(&attributes, &keys);
    let partial: Vec<&Fd> = fds
        .iter()
        .filter(|fd| {
            let proper = keys
                .iter()
                .any(|k| !fd.lhs.is_empty() && fd.lhs.len() < k.len() && fd.lhs.iter().all(|a| k.contains(a)));
            proper && !prime.contains(&fd.rhs_name())
        })
        .collect();
    if partial.is_empty() {
        return vec![make_relation(new_relation_id(), attributes, pk, data.clone(), "2NF")];
    }
    let mut rels = Vec::new();
    for fd in &partial {
        let attrs = dedup(fd.lhs.iter().cloned().chain([fd.rhs_name()]));
        let rows = extract_relation_data(data, &attrs);
        let mut r = make_relation(new_relation_id(), attrs, fd.lhs.clone(), rows, "2NF_PartialDependency");
        r.original_fd = Some(OriginalFd {
            lhs: fd.lhs.clone(),
            rhs: fd.rhs_name(),
            confidence: fd.conf(),
        });
        rels.push(r);
    }
    let used: HashSet<String> = partial
        .iter()
        .flat_map(|fd| fd.lhs.iter().cloned().chain([fd.rhs_name()]))
        .collect();
    let remaining: Vec<String> = attributes
        .iter()
        .filter(|a| !used.contains(*a) || pk.contains(a))
        .cloned()
        .collect();
    if !remaining.is_empty() {
        let rows = extract_relation_data(data, &remaining);
        rels.push(make_relation(new_relation_id(), remaining, pk, rows, "2NF_Main"));
    }
    rels
}

pub fn apply_3nf(relations: &[Relation], fds: &[Fd]) -> Vec<Relation> {
    let mut out = Vec::new();
    for rel in relations {
        let attrs = rel.attributes.clone();
        let rel_fds: Vec<Fd> = fds
            .iter()
            .filter(|fd| {
                !fd.lhs.is_empty() && fd.lhs.iter().all(|a| attrs.contains(a)) && attrs.contains(&fd.rhs_name())
            })
            .cloned()
            .collect();
        let mut keys = find_candidate_keys(&attrs, &rel_fds);
        if keys.is_empty() && !rel.primary_key.is_empty() {
            keys = vec![rel.primary_key.clone()];
        }
        let (_, _, is_prime) = classify_prime(&attrs, &keys);
        let rel_s = singletons(&rel_fds);
        let mut violations: IndexMap<String, (Vec<String>, IndexSet<String>)> = IndexMap::new();
        for fd in &rel_fds {
            let rhs = fd.rhs_name();
            if fd.lhs.contains(&rhs) || closure(&fd.lhs, &rel_s).len() == attrs.len() || is_prime.contains(&rhs) {
                continue;
            }
            let lhs = sorted(fd.lhs.clone());
            violations
                .entry(lhs.join(","))
                .or_insert_with(|| (lhs, IndexSet::new()))
                .1
                .insert(rhs);
        }
        if violations.is_empty() {
            out.push(rel.clone());
            continue;
        }
        let mut decomposed = Vec::new();
        let mut all_rhs: HashSet<String> = HashSet::new();
        for (lhs, rhs) in violations.values() {
            all_rhs.extend(rhs.iter().cloned());
            let dattrs = sorted(dedup(lhs.iter().cloned().chain(rhs.iter().cloned())));
            let rows = extract_relation_data(&rel.rows, &dattrs);
            decomposed.push(make_relation(
                new_relation_id(),
                dattrs,
                lhs.clone(),
                rows,
                "3NF_Decomposed",
            ));
        }
        let residual: Vec<String> = attrs.iter().filter(|a| !all_rhs.contains(*a)).cloned().collect();
        let rpk: Vec<String> = rel
            .primary_key
            .iter()
            .filter(|a| residual.contains(a))
            .cloned()
            .collect();
        let eff = if rpk.is_empty() { residual.clone() } else { rpk };
        let rrows = extract_relation_data(&rel.rows, &residual);
        let mut fks = Vec::new();
        for d in &decomposed {
            if d.primary_key.iter().all(|a| residual.contains(a)) {
                fks.push(ForeignKey {
                    attributes: d.primary_key.clone(),
                    references: d.name.clone(),
                    referenced_key: d.primary_key.clone(),
                    cardinality: Some(analyze_cardinality(&rrows, &d.primary_key, !d.rows.is_empty())),
                });
            }
        }
        let mut r = make_relation(new_relation_id(), residual, eff, rrows, "3NF_Residual");
        r.foreign_keys = fks;
        out.extend(decomposed);
        out.push(r);
    }
    out
}

/// Bernstein 3NF synthesis.
pub fn synthesize_3nf(
    fds: &[Fd],
    candidate_keys: &[Vec<String>],
    data: &Table,
    all_attributes: Option<&[String]>,
) -> Vec<Relation> {
    let attributes: Vec<String> = match all_attributes {
        Some(a) if !a.is_empty() => a.to_vec(),
        _ if !data.is_empty() => data.keys(),
        _ => dedup(
            fds.iter()
                .flat_map(|f| f.lhs.iter().cloned().chain([f.rhs_name()]))
                .chain(candidate_keys.iter().flatten().cloned()),
        ),
    };
    if attributes.is_empty() {
        return vec![];
    }
    if fds.is_empty() {
        let pk = candidate_keys.first().cloned().unwrap_or_else(|| attributes.clone());
        let rows = extract_relation_data(data, &attributes);
        let types = infer_attribute_types(data, &attributes);
        return vec![Relation {
            name: new_relation_id(),
            attributes: attributes.clone(),
            primary_key: pk,
            rows,
            source_type: Some("3NF_Universal".into()),
            metadata: Metadata {
                row_count: data.len() as f64,
                attribute_types: types,
            },
            ..Default::default()
        }];
    }
    let cc = canonical_cover(fds);
    let mut keys: Vec<Vec<String>> = if !candidate_keys.is_empty() {
        candidate_keys.to_vec()
    } else {
        find_candidate_keys(&attributes, &cc.singleton_cover)
    };
    if keys.is_empty() {
        keys = vec![attributes.clone()];
    }
    // Prune redundant attribute sets BEFORE projecting row data (avoids materializing and discarding
    // dozens of large intermediate tables on wide inputs) while preserving exact relation ID numbering.
    let candidates: Vec<(String, Vec<String>, Vec<String>, OriginalFd)> = cc
        .grouped_cover
        .iter()
        .map(|g| {
            let attrs = sorted(dedup(g.lhs.iter().cloned().chain(g.rhs.iter().cloned())));
            let pk = sorted(g.lhs.clone());
            let fd = OriginalFd {
                lhs: g.lhs.clone(),
                rhs: g.rhs.join(", "),
                confidence: 1.0,
            };
            (new_relation_id(), attrs, pk, fd)
        })
        .collect();
    let rank_pk = |pk: &[String]| -> usize {
        keys.iter()
            .position(|k| k.len() == pk.len() && k.iter().all(|a| pk.contains(a)))
            .unwrap_or(usize::MAX)
    };
    let mut keep = Vec::new();
    for i in 0..candidates.len() {
        let (_, r1_attrs, r1_pk, _) = &candidates[i];
        let redundant = candidates.iter().enumerate().any(|(j, (_, r2_attrs, r2_pk, _))| {
            if i == j || !r1_attrs.iter().all(|a| r2_attrs.contains(a)) {
                return false;
            }
            if r2_attrs.len() > r1_attrs.len() {
                return true;
            }
            if r2_attrs.len() == r1_attrs.len() {
                let (a, b) = (rank_pk(r2_pk), rank_pk(r1_pk));
                if a != b {
                    return a < b;
                }
                return j < i;
            }
            false
        });
        if !redundant {
            keep.push(i);
        }
    }
    let kept_attrs: Vec<&Vec<String>> = keep.iter().map(|&i| &candidates[i].1).collect();
    let kept_rows: Vec<Table> = crate::par_map(&kept_attrs, |attrs| extract_relation_data(data, attrs));
    let mut non: Vec<Relation> = keep
        .into_iter()
        .zip(kept_rows)
        .map(|(i, rows)| {
            let (id, attrs, pk, orig_fd) = &candidates[i];
            let mut r = make_relation(id.clone(), attrs.clone(), pk.clone(), rows, "3NF_Synthesized");
            r.original_fd = Some(orig_fd.clone());
            r
        })
        .collect();
    for rel in &mut non {
        let current = keys
            .iter()
            .position(|k| k.len() == rel.primary_key.len() && k.iter().all(|a| rel.primary_key.contains(a)));
        let Some(current) = current else { continue };
        if current == 0 {
            continue;
        }
        if let Some(better) = keys.iter().position(|k| k.iter().all(|a| rel.attributes.contains(a))) {
            if better < current {
                rel.primary_key = sorted(keys[better].clone());
            }
        }
    }
    let has_key = keys
        .iter()
        .any(|k| non.iter().any(|r| k.iter().all(|a| r.attributes.contains(a))));
    if !has_key {
        let mut key = keys[0].clone();
        for k in &keys {
            if k.len() < key.len() {
                key = k.clone();
            }
        }
        let rows = extract_relation_data(data, &key);
        let types = infer_attribute_types(&rows, &key);
        non.push(Relation {
            name: new_relation_id(),
            attributes: sorted(key.clone()),
            primary_key: sorted(key),
            metadata: Metadata {
                row_count: rows.len() as f64,
                attribute_types: types,
            },
            rows,
            source_type: Some("3NF_CandidateKey_Lossless".into()),
            ..Default::default()
        });
    }
    let covered: HashSet<String> = non.iter().flat_map(|r| r.attributes.iter().cloned()).collect();
    let missing: Vec<String> = attributes.iter().filter(|a| !covered.contains(*a)).cloned().collect();
    if !missing.is_empty() {
        let rows = extract_relation_data(data, &missing);
        let types = infer_attribute_types(&rows, &missing);
        non.push(Relation {
            name: new_relation_id(),
            attributes: sorted(missing.clone()),
            primary_key: sorted(missing),
            metadata: Metadata {
                row_count: rows.len() as f64,
                attribute_types: types,
            },
            rows,
            source_type: Some("3NF_IndependentAttributes".into()),
            ..Default::default()
        });
    }
    prefer_identifier_keys(&mut non, &keys, &cc.singleton_cover);
    refer_by_identifier(&mut non, data, &cc.singleton_cover);
    establish_foreign_keys(&mut non);
    non
}

/// In a relation whose key is one column, another column that determines it is an equally valid key (a city's
/// code, name and population can all identify it). The most identifier-like one (`*_id`, then `*_code`, `*_no`,
/// …) becomes the primary key, so the schema reads `city_code` rather than whichever column the cover listed
/// first. Keys chosen for the table itself are left as they are.
fn prefer_identifier_keys(relations: &mut [Relation], table_keys: &[Vec<String>], cover: &[Fd]) {
    let fds = singletons(cover);
    for rel in relations.iter_mut() {
        if rel.primary_key.len() != 1 || table_keys.iter().any(|k| k == &rel.primary_key) {
            continue;
        }
        let current = rel.primary_key[0].clone();
        let score = |c: &str| crate::keys::looks_like_identifier(c);
        let best = rel
            .attributes
            .iter()
            .filter(|a| **a != current && score(a) > score(&current))
            .filter(|a| closure(std::slice::from_ref(*a), &fds).contains(&current))
            .max_by_key(|a| score(a));
        if let Some(b) = best {
            rel.primary_key = vec![b.clone()];
        }
    }
}

/// When customer names happen to be unique, a name and a customer id determine each other, and the cover may keep
/// `order_id -> customer_name`: the order then has no reference to the customer. A non-key column that is equivalent to
/// the identifier another relation is keyed by is replaced by that identifier. The two determine each other, so the
/// join stays lossless and no dependency is lost.
fn refer_by_identifier(relations: &mut [Relation], data: &Table, cover: &[Fd]) {
    let score = |c: &str| crate::keys::looks_like_identifier(c);
    let keyed: Vec<(String, Vec<String>)> = relations
        .iter()
        .filter(|r| r.primary_key.len() == 1 && score(&r.primary_key[0]) > 0)
        .map(|r| (r.primary_key[0].clone(), r.attributes.clone()))
        .collect();
    if keyed.is_empty() {
        return;
    }
    let fds = singletons(cover);
    for rel in relations.iter_mut() {
        let mut changed = false;
        for i in 0..rel.attributes.len() {
            let name = rel.attributes[i].clone();
            if rel.primary_key.contains(&name) {
                continue;
            }
            let id = keyed.iter().find(|(id, attributes)| {
                score(id) > score(&name)
                    && attributes.contains(&name)
                    && !rel.attributes.contains(id)
                    && closure(std::slice::from_ref(&name), &fds).contains(id)
            });
            if let Some((id, _)) = id {
                rel.attributes[i] = id.clone();
                if let Some(fd) = &mut rel.original_fd {
                    let rhs = fd.rhs.split(", ").map(|c| if c == name { id.as_str() } else { c });
                    fd.rhs = rhs.collect::<Vec<_>>().join(", ");
                }
                changed = true;
            }
        }
        if changed {
            rel.attributes = sorted(std::mem::take(&mut rel.attributes));
            rel.rows = extract_relation_data(data, &rel.attributes);
            rel.metadata = Metadata {
                row_count: rel.rows.len() as f64,
                attribute_types: infer_attribute_types(&rel.rows, &rel.attributes),
            };
        }
    }
}

fn build_bcnf_relation(name: String, attributes: &[String], fds: &[Fd], rows: &Table) -> Relation {
    let keys = find_candidate_keys(attributes, fds);
    let pk = keys
        .first()
        .cloned()
        .unwrap_or_else(|| attributes.first().cloned().into_iter().collect());
    let projected = extract_relation_data(rows, attributes);
    let types = infer_attribute_types(&projected, attributes);
    Relation {
        name,
        attributes: sorted(attributes.to_vec()),
        primary_key: sorted(pk),
        metadata: Metadata {
            row_count: projected.len() as f64,
            attribute_types: types,
        },
        rows: projected,
        source_type: Some("BCNF_Decomposed".into()),
        ..Default::default()
    }
}

fn prune_redundant(relations: Vec<Relation>) -> Vec<Relation> {
    let mut sorted_rels = relations;
    sorted_rels.sort_by_key(|r| std::cmp::Reverse(r.attributes.len()));
    let mut retained: Vec<Relation> = Vec::new();
    for rel in sorted_rels {
        if !retained
            .iter()
            .any(|o| rel.attributes.iter().all(|a| o.attributes.contains(a)))
        {
            retained.push(rel);
        }
    }
    retained.reverse();
    retained
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BcnfStep {
    pub source_relation: String,
    #[serde(rename = "violatingFD")]
    pub violating_fd: GroupedFd,
    pub decomposed_relations: (String, String),
}

pub struct BcnfResult {
    pub relations: Vec<Relation>,
    pub is_lossless: bool,
    pub preservation: Preservation,
    pub steps: Vec<BcnfStep>,
}

/// BCNF decomposition of one relation (or attribute list with data).
pub fn decompose_bcnf_detailed(attributes: &[String], rows: &Table, base_name: &str, fds: &[Fd]) -> BcnfResult {
    let (fin, steps) = bcnf_split(attributes, rows, base_name, fds);
    let is_lossless = chase(&fin, fds).is_lossless;
    let preservation = dependency_preservation(&fin, fds);
    BcnfResult {
        relations: fin,
        is_lossless,
        preservation,
        steps,
    }
}

/// Combinations of `0..n` of one size, in the order `subsets` lists them, a batch at a time.
struct Combinations {
    n: usize,
    idx: Vec<usize>,
    done: bool,
}

impl Combinations {
    fn new(n: usize, size: usize) -> Self {
        Combinations {
            n,
            idx: (0..size).collect(),
            done: size == 0 || size > n,
        }
    }

    fn next_batch(&mut self, max: usize) -> Vec<Vec<usize>> {
        let mut out = Vec::new();
        let size = self.idx.len();
        while !self.done && out.len() < max {
            out.push(self.idx.clone());
            let mut i = size as isize - 1;
            while i >= 0 && self.idx[i as usize] == self.n - size + i as usize {
                i -= 1;
            }
            if i < 0 {
                self.done = true;
            } else {
                self.idx[i as usize] += 1;
                for j in i as usize + 1..size {
                    self.idx[j] = self.idx[j - 1] + 1;
                }
            }
        }
        out
    }
}

/// BCNF decomposition (relations with foreign keys, and the steps), without the lossless and preservation checks.
///
/// Closures run on interned bitsets with dependencies grouped by left side: each distinct left side is closed
/// once, and the search for a violating attribute subset tests its candidates in parallel (the first one in the
/// sequential order wins). The attributes a violation determines keep the order `closure` gives them.
fn bcnf_split(attributes: &[String], rows: &Table, base_name: &str, fds: &[Fd]) -> (Vec<Relation>, Vec<BcnfStep>) {
    let valid: Vec<SFd> = {
        let mut v = Vec::new();
        for fd in fds {
            if fd.lhs.is_empty() {
                continue;
            }
            for r in fd.rhs.list() {
                if !r.is_empty() && !fd.lhs.contains(&r) {
                    v.push(SFd {
                        lhs: fd.lhs.clone(),
                        rhs: r,
                    });
                }
            }
        }
        v
    };
    let valid_fds: Vec<Fd> = valid
        .iter()
        .map(|s| Fd {
            lhs: s.lhs.clone(),
            rhs: Rhs::One(s.rhs.clone()),
            ..Default::default()
        })
        .collect();
    let imp = Implications::new(&valid);
    let w = imp.words;
    let index = imp.index();
    let group_closure: Vec<Vec<u64>> = crate::par_map(&imp.group_lhs(), |lhs| {
        let mut s = imp.scratch();
        imp.close(&mut s, lhs);
        s.closure
    });
    let bits_of = |attrs: &[String]| -> Vec<u64> {
        let mut b = vec![0u64; w];
        for a in attrs {
            if let Some(&i) = index.get(a.as_str()) {
                b[i as usize / 64] |= 1 << (i % 64);
            }
        }
        b
    };
    let has = |bits: &[u64], i: u32| bits[i as usize / 64] & (1 << (i % 64)) != 0;
    // Attributes of `cur` outside `start` that `start` determines, in the order `closure(start, &valid)` adds them.
    let determined = |start: &[String], cur: &[String]| -> Vec<String> {
        let mut c = bits_of(start);
        let mut order: Vec<u32> = Vec::new();
        let mut changed = true;
        while changed {
            changed = false;
            for (lhs, &r) in imp.lhs.iter().zip(&imp.rhs) {
                if lhs.iter().all(|&a| has(&c, a)) && !has(&c, r) {
                    c[r as usize / 64] |= 1 << (r % 64);
                    order.push(r);
                    changed = true;
                }
            }
        }
        order
            .into_iter()
            .map(|i| &imp.names[i as usize])
            .filter(|a| cur.contains(a) && !start.contains(a))
            .cloned()
            .collect()
    };
    // How many attributes of `cur` (bits) outside `own` the closure `clos` adds.
    let gained = |clos: &[u64], cur: &[u64], own: &[u64]| -> usize {
        (0..w).map(|k| (clos[k] & cur[k] & !own[k]).count_ones() as usize).sum()
    };

    let mut queue: std::collections::VecDeque<(String, Vec<String>, Table)> = std::collections::VecDeque::new();
    queue.push_back((
        base_name.to_string(),
        sorted(dedup(attributes.iter().cloned())),
        rows.clone(),
    ));
    let mut done = Vec::new();
    let mut steps = Vec::new();
    while let Some((name, cur, crow)) = queue.pop_front() {
        if cur.len() <= 2 {
            done.push(build_bcnf_relation(name, &cur, &valid_fds, &crow));
            continue;
        }
        let cur_bits = bits_of(&cur);
        let mut violation: Option<(Vec<String>, Vec<String>)> = None;
        for (k, fd) in valid.iter().enumerate() {
            let g = imp.group_of[k];
            let lhs_bits = &imp.glhs[g * w..(g + 1) * w];
            if lhs_bits.iter().zip(&cur_bits).any(|(l, c)| l & !c != 0) || !has(&cur_bits, imp.rhs[k]) {
                continue;
            }
            let det = gained(&group_closure[g], &cur_bits, lhs_bits);
            if det > 0 && fd.lhs.len() + det < cur.len() {
                violation = Some((fd.lhs.clone(), determined(&fd.lhs, &cur)));
                break;
            }
        }
        if violation.is_none() {
            let max = (cur.len() - 1).min(3);
            let ids: Vec<Option<u32>> = cur.iter().map(|a| index.get(a.as_str()).copied()).collect();
            'outer: for size in 1..=max {
                let mut combos = Combinations::new(cur.len(), size);
                loop {
                    let batch = combos.next_batch(1 << 15);
                    if batch.is_empty() {
                        break;
                    }
                    let per = batch.len().div_ceil(crate::engine_threads() * 4).max(256);
                    let starts: Vec<usize> = (0..batch.len()).step_by(per).collect();
                    let first = crate::par_map(&starts, |&lo| {
                        let mut s = imp.scratch();
                        let mut own = vec![0u64; w];
                        (lo..(lo + per).min(batch.len())).find(|&j| {
                            let members: Vec<u32> = batch[j].iter().filter_map(|&i| ids[i]).collect();
                            own.iter_mut().for_each(|x| *x = 0);
                            for &i in &members {
                                own[i as usize / 64] |= 1 << (i % 64);
                            }
                            imp.close(&mut s, &members);
                            let det = gained(&s.closure, &cur_bits, &own);
                            det > 0 && size + det < cur.len()
                        })
                    })
                    .into_iter()
                    .flatten()
                    .min();
                    if let Some(j) = first {
                        let subset: Vec<String> = batch[j].iter().map(|&i| cur[i].clone()).collect();
                        let det = determined(&subset, &cur);
                        violation = Some((subset, det));
                        break 'outer;
                    }
                }
            }
        }
        match violation {
            None => done.push(build_bcnf_relation(name, &cur, &valid_fds, &crow)),
            Some((x, y)) => {
                let r1 = sorted(dedup(x.iter().cloned().chain(y.iter().cloned())));
                let r2 = sorted(cur.iter().filter(|a| !y.contains(a)).cloned().collect());
                let (n1, n2) = (new_relation_id(), new_relation_id());
                steps.push(BcnfStep {
                    source_relation: name.clone(),
                    violating_fd: GroupedFd { lhs: x, rhs: y },
                    decomposed_relations: (n1.clone(), n2.clone()),
                });
                let rows1 = extract_relation_data(&crow, &r1);
                let rows2 = extract_relation_data(&crow, &r2);
                queue.push_back((n1, r1, rows1));
                queue.push_back((n2, r2, rows2));
            }
        }
    }
    let mut fin = prune_redundant(done);
    establish_foreign_keys(&mut fin);
    (fin, steps)
}

pub fn apply_bcnf(relations: &[Relation], fds: &[Fd]) -> Vec<Relation> {
    if relations.is_empty() {
        return vec![];
    }
    // The BCNF tests are independent (in parallel); decompositions run in order, as they number new relations.
    let ok: Vec<bool> = crate::par_map(relations, |rel| is_bcnf_ok(&rel.attributes, fds));
    let mut out = Vec::new();
    for (rel, ok) in relations.iter().zip(ok) {
        if ok {
            out.push(rel.clone());
        } else {
            out.extend(bcnf_split(&rel.attributes, &rel.rows, &rel.name, fds).0);
        }
    }
    let mut uniq = prune_redundant(out);
    establish_foreign_keys(&mut uniq);
    uniq
}

/// Same as [`apply_bcnf`] but takes ownership of `relations`, avoiding cloning row data for
/// relations that are already in BCNF (which is common on large tables).
pub fn apply_bcnf_owned(relations: Vec<Relation>, fds: &[Fd]) -> Vec<Relation> {
    if relations.is_empty() {
        return vec![];
    }
    let ok: Vec<bool> = crate::par_map(&relations, |rel| is_bcnf_ok(&rel.attributes, fds));
    let mut out = Vec::with_capacity(relations.len());
    for (rel, is_ok) in relations.into_iter().zip(ok) {
        if is_ok {
            out.push(rel);
        } else {
            out.extend(bcnf_split(&rel.attributes, &rel.rows, &rel.name, fds).0);
        }
    }
    let mut uniq = prune_redundant(out);
    establish_foreign_keys(&mut uniq);
    uniq
}

// ---------------------------------------------------------------------------
// Chase, projected closure, dependency preservation
// ---------------------------------------------------------------------------

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ChaseStep {
    pub iteration: usize,
    pub fd: Value,
    pub equated_symbol: String,
    pub replaced_symbol: String,
    pub affected_rows: Vec<usize>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct ChaseResult {
    pub is_lossless: bool,
    pub tableau: Vec<Vec<String>>,
    pub attributes: Vec<String>,
    pub iterations: usize,
    pub fully_distinguished_row_index: i64,
    pub steps: Vec<ChaseStep>,
}

pub fn initialize_tableau(relations: &[Relation], all: &[String]) -> Vec<Vec<String>> {
    relations
        .iter()
        .enumerate()
        .map(|(i, r)| {
            (0..all.len())
                .map(|j| {
                    if r.attributes.contains(&all[j]) {
                        format!("a_{j}")
                    } else {
                        format!("b_{i}_{j}")
                    }
                })
                .collect()
        })
        .collect()
}

fn fully_distinguished(t: &[Vec<String>], cols: usize) -> i64 {
    for (i, row) in t.iter().enumerate() {
        if (0..cols).all(|j| row.get(j).map(|s| s == &format!("a_{j}")).unwrap_or(false)) {
            return i as i64;
        }
    }
    -1
}

pub fn has_all_equal_row(t: &[Vec<String>]) -> bool {
    !t.is_empty() && fully_distinguished(t, t[0].len()) != -1
}

pub fn chase(relations: &[Relation], fds: &[Fd]) -> ChaseResult {
    if relations.is_empty() {
        return ChaseResult {
            is_lossless: false,
            tableau: vec![],
            attributes: vec![],
            iterations: 0,
            fully_distinguished_row_index: -1,
            steps: vec![],
        };
    }
    let all = sorted(dedup(relations.iter().flat_map(|r| r.attributes.iter().cloned())));
    if relations.len() == 1 {
        return ChaseResult {
            is_lossless: true,
            tableau: vec![(0..all.len()).map(|j| format!("a_{j}")).collect()],
            attributes: all,
            iterations: 0,
            fully_distinguished_row_index: 0,
            steps: vec![],
        };
    }
    let t = initialize_tableau(relations, &all);
    let fdr = fully_distinguished(&t, all.len());
    if fdr != -1 {
        return ChaseResult {
            is_lossless: true,
            tableau: t,
            attributes: all,
            iterations: 0,
            fully_distinguished_row_index: fdr,
            steps: vec![],
        };
    }
    let mut valid = Vec::new();
    for fd in fds {
        if fd.lhs.is_empty() || !fd.lhs.iter().all(|a| all.contains(a)) {
            continue;
        }
        for r in fd.rhs.list() {
            if !r.is_empty() && all.contains(&r) && !fd.lhs.contains(&r) {
                valid.push(SFd {
                    lhs: fd.lhs.clone(),
                    rhs: r,
                });
            }
        }
    }
    // The tableau on interned symbols ("a_j", "b_i_j"): the same steps, without comparing and copying strings.
    let mut names: Vec<String> = Vec::new();
    let mut ids: HashMap<String, u32> = HashMap::new();
    let mut intern = |x: &str, names: &mut Vec<String>| -> u32 {
        if let Some(&i) = ids.get(x) {
            return i;
        }
        names.push(x.to_string());
        ids.insert(x.to_string(), (names.len() - 1) as u32);
        (names.len() - 1) as u32
    };
    let dist: Vec<u32> = (0..all.len()).map(|j| intern(&format!("a_{j}"), &mut names)).collect();
    let mut tt: Vec<Vec<u32>> = t
        .iter()
        .map(|row| row.iter().map(|x| intern(x, &mut names)).collect())
        .collect();
    let column: HashMap<&str, usize> = all.iter().enumerate().map(|(i, a)| (a.as_str(), i)).collect();
    let distinguished_row = |tt: &[Vec<u32>]| -> i64 {
        tt.iter()
            .position(|row| row.iter().zip(&dist).all(|(x, d)| x == d))
            .map_or(-1, |i| i as i64)
    };
    let to_strings = |tt: &[Vec<u32>]| -> Vec<Vec<String>> {
        tt.iter()
            .map(|row| row.iter().map(|&x| names[x as usize].clone()).collect())
            .collect()
    };
    let max_iter = (valid.len() * all.len() * relations.len()).max(100);
    let mut changed = true;
    let mut iterations = 0;
    let mut steps = Vec::new();
    while changed && iterations < max_iter {
        changed = false;
        iterations += 1;
        for fd in &valid {
            let lhs_idx: Vec<usize> = fd.lhs.iter().filter_map(|a| column.get(a.as_str()).copied()).collect();
            let Some(&rhs_idx) = column.get(fd.rhs.as_str()) else {
                continue;
            };
            // Rows grouped by their left-side symbols, groups in order of first appearance.
            let mut group_of: HashMap<Vec<u32>, usize> = HashMap::new();
            let mut groups: Vec<Vec<usize>> = Vec::new();
            for (i, row) in tt.iter().enumerate() {
                let key: Vec<u32> = lhs_idx.iter().map(|&c| row[c]).collect();
                let g = *group_of.entry(key).or_insert_with(|| {
                    groups.push(Vec::new());
                    groups.len() - 1
                });
                groups[g].push(i);
            }
            for rows in &groups {
                if rows.len() <= 1 {
                    continue;
                }
                let mut symbols: Vec<u32> = Vec::new();
                for &r in rows {
                    let x = tt[r][rhs_idx];
                    if !symbols.contains(&x) {
                        symbols.push(x);
                    }
                }
                if symbols.len() <= 1 {
                    continue;
                }
                let target = if symbols.contains(&dist[rhs_idx]) {
                    dist[rhs_idx]
                } else {
                    *symbols
                        .iter()
                        .min_by(|a, b| js::code_unit_cmp(&names[**a as usize], &names[**b as usize]))
                        .expect("two symbols or more")
                };
                for &old in &symbols {
                    if old == target {
                        continue;
                    }
                    let mut affected = Vec::new();
                    for (r, row) in tt.iter_mut().enumerate() {
                        if row[rhs_idx] == old {
                            row[rhs_idx] = target;
                            affected.push(r);
                            changed = true;
                        }
                    }
                    steps.push(ChaseStep {
                        iteration: iterations,
                        fd: json!({"lhs": fd.lhs, "rhs": fd.rhs}),
                        equated_symbol: names[target as usize].clone(),
                        replaced_symbol: names[old as usize].clone(),
                        affected_rows: affected,
                    });
                }
                let fdr = distinguished_row(&tt);
                if fdr != -1 {
                    return ChaseResult {
                        is_lossless: true,
                        tableau: to_strings(&tt),
                        attributes: all,
                        iterations,
                        fully_distinguished_row_index: fdr,
                        steps,
                    };
                }
            }
        }
    }
    let fdr = distinguished_row(&tt);
    ChaseResult {
        is_lossless: fdr != -1,
        tableau: to_strings(&tt),
        attributes: all,
        iterations,
        fully_distinguished_row_index: fdr,
        steps,
    }
}

/// Projected closure of `x`: attributes reachable through the projections of `all_fds` onto `relations`.
pub fn projected_closure(x: &[String], relations: &[Relation], all_fds: &[Fd]) -> IndexSet<String> {
    let ix = PreservationIndex::new(relations, all_fds, x);
    let lhs: Vec<usize> = x.iter().map(|a| ix.id(a)).collect();
    ix.projected_closure(&lhs)
        .into_iter()
        .map(|i| ix.names[i].clone())
        .collect()
}

/// A dense attribute set (one bit per interned attribute).
#[derive(Clone, PartialEq, Eq)]
struct Bits(Vec<u64>);

impl Bits {
    fn new(n: usize) -> Self {
        Bits(vec![0; n.div_ceil(64).max(1)])
    }
    #[inline]
    fn has(&self, i: usize) -> bool {
        self.0[i >> 6] & (1 << (i & 63)) != 0
    }
    #[inline]
    fn set(&mut self, i: usize) -> bool {
        let (w, m) = (i >> 6, 1u64 << (i & 63));
        let fresh = self.0[w] & m == 0;
        self.0[w] |= m;
        fresh
    }
    fn is_subset(&self, of: &Bits) -> bool {
        self.0.iter().zip(&of.0).all(|(a, b)| a & !b == 0)
    }
    fn and(&self, other: &Bits) -> Bits {
        Bits(self.0.iter().zip(&other.0).map(|(a, b)| a & b).collect())
    }
    fn is_empty(&self) -> bool {
        self.0.iter().all(|w| *w == 0)
    }
    fn ones(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().enumerate().flat_map(|(w, &word)| {
            let mut word = word;
            std::iter::from_fn(move || {
                (word != 0).then(|| {
                    let b = word.trailing_zeros() as usize;
                    word &= word - 1;
                    w * 64 + b
                })
            })
        })
    }
}

/// Relations and dependencies with every attribute interned to a dense id, built once per preservation check.
/// Closures run on integers and bitsets (linear-time closure with per-dependency counters) instead of hashing
/// and cloning strings, and every projected closure reuses the same flattened dependencies.
struct PreservationIndex {
    names: Vec<String>,
    ids: HashMap<String, usize>,
    /// Each relation's attributes, in order, and as a bitset.
    rel_attrs: Vec<Vec<usize>>,
    rel_masks: Vec<Bits>,
    /// Singleton dependencies with a non-empty left side: distinct lhs size and rhs.
    need: Vec<u32>,
    rhs: Vec<usize>,
    /// For each attribute, the dependencies whose left side contains it.
    uses: Vec<Vec<u32>>,
}

impl PreservationIndex {
    /// `extra`: attributes to intern besides those of the relations and dependencies.
    fn new(relations: &[Relation], fds: &[Fd], extra: &[String]) -> Self {
        let mut names: Vec<String> = Vec::new();
        let mut ids: HashMap<String, usize> = HashMap::new();
        let mut intern = |a: &str| -> usize {
            if let Some(&i) = ids.get(a) {
                return i;
            }
            names.push(a.to_string());
            ids.insert(a.to_string(), names.len() - 1);
            names.len() - 1
        };
        let rel_attrs: Vec<Vec<usize>> = relations
            .iter()
            .map(|r| r.attributes.iter().map(|a| intern(a)).collect())
            .collect();
        let mut sfds: Vec<(Vec<usize>, usize)> = Vec::new();
        for fd in fds {
            let mut lhs: Vec<usize> = fd.lhs.iter().map(|a| intern(a)).collect();
            lhs.sort_unstable();
            lhs.dedup();
            for r in fd.rhs.list() {
                let rid = intern(&r);
                // As in `closure`: no empty left side, no empty right-hand attribute.
                if !fd.lhs.is_empty() && !r.is_empty() {
                    sfds.push((lhs.clone(), rid));
                }
            }
        }
        extra.iter().for_each(|a| {
            intern(a);
        });
        let n = names.len();
        let rel_masks = rel_attrs
            .iter()
            .map(|attrs| {
                let mut b = Bits::new(n);
                attrs.iter().for_each(|&a| {
                    b.set(a);
                });
                b
            })
            .collect();
        let mut uses: Vec<Vec<u32>> = vec![Vec::new(); n];
        let mut need = Vec::with_capacity(sfds.len());
        let mut rhs = Vec::with_capacity(sfds.len());
        for (i, (lhs, r)) in sfds.into_iter().enumerate() {
            for &a in &lhs {
                uses[a].push(i as u32);
            }
            need.push(lhs.len() as u32);
            rhs.push(r);
        }
        PreservationIndex {
            names,
            ids,
            rel_attrs,
            rel_masks,
            need,
            rhs,
            uses,
        }
    }

    fn id(&self, a: &str) -> usize {
        // Every attribute of the relations and dependencies is interned; anything else matches nothing.
        self.ids.get(a).copied().unwrap_or(usize::MAX)
    }

    fn bits(&self) -> Bits {
        Bits::new(self.names.len())
    }

    /// Attribute closure of `start` under every dependency (Beeri–Bernstein, linear in the dependencies' size).
    fn closure(&self, start: &Bits, missing: &mut Vec<u32>, queue: &mut Vec<usize>) -> Bits {
        let mut c = start.clone();
        missing.clear();
        missing.extend_from_slice(&self.need);
        queue.clear();
        queue.extend(start.ones());
        while let Some(a) = queue.pop() {
            for &f in &self.uses[a] {
                let m = &mut missing[f as usize];
                *m -= 1;
                if *m == 0 {
                    let r = self.rhs[f as usize];
                    if c.set(r) {
                        queue.push(r);
                    }
                }
            }
        }
        c
    }

    /// Projected closure of `x` (ids, in order; unknown ids are ignored), as ids in the order they were added.
    fn projected_closure(&self, x: &[usize]) -> Vec<usize> {
        let mut result = self.bits();
        let mut order = Vec::new();
        for &a in x {
            if a != usize::MAX && result.set(a) {
                order.push(a);
            }
        }
        let (mut missing, mut queue) = (Vec::new(), Vec::new());
        // The part of `result` each relation was last closed from: closing the same part again adds nothing.
        let mut last: Vec<Option<Bits>> = vec![None; self.rel_masks.len()];
        let mut changed = true;
        while changed {
            changed = false;
            for (i, mask) in self.rel_masks.iter().enumerate() {
                if mask.is_subset(&result) {
                    continue;
                }
                let common = mask.and(&result);
                if common.is_empty() || last[i].as_ref() == Some(&common) {
                    continue;
                }
                let cc = self.closure(&common, &mut missing, &mut queue);
                last[i] = Some(common);
                for &a in &self.rel_attrs[i] {
                    if cc.has(a) && result.set(a) {
                        order.push(a);
                        changed = true;
                    }
                }
            }
        }
        order
    }
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct PreservationDetail {
    pub fd: Fd,
    pub is_preserved: bool,
    pub reason: String,
    pub derived_closure: Vec<String>,
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Preservation {
    pub is_preserved: bool,
    pub preservation_ratio: f64,
    pub preserved: Vec<Fd>,
    pub lost: Vec<Fd>,
    pub total_dependencies: usize,
    pub details: Vec<PreservationDetail>,
}

pub fn dependency_preservation(relations: &[Relation], fds: &[Fd]) -> Preservation {
    dependency_preservation_checked(relations, fds, &|| false).unwrap_or_default()
}

/// Dependency preservation, stopping with an error as soon as `cancelled` returns true.
///
/// Attributes are interned and the dependencies flattened once; a projected closure is computed once per distinct
/// left side that no single relation covers, and those closures run in parallel (sequentially in WebAssembly),
/// in batches so a cancel request is honoured between them. The result is the same, in the same order, as checking
/// every dependency one by one.
pub fn dependency_preservation_checked(
    relations: &[Relation],
    fds: &[Fd],
    cancelled: &dyn Fn() -> bool,
) -> Result<Preservation, String> {
    if fds.is_empty() {
        return Ok(Preservation {
            is_preserved: true,
            preservation_ratio: 1.0,
            ..Default::default()
        });
    }
    let ix = PreservationIndex::new(relations, fds, &[]);
    let rhs_lists: Vec<Vec<String>> = fds.iter().map(|fd| fd.rhs.list()).collect();
    // The first relation-independent check: does one relation hold the whole dependency?
    let mut single = Vec::with_capacity(fds.len());
    // Distinct left sides (as ordered ids) that need a projected closure, and the dependency each one serves.
    let mut groups: IndexMap<Vec<usize>, ()> = IndexMap::new();
    let mut group_of = vec![usize::MAX; fds.len()];
    for (k, fd) in fds.iter().enumerate() {
        let mut all = ix.bits();
        let mut known = true;
        for a in fd.lhs.iter().chain(&rhs_lists[k]) {
            match ix.id(a) {
                usize::MAX => known = false,
                i => {
                    all.set(i);
                }
            }
        }
        let in_one = known && ix.rel_masks.iter().any(|m| all.is_subset(m));
        single.push(in_one);
        if !in_one {
            let lhs: Vec<usize> = fd.lhs.iter().map(|a| ix.id(a)).collect();
            let (g, _) = groups.insert_full(lhs, ());
            group_of[k] = g;
        }
    }
    let keys: Vec<&Vec<usize>> = groups.keys().collect();
    let batch = (crate::engine_threads() * 4).max(1);
    let mut closures: Vec<Vec<usize>> = Vec::with_capacity(keys.len());
    for chunk in keys.chunks(batch) {
        if cancelled() {
            return Err("Processing was cancelled.".into());
        }
        closures.extend(crate::par_map(chunk, |lhs| ix.projected_closure(lhs)));
    }
    let closure_bits: Vec<Bits> = closures
        .iter()
        .map(|c| {
            let mut b = ix.bits();
            c.iter().for_each(|&a| {
                b.set(a);
            });
            b
        })
        .collect();

    let mut p = Preservation::default();
    for (k, fd) in fds.iter().enumerate() {
        let rhs = &rhs_lists[k];
        if single[k] {
            p.preserved.push(fd.clone());
            p.details.push(PreservationDetail {
                fd: fd.clone(),
                is_preserved: true,
                reason: "single_relation".into(),
                derived_closure: dedup(fd.lhs.iter().cloned().chain(rhs.iter().cloned())),
            });
            continue;
        }
        let g = group_of[k];
        let pc = &closure_bits[g];
        let ok = rhs.iter().all(|r| match ix.id(r) {
            usize::MAX => false,
            i => pc.has(i),
        });
        let detail = PreservationDetail {
            fd: fd.clone(),
            is_preserved: ok,
            reason: if ok { "projected_closure" } else { "not_preserved" }.into(),
            derived_closure: closures[g].iter().map(|&i| ix.names[i].clone()).collect(),
        };
        if ok {
            p.preserved.push(fd.clone());
        } else {
            p.lost.push(fd.clone());
        }
        p.details.push(detail);
    }
    p.total_dependencies = fds.len();
    p.preservation_ratio = p.preserved.len() as f64 / fds.len() as f64;
    p.is_preserved = p.lost.is_empty();
    Ok(p)
}

// ---------------------------------------------------------------------------
// Cardinalities and misc exported helpers
// ---------------------------------------------------------------------------

pub fn analyze_cardinalities(data: &Table) -> IndexMap<String, Value> {
    let mut out = IndexMap::new();
    if data.is_empty() {
        return out;
    }
    let keys = data.keys();
    let results: Vec<Value> = crate::par_map(&keys, |attr| {
        let values: Vec<&Cell> = data.column(attr).into_iter().filter(|v| !v.is_nullish()).collect();
        let unique: HashSet<std::borrow::Cow<'_, str>> = values.iter().map(|v| v.text()).collect();
        // Most frequent value (a Map keyed by value: equal primitives of the same type share a key).
        let mut freq: IndexMap<(u8, std::borrow::Cow<'_, str>), (usize, usize)> = IndexMap::new();
        for (i, v) in values.iter().enumerate() {
            let tag = match v {
                Cell::Str(_) => 0,
                Cell::Num(_) => 1,
                Cell::Bool(_) => 2,
                _ => 3,
            };
            let key = if tag == 3 {
                std::borrow::Cow::Owned(format!("{i}"))
            } else {
                v.text()
            };
            freq.entry((tag, key)).or_insert((i, 0)).1 += 1;
        }
        let mut best: (Value, usize) = (Value::Null, 0);
        for (_, (i, f)) in freq {
            if f > best.1 {
                best = (values[i].to_json(), f);
            }
        }
        let n = values.len() as f64;
        json!({
                "totalValues": values.len(),
                "uniqueValues": unique.len(),
                "cardinality": if n > 0.0 { unique.len() as f64 / n } else { 0.0 },
                "duplicateRatio": if n > 0.0 { (n - unique.len() as f64) / n } else { 0.0 },
                "mostFrequent": { "value": best.0, "frequency": best.1 },
                "dataType": legacy_infer_data_type(&values[..values.len()]),
        })
    });
    for (k, v) in keys.into_iter().zip(results) {
        out.insert(k, v);
    }
    out
}

pub fn ensure_candidate_key_coverage(relations: &mut Vec<Relation>, keys: &[Vec<String>], data: &Table) {
    if keys.is_empty() {
        return;
    }
    let covered = keys
        .iter()
        .any(|k| relations.iter().any(|r| k.iter().all(|a| r.attributes.contains(a))));
    if !covered {
        let k = keys[0].clone();
        let rows = extract_relation_data(data, &k);
        relations.push(make_relation(
            new_relation_id(),
            k.clone(),
            k,
            rows,
            "CandidateKey_LosslessJoin",
        ));
    }
}

pub fn remove_redundant_preserving_lossless(relations: &[Relation], keys: &[Vec<String>]) -> Vec<Relation> {
    let mut remove: Vec<usize> = Vec::new();
    for (i, r) in relations.iter().enumerate() {
        if keys.iter().any(|k| k.iter().all(|a| r.attributes.contains(a))) {
            continue;
        }
        let redundant = relations.iter().enumerate().any(|(j, o)| {
            i != j
                && !remove.contains(&j)
                && r.attributes.iter().all(|a| o.attributes.contains(a))
                && o.attributes.len() > r.attributes.len()
        });
        if redundant {
            remove.push(i);
        }
    }
    relations
        .iter()
        .enumerate()
        .filter(|(i, _)| !remove.contains(i))
        .map(|(_, r)| r.clone())
        .collect()
}

/// `mineFunctionalDependenciesDetailed`.
pub fn mine_fds_detailed(data: &Table, max_lhs: usize, opts: MineOptions) -> MineResult {
    if data.is_empty() || data.keys().len() < 2 {
        return MineResult {
            level_reached: 0,
            ..Default::default()
        };
    }
    let opts = MineOptions {
        max_lhs_size: Some(max_lhs),
        min_confidence: Some(opts.min_confidence.unwrap_or(0.85)),
        ..opts
    };
    fd_miner::mine_sampled(data, &opts)
}

#[cfg(test)]
mod equivalence_tests {
    use super::*;

    // The originals of the functions below, kept as references the fast versions must match exactly.

    fn reference_find_candidate_keys(attributes: &[String], fds: &[Fd]) -> Vec<Vec<String>> {
        let all = sorted(dedup(attributes.iter().cloned()));
        if all.is_empty() {
            return vec![];
        }
        if all.len() == 1 {
            return vec![vec![all[0].clone()]];
        }
        let valid = valid_within(fds, Some(&all), true);
        let mut lhs_attrs = HashSet::new();
        let mut rhs_attrs = HashSet::new();
        for fd in &valid {
            for a in &fd.lhs {
                lhs_attrs.insert(a.clone());
            }
            rhs_attrs.insert(fd.rhs.clone());
        }
        let l: Vec<String> = all
            .iter()
            .filter(|a| lhs_attrs.contains(*a) && !rhs_attrs.contains(*a))
            .cloned()
            .collect();
        let n: Vec<String> = all
            .iter()
            .filter(|a| !lhs_attrs.contains(*a) && !rhs_attrs.contains(*a))
            .cloned()
            .collect();
        let core = sorted(dedup(l.into_iter().chain(n)));
        if closure(&core, &valid).len() == all.len() {
            return vec![if core.is_empty() { all.clone() } else { core }];
        }
        // Lucchesi–Osborn: every candidate key is reached from another one by swapping in the left side of
        // a dependency, so all keys are found with work polynomial in the number of keys (the former
        // lattice search over every subset ran out of memory on wide tables).
        let reduce = |set: Vec<String>| -> Vec<String> {
            let mut cur = sorted(set);
            let mut i = 0;
            while i < cur.len() {
                let mut without = cur.clone();
                without.remove(i);
                if closure(&without, &valid).len() == all.len() {
                    cur = without;
                } else {
                    i += 1;
                }
            }
            cur
        };
        let mut keys: Vec<Vec<String>> = vec![reduce(all.clone())];
        let mut i = 0;
        while i < keys.len() && keys.len() < MAX_CANDIDATE_KEYS {
            let key = keys[i].clone();
            for fd in &valid {
                if !key.contains(&fd.rhs) {
                    continue;
                }
                let cand = sorted(dedup(
                    fd.lhs
                        .iter()
                        .cloned()
                        .chain(key.iter().filter(|a| **a != fd.rhs).cloned()),
                ));
                if keys.iter().any(|k| k.iter().all(|x| cand.contains(x))) {
                    continue;
                }
                keys.push(reduce(cand));
                if keys.len() >= MAX_CANDIDATE_KEYS {
                    break;
                }
            }
            i += 1;
        }
        if keys.is_empty() {
            keys.push(all.clone());
        }
        keys.sort_by(|a, b| {
            a.len()
                .cmp(&b.len())
                .then_with(|| js::locale_compare(&a.join(","), &b.join(",")))
        });
        keys
    }

    fn reference_is_bcnf_ok(attributes: &[String], fds: &[Fd]) -> bool {
        let valid = valid_within(fds, Some(attributes), true);
        valid
            .iter()
            .all(|fd| closure(&fd.lhs, &valid).len() == attributes.len())
    }

    fn reference_decompose_bcnf_detailed(
        attributes: &[String],
        rows: &Table,
        base_name: &str,
        fds: &[Fd],
    ) -> BcnfResult {
        let valid: Vec<SFd> = {
            let mut v = Vec::new();
            for fd in fds {
                if fd.lhs.is_empty() {
                    continue;
                }
                for r in fd.rhs.list() {
                    if !r.is_empty() && !fd.lhs.contains(&r) {
                        v.push(SFd {
                            lhs: fd.lhs.clone(),
                            rhs: r,
                        });
                    }
                }
            }
            v
        };
        let valid_fds: Vec<Fd> = valid
            .iter()
            .map(|s| Fd {
                lhs: s.lhs.clone(),
                rhs: Rhs::One(s.rhs.clone()),
                ..Default::default()
            })
            .collect();
        let mut queue: std::collections::VecDeque<(String, Vec<String>, Table)> = std::collections::VecDeque::new();
        queue.push_back((
            base_name.to_string(),
            sorted(dedup(attributes.iter().cloned())),
            rows.clone(),
        ));
        let mut done = Vec::new();
        let mut steps = Vec::new();
        while let Some((name, cur, crow)) = queue.pop_front() {
            if cur.len() <= 2 {
                done.push(build_bcnf_relation(name, &cur, &valid_fds, &crow));
                continue;
            }
            let mut violation: Option<(Vec<String>, Vec<String>)> = None;
            for fd in &valid {
                if fd.lhs.iter().all(|a| cur.contains(a)) && cur.contains(&fd.rhs) {
                    let det: Vec<String> = closure(&fd.lhs, &valid)
                        .into_iter()
                        .filter(|a| cur.contains(a) && !fd.lhs.contains(a))
                        .collect();
                    if !det.is_empty() && fd.lhs.len() + det.len() < cur.len() {
                        violation = Some((fd.lhs.clone(), det));
                        break;
                    }
                }
            }
            if violation.is_none() {
                let max = (cur.len() - 1).min(3);
                'outer: for size in 1..=max {
                    for subset in subsets(&cur, size) {
                        let det: Vec<String> = closure(&subset, &valid)
                            .into_iter()
                            .filter(|a| cur.contains(a) && !subset.contains(a))
                            .collect();
                        if !det.is_empty() && subset.len() + det.len() < cur.len() {
                            violation = Some((subset, det));
                            break 'outer;
                        }
                    }
                }
            }
            match violation {
                None => done.push(build_bcnf_relation(name, &cur, &valid_fds, &crow)),
                Some((x, y)) => {
                    let r1 = sorted(dedup(x.iter().cloned().chain(y.iter().cloned())));
                    let r2 = sorted(cur.iter().filter(|a| !y.contains(a)).cloned().collect());
                    let (n1, n2) = (new_relation_id(), new_relation_id());
                    steps.push(BcnfStep {
                        source_relation: name.clone(),
                        violating_fd: GroupedFd { lhs: x, rhs: y },
                        decomposed_relations: (n1.clone(), n2.clone()),
                    });
                    let rows1 = extract_relation_data(&crow, &r1);
                    let rows2 = extract_relation_data(&crow, &r2);
                    queue.push_back((n1, r1, rows1));
                    queue.push_back((n2, r2, rows2));
                }
            }
        }
        let mut fin = prune_redundant(done);
        establish_foreign_keys(&mut fin);
        let is_lossless = reference_chase(&fin, fds).is_lossless;
        let preservation = dependency_preservation(&fin, fds);
        BcnfResult {
            relations: fin,
            is_lossless,
            preservation,
            steps,
        }
    }

    fn reference_apply_bcnf(relations: &[Relation], fds: &[Fd]) -> Vec<Relation> {
        if relations.is_empty() {
            return vec![];
        }
        let mut out = Vec::new();
        for rel in relations {
            if reference_is_bcnf_ok(&rel.attributes, fds) {
                out.push(rel.clone());
            } else {
                out.extend(reference_decompose_bcnf_detailed(&rel.attributes, &rel.rows, &rel.name, fds).relations);
            }
        }
        let mut uniq = prune_redundant(out);
        establish_foreign_keys(&mut uniq);
        uniq
    }

    fn reference_chase(relations: &[Relation], fds: &[Fd]) -> ChaseResult {
        if relations.is_empty() {
            return ChaseResult {
                is_lossless: false,
                tableau: vec![],
                attributes: vec![],
                iterations: 0,
                fully_distinguished_row_index: -1,
                steps: vec![],
            };
        }
        let all = sorted(dedup(relations.iter().flat_map(|r| r.attributes.iter().cloned())));
        if relations.len() == 1 {
            return ChaseResult {
                is_lossless: true,
                tableau: vec![(0..all.len()).map(|j| format!("a_{j}")).collect()],
                attributes: all,
                iterations: 0,
                fully_distinguished_row_index: 0,
                steps: vec![],
            };
        }
        let mut t = initialize_tableau(relations, &all);
        let fdr = fully_distinguished(&t, all.len());
        if fdr != -1 {
            return ChaseResult {
                is_lossless: true,
                tableau: t,
                attributes: all,
                iterations: 0,
                fully_distinguished_row_index: fdr,
                steps: vec![],
            };
        }
        let mut valid = Vec::new();
        for fd in fds {
            if fd.lhs.is_empty() || !fd.lhs.iter().all(|a| all.contains(a)) {
                continue;
            }
            for r in fd.rhs.list() {
                if !r.is_empty() && all.contains(&r) && !fd.lhs.contains(&r) {
                    valid.push(SFd {
                        lhs: fd.lhs.clone(),
                        rhs: r,
                    });
                }
            }
        }
        let pos = |a: &str| all.iter().position(|x| x == a);
        let max_iter = (valid.len() * all.len() * relations.len()).max(100);
        let mut changed = true;
        let mut iterations = 0;
        let mut steps = Vec::new();
        while changed && iterations < max_iter {
            changed = false;
            iterations += 1;
            for fd in &valid {
                let lhs_idx: Vec<usize> = fd.lhs.iter().filter_map(|a| pos(a)).collect();
                let Some(rhs_idx) = pos(&fd.rhs) else {
                    continue;
                };
                let mut groups: IndexMap<String, Vec<usize>> = IndexMap::new();
                for (i, row) in t.iter().enumerate() {
                    let key = lhs_idx.iter().map(|&c| row[c].as_str()).collect::<Vec<_>>().join("||");
                    groups.entry(key).or_default().push(i);
                }
                for rows in groups.values() {
                    if rows.len() <= 1 {
                        continue;
                    }
                    let symbols: IndexSet<String> = rows.iter().map(|&r| t[r][rhs_idx].clone()).collect();
                    if symbols.len() <= 1 {
                        continue;
                    }
                    let dist = format!("a_{rhs_idx}");
                    let target = if symbols.contains(&dist) {
                        dist
                    } else {
                        let mut s: Vec<String> = symbols.iter().cloned().collect();
                        js::sort_strings(&mut s);
                        s[0].clone()
                    };
                    for old in &symbols {
                        if *old == target {
                            continue;
                        }
                        let mut affected = Vec::new();
                        for (r, row) in t.iter_mut().enumerate() {
                            if row[rhs_idx] == *old {
                                row[rhs_idx] = target.clone();
                                affected.push(r);
                                changed = true;
                            }
                        }
                        steps.push(ChaseStep {
                            iteration: iterations,
                            fd: json!({"lhs": fd.lhs, "rhs": fd.rhs}),
                            equated_symbol: target.clone(),
                            replaced_symbol: old.clone(),
                            affected_rows: affected,
                        });
                    }
                    let fdr = fully_distinguished(&t, all.len());
                    if fdr != -1 {
                        return ChaseResult {
                            is_lossless: true,
                            tableau: t,
                            attributes: all,
                            iterations,
                            fully_distinguished_row_index: fdr,
                            steps,
                        };
                    }
                }
            }
        }
        let fdr = fully_distinguished(&t, all.len());
        ChaseResult {
            is_lossless: fdr != -1,
            tableau: t,
            attributes: all,
            iterations,
            fully_distinguished_row_index: fdr,
            steps,
        }
    }

    /// The original canonical cover, the reference for the fast one.
    fn reference_canonical_cover(fds: &[Fd]) -> CanonicalCover {
        if fds.is_empty() {
            return CanonicalCover {
                singleton_cover: vec![],
                grouped_cover: vec![],
                original_count: 0,
                canonical_count: 0,
                extraneous_attributes_removed: 0,
                redundant_fds_removed: 0,
            };
        }
        let mut extraneous = 0;
        let mut redundant = 0;
        let mut working: Vec<SFd> = Vec::new();
        for fd in fds {
            let lhs = sorted(dedup(fd.lhs.iter().cloned()));
            for r in fd.rhs.list() {
                if !r.is_empty() && !lhs.contains(&r) && !lhs.is_empty() {
                    working.push(SFd {
                        lhs: lhs.clone(),
                        rhs: r,
                    });
                }
            }
        }
        let mut seen = HashSet::new();
        working.retain(|f| seen.insert(format!("{}|{}", f.lhs.join(","), f.rhs)));
        working.sort_by(|a, b| {
            js::locale_compare(&lc_join(&a.lhs), &lc_join(&b.lhs)).then_with(|| js::locale_compare(&a.rhs, &b.rhs))
        });

        for i in 0..working.len() {
            if working[i].lhs.len() <= 1 {
                continue;
            }
            let mut reduced = true;
            while reduced && working[i].lhs.len() > 1 {
                reduced = false;
                let lhs = working[i].lhs.clone();
                for attr in &lhs {
                    let test: Vec<String> = working[i].lhs.iter().filter(|a| *a != attr).cloned().collect();
                    if closure(&test, &working).contains(&working[i].rhs) {
                        working[i].lhs = test;
                        extraneous += 1;
                        reduced = true;
                        break;
                    }
                }
            }
        }
        let mut seen = HashSet::new();
        working.retain(|f| {
            if f.lhs.contains(&f.rhs) {
                return false;
            }
            seen.insert(format!("{}|{}", sorted(f.lhs.clone()).join(","), f.rhs))
        });
        let mut i = 0;
        while i < working.len() {
            let without: Vec<SFd> = working
                .iter()
                .enumerate()
                .filter(|(j, _)| *j != i)
                .map(|(_, f)| f.clone())
                .collect();
            if closure(&working[i].lhs, &without).contains(&working[i].rhs) {
                working.remove(i);
                redundant += 1;
            } else {
                i += 1;
            }
        }
        let mut singleton: Vec<Fd> = working
            .iter()
            .map(|f| Fd::new(sorted(f.lhs.clone()), f.rhs.clone(), 1.0, 1.0, 0.0, 1.0))
            .collect();
        singleton.sort_by(|a, b| {
            js::locale_compare(&lc_join(&a.lhs), &lc_join(&b.lhs))
                .then_with(|| js::locale_compare(&a.rhs_name(), &b.rhs_name()))
        });
        let mut grouped: IndexMap<String, (Vec<String>, IndexSet<String>)> = IndexMap::new();
        for f in &working {
            let lhs = sorted(f.lhs.clone());
            let key = lhs.join(",");
            grouped
                .entry(key)
                .or_insert_with(|| (lhs, IndexSet::new()))
                .1
                .insert(f.rhs.clone());
        }
        let mut grouped_cover: Vec<GroupedFd> = grouped
            .into_values()
            .map(|(lhs, rhs)| GroupedFd {
                lhs,
                rhs: sorted(rhs.into_iter().collect()),
            })
            .collect();
        grouped_cover.sort_by(|a, b| js::locale_compare(&lc_join(&a.lhs), &lc_join(&b.lhs)));
        CanonicalCover {
            canonical_count: singleton.len(),
            singleton_cover: singleton,
            grouped_cover,
            original_count: fds.len(),
            extraneous_attributes_removed: extraneous,
            redundant_fds_removed: redundant,
        }
    }

    /// The original string-based implementation, kept as the reference the fast one must match exactly.
    fn reference_projected_closure(x: &[String], relations: &[Relation], all_fds: &[Fd]) -> IndexSet<String> {
        let mut result: IndexSet<String> = x.iter().cloned().collect();
        let normalized: Vec<SFd> = all_fds
            .iter()
            .filter(|fd| !fd.lhs.is_empty())
            .flat_map(|fd| {
                fd.rhs.list().into_iter().map(|r| SFd {
                    lhs: fd.lhs.clone(),
                    rhs: r,
                })
            })
            .collect();
        let mut changed = true;
        while changed {
            changed = false;
            for rel in relations {
                let common: Vec<String> = rel.attributes.iter().filter(|a| result.contains(*a)).cloned().collect();
                if common.is_empty() {
                    continue;
                }
                let cc = closure(&common, &normalized);
                for a in &rel.attributes {
                    if cc.contains(a) && !result.contains(a) {
                        result.insert(a.clone());
                        changed = true;
                    }
                }
            }
        }
        result
    }

    fn reference_preservation(relations: &[Relation], fds: &[Fd]) -> Preservation {
        if fds.is_empty() {
            return Preservation {
                is_preserved: true,
                preservation_ratio: 1.0,
                ..Default::default()
            };
        }
        let mut p = Preservation::default();
        for fd in fds {
            let rhs = fd.rhs.list();
            let single = relations.iter().any(|r| {
                fd.lhs.iter().all(|a| r.attributes.contains(a)) && rhs.iter().all(|a| r.attributes.contains(a))
            });
            if single {
                p.preserved.push(fd.clone());
                p.details.push(PreservationDetail {
                    fd: fd.clone(),
                    is_preserved: true,
                    reason: "single_relation".into(),
                    derived_closure: dedup(fd.lhs.iter().cloned().chain(rhs.iter().cloned())),
                });
                continue;
            }
            let pc = reference_projected_closure(&fd.lhs, relations, fds);
            let ok = rhs.iter().all(|r| pc.contains(r));
            p.details.push(PreservationDetail {
                fd: fd.clone(),
                is_preserved: ok,
                reason: if ok { "projected_closure" } else { "not_preserved" }.into(),
                derived_closure: pc.into_iter().collect(),
            });
            if ok {
                p.preserved.push(fd.clone());
            } else {
                p.lost.push(fd.clone());
            }
        }
        p.total_dependencies = fds.len();
        p.preservation_ratio = p.preserved.len() as f64 / fds.len() as f64;
        p.is_preserved = p.lost.is_empty();
        p
    }

    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self, n: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 33) as usize) % n.max(1)
        }
    }

    fn attr(i: usize) -> String {
        format!("a{i}")
    }

    #[test]
    fn matches_reference_on_random_schemas() {
        let mut rng = Lcg(0x5eed);
        for case in 0..400 {
            // Some cases exceed 64 attributes, so the bitsets span several words.
            let n_attrs = 2 + rng.next(if case % 5 == 0 { 140 } else { 12 });
            let relations: Vec<Relation> = (0..1 + rng.next(7))
                .map(|_| Relation {
                    attributes: dedup((0..1 + rng.next(5)).map(|_| attr(rng.next(n_attrs)))),
                    ..Default::default()
                })
                .collect();
            let fds: Vec<Fd> = (0..rng.next(30))
                .map(|_| {
                    // Unordered and repeated left sides, empty ones, comma lists and attributes no relation has.
                    let lhs: Vec<String> = (0..rng.next(4)).map(|_| attr(rng.next(n_attrs + 2))).collect();
                    let rhs = match rng.next(3) {
                        0 => Rhs::One(attr(rng.next(n_attrs + 2))),
                        1 => Rhs::One(format!("{}, {}", attr(rng.next(n_attrs)), attr(rng.next(n_attrs)))),
                        _ => Rhs::Many((0..rng.next(3)).map(|_| attr(rng.next(n_attrs))).collect()),
                    };
                    Fd {
                        lhs,
                        rhs,
                        ..Default::default()
                    }
                })
                .collect();
            let fast = serde_json::to_value(dependency_preservation(&relations, &fds)).unwrap();
            let slow = serde_json::to_value(reference_preservation(&relations, &fds)).unwrap();
            assert_eq!(fast, slow, "case {case}");
            for fd in &fds {
                assert_eq!(
                    projected_closure(&fd.lhs, &relations, &fds),
                    reference_projected_closure(&fd.lhs, &relations, &fds),
                    "case {case}"
                );
            }
            let unknown = vec![attr(9999), attr(0)];
            assert_eq!(
                projected_closure(&unknown, &relations, &fds),
                reference_projected_closure(&unknown, &relations, &fds)
            );
        }
    }

    #[test]
    fn canonical_cover_matches_reference() {
        let mut rng = Lcg(0xc0ffee);
        let (mut with_extraneous, mut with_redundant) = (0, 0);
        for case in 0..600 {
            // Some cases exceed 64 attributes, so the bitsets span several words.
            let n_attrs = 2 + rng.next(match case % 7 {
                0 => 150,
                1 | 2 => 30,
                _ => 9,
            });
            let fds: Vec<Fd> = (0..rng.next(if case % 10 == 0 { 400 } else { 40 }))
                .map(|_| {
                    // Unsorted, repeated and empty left sides; right sides inside the left side; comma lists.
                    let lhs: Vec<String> = (0..rng.next(5)).map(|_| attr(rng.next(n_attrs))).collect();
                    let rhs = match rng.next(3) {
                        0 => Rhs::One(attr(rng.next(n_attrs))),
                        1 => Rhs::One(format!("{}, {}", attr(rng.next(n_attrs)), attr(rng.next(n_attrs)))),
                        _ => Rhs::Many((0..rng.next(3)).map(|_| attr(rng.next(n_attrs))).collect()),
                    };
                    Fd {
                        lhs,
                        rhs,
                        ..Default::default()
                    }
                })
                .collect();
            let cc = canonical_cover(&fds);
            with_extraneous += usize::from(cc.extraneous_attributes_removed > 0);
            with_redundant += usize::from(cc.redundant_fds_removed > 0);
            let fast = serde_json::to_value(cc).unwrap();
            let slow = serde_json::to_value(reference_canonical_cover(&fds)).unwrap();
            assert_eq!(fast, slow, "case {case}");
            let block = [1, 2, 7, 64][case % 4];
            let blocked = serde_json::to_value(canonical_cover_in_blocks(&fds, block)).unwrap();
            assert_eq!(blocked, slow, "case {case}, block {block}");
        }
        assert!(
            with_extraneous > 50 && with_redundant > 50,
            "{with_extraneous} {with_redundant}"
        );
    }

    fn random_case(rng: &mut Lcg, case: usize) -> (Vec<String>, Vec<Fd>) {
        // Some cases exceed 64 attributes, so the bitsets span several words.
        let n_attrs = 2 + rng.next(if case % 10 == 0 { 70 } else { 9 });
        let attrs: Vec<String> = (0..n_attrs).map(attr).collect();
        let fds: Vec<Fd> = (0..rng.next(if case % 10 == 0 { 25 } else { 14 }))
            .map(|_| {
                // Repeated and empty left sides, right sides inside the left side, comma lists, unknown attributes.
                let lhs: Vec<String> = (0..rng.next(4)).map(|_| attr(rng.next(n_attrs + 1))).collect();
                let rhs = match rng.next(3) {
                    0 => Rhs::One(attr(rng.next(n_attrs + 1))),
                    1 => Rhs::One(format!("{}, {}", attr(rng.next(n_attrs)), attr(rng.next(n_attrs)))),
                    _ => Rhs::Many((0..rng.next(3)).map(|_| attr(rng.next(n_attrs))).collect()),
                };
                Fd {
                    lhs,
                    rhs,
                    ..Default::default()
                }
            })
            .collect();
        (attrs, fds)
    }

    fn json<T: Serialize>(x: T) -> Value {
        serde_json::to_value(x).unwrap()
    }

    #[test]
    fn keys_bcnf_and_chase_match_reference() {
        let mut rng = Lcg(0xbc0f);
        let mut decomposed = 0;
        for case in 0..500 {
            let (attrs, fds) = random_case(&mut rng, case);
            let sub: Vec<String> = attrs.iter().filter(|_| rng.next(3) > 0).cloned().collect();
            for a in [&attrs, &sub] {
                assert_eq!(
                    find_candidate_keys(a, &fds),
                    reference_find_candidate_keys(a, &fds),
                    "case {case}"
                );
                assert_eq!(is_bcnf_ok(a, &fds), reference_is_bcnf_ok(a, &fds), "case {case}");
            }
            crate::naming::reset_relation_ids();
            let fast = decompose_bcnf_detailed(&attrs, &Table::default(), "r", &fds);
            crate::naming::reset_relation_ids();
            let slow = reference_decompose_bcnf_detailed(&attrs, &Table::default(), "r", &fds);
            decomposed += usize::from(!fast.steps.is_empty());
            assert_eq!(json(&fast.relations), json(&slow.relations), "case {case}");
            assert_eq!(json(&fast.steps), json(&slow.steps), "case {case}");
            assert_eq!(fast.is_lossless, slow.is_lossless, "case {case}");
            assert_eq!(json(&fast.preservation), json(&slow.preservation), "case {case}");
            // The chase and BCNF over several relations.
            let relations: Vec<Relation> = (0..1 + rng.next(4))
                .map(|k| Relation {
                    name: format!("s{k}"),
                    attributes: dedup((0..1 + rng.next(6)).map(|_| attr(rng.next(attrs.len())))),
                    ..Default::default()
                })
                .collect();
            assert_eq!(
                json(chase(&relations, &fds)),
                json(reference_chase(&relations, &fds)),
                "case {case}"
            );
            assert_eq!(
                json(chase(&fast.relations, &fds)),
                json(reference_chase(&fast.relations, &fds)),
                "case {case}"
            );
            crate::naming::reset_relation_ids();
            let fast = apply_bcnf(&relations, &fds);
            crate::naming::reset_relation_ids();
            let slow = reference_apply_bcnf(&relations, &fds);
            assert_eq!(json(fast), json(slow), "case {case}");
        }
        assert!(decomposed > 50, "{decomposed}");
    }

    #[test]
    fn cancellation_stops_the_check() {
        let relations = vec![
            Relation {
                attributes: vec!["a".into(), "b".into()],
                ..Default::default()
            },
            Relation {
                attributes: vec!["b".into(), "c".into()],
                ..Default::default()
            },
        ];
        let fd = |l: &str, r: &str| Fd {
            lhs: vec![l.into()],
            rhs: Rhs::One(r.into()),
            ..Default::default()
        };
        let fds = vec![fd("a", "b"), fd("b", "c"), fd("a", "c")];
        assert!(dependency_preservation_checked(&relations, &fds, &|| true).is_err());
        let p = dependency_preservation_checked(&relations, &fds, &|| false).unwrap();
        assert!(p.is_preserved);
        assert_eq!(p.details[2].reason, "projected_closure");
    }

    /// `cargo test --release --lib preservation_speed -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn preservation_speed() {
        let mut rng = Lcg(42);
        let n_attrs = 160;
        let relations: Vec<Relation> = (0..60)
            .map(|_| Relation {
                attributes: dedup((0..2 + rng.next(6)).map(|_| attr(rng.next(n_attrs)))),
                ..Default::default()
            })
            .collect();
        let fds: Vec<Fd> = (0..1500)
            .map(|_| Fd {
                lhs: (0..1 + rng.next(3)).map(|_| attr(rng.next(n_attrs))).collect(),
                rhs: Rhs::One(attr(rng.next(n_attrs))),
                ..Default::default()
            })
            .collect();
        let t = std::time::Instant::now();
        let fast = serde_json::to_value(dependency_preservation(&relations, &fds)).unwrap();
        let fast_t = t.elapsed();
        let t = std::time::Instant::now();
        let slow = serde_json::to_value(reference_preservation(&relations, &fds)).unwrap();
        let slow_t = t.elapsed();
        assert_eq!(fast, slow);
        println!(
            "new: {fast_t:?}  original: {slow_t:?}  ({:.0}x)",
            slow_t.as_secs_f64() / fast_t.as_secs_f64()
        );
    }
}
