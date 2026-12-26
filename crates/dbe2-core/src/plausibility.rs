//! Which dependencies deserve a table of their own.
//!
//! In a real file thousands of dependencies hold on every row by accident: with enough columns some combination of
//! city, owner, sample and score "determines" the zip code. Normalizing by all of them is formally correct and gives a
//! diagram no person would draw. This step keeps the dependencies a designer would act on:
//!
//! - **Identifiers speak for their entity.** Columns that determine each other form a class; one of them (the most
//!   identifier-like) represents it, and the others depend on it.
//! - **Evidence is counted per entity, not per row.** `county -> emergency_service` looks certain on 1,000 rows, but
//!   those rows describe 45 hospitals in 33 counties, so only 12 cases could have contradicted it.
//! - **Quantities, dates and measurements do not identify things**, alone or in combination.
//! - **Common geography is known**: a postcode decides its city, a city its region.
//!
//! - **The more columns, the more coincidences.** A short, wide table (a sheet of 14 museum objects with 28 columns)
//!   needs as much evidence as it takes to rule out chance among all its pairs of columns.
//!
//! Whatever is dropped still depends on the table's key, so every split stays lossless. Short, narrow tables (textbook
//! examples) are normalized by every dependency. A language model's verdict settles the doubtful cases.

use crate::cleaning::{
    code_shaped, encode, id_like, measure_like, plain_number, read_date, Decisions, Encoded, Verdict,
};
use crate::keys::looks_like_identifier;
use crate::table::Table;
use crate::types::{same_set, Fd};
use std::collections::{HashMap, HashSet};

/// Below this many rows every dependency of a narrow table counts.
const MIN_ROWS: usize = 100;
/// A shorter table with this many columns is judged too: it has too few rows to rule out chance.
const WIDE: usize = 10;
/// Bits of evidence (cases that could have contradicted the rule, times how unlikely agreement by chance is).
const IDENTIFIER_BITS: f64 = 6.0;
const OTHER_BITS: f64 = 30.0;
/// Values that must occur more than once before a column that is not an identifier, and that is incomplete or hardly
/// repeats, is believed.
const MIN_REPEATED: usize = 10;
/// Coincidences listed in the report.
const MAX_LISTED: usize = 12;

const GEOGRAPHY: [&str; 12] = [
    "zip", "zipcode", "postcode", "postal", "city", "town", "county", "state", "province", "region", "country", "code",
];

/// The geographic level a name ends in and what precedes it: `ship_city` is `(city, "ship")`.
fn place(name: &str) -> Option<(u8, String)> {
    let lower = name.to_lowercase();
    let words: Vec<&str> = lower.split(['_', ' ', '-']).filter(|w| *w != "name").collect();
    let level = words.iter().rev().find_map(|w| match *w {
        "zip" | "zipcode" | "postcode" | "postal" => Some(0),
        "city" | "town" => Some(1),
        "county" => Some(2),
        "state" | "province" => Some(3),
        "region" => Some(4),
        "country" => Some(5),
        _ => None,
    })?;
    let rest: Vec<&str> = words.into_iter().filter(|w| !GEOGRAPHY.contains(w)).collect();
    Some((level, rest.join("_")))
}

/// A rule of geography. A city's name does not decide its county or state (there are many Columbuses).
pub(crate) fn known(x: &str, a: &str) -> bool {
    match (place(x), place(a)) {
        (Some((from, of)), Some((to, whose))) if of == whose => {
            matches!((from, to), (0, 1..=5) | (1, 4..=5) | (2, 5) | (3, 4..=5) | (4, 5))
        }
        _ => false,
    }
}

struct Facts<'a> {
    names: &'a [String],
    e: Encoded,
    rows: usize,
    /// Fewer than `MIN_ROWS` rows.
    short: bool,
    /// Different values per column (an empty cell counts as one).
    distinct: Vec<usize>,
    /// Numbers, dates and measurements that are not identifiers.
    quantity: Vec<bool>,
    /// `single[x]`: the columns column `x` determines alone.
    single: Vec<HashSet<usize>>,
    /// The representative of each column's equivalence class.
    rep: Vec<usize>,
    index: HashMap<&'a str, usize>,
    chance: HashMap<(Option<usize>, usize), f64>,
    paired: std::sync::Mutex<HashMap<(usize, usize), usize>>,
}

impl<'a> Facts<'a> {
    fn new(t: &'a Table, fds: &[Fd], key: &[String]) -> Self {
        let names = t.columns_raw();
        let index: HashMap<&str, usize> = names.iter().enumerate().map(|(i, n)| (n.as_str(), i)).collect();
        let e = encode(t);
        let distinct: Vec<usize> = (0..names.len())
            .map(|c| e.values[c].len() - 1 + usize::from(e.codes[c].contains(&0)))
            .collect();
        let quantity: Vec<bool> = (0..names.len())
            .map(|c| {
                let sample: Vec<&String> = e.values[c][1..].iter().take(400).collect();
                let typed = sample
                    .iter()
                    .filter(|v| plain_number(v) || read_date(v).is_some() || starts_with_number(v))
                    .count();
                let long = sample.iter().filter(|v| v.len() > 200).count();
                !id_like(&names[c])
                    && (measure_like(&names[c]) || typed * 10 > sample.len() * 8 || long * 2 > sample.len())
                    && !code_shaped(&e.values[c])
            })
            .collect();
        let mut single: Vec<HashSet<usize>> = vec![HashSet::new(); names.len()];
        for f in fds.iter().filter(|f| f.lhs.len() == 1) {
            if let (Some(&x), Some(&a)) = (index.get(f.lhs[0].as_str()), index.get(f.rhs_name().as_str())) {
                single[x].insert(a);
            }
        }
        let is_key = |c: usize| key.len() == 1 && key[0] == names[c];
        let rep = (0..names.len())
            .map(|c| {
                std::iter::once(c)
                    .chain((0..names.len()).filter(|&d| d != c && single[c].contains(&d) && single[d].contains(&c)))
                    .max_by_key(|&d| {
                        (
                            is_key(d),
                            looks_like_identifier(&names[d]),
                            !quantity[d],
                            std::cmp::Reverse(d),
                        )
                    })
                    .unwrap_or(c)
            })
            .collect();
        Facts {
            names,
            rows: t.len(),
            short: t.len() < MIN_ROWS,
            distinct,
            quantity,
            single,
            rep,
            index,
            chance: HashMap::new(),
            paired: Default::default(),
            e,
        }
    }

    /// Bits against two entities agreeing on column `a` by chance, where column `level` tells the entities apart.
    fn surprise(&mut self, level: Option<usize>, a: usize) -> f64 {
        if let Some(b) = self.chance.get(&(level, a)) {
            return *b;
        }
        let mut seen = HashSet::new();
        let mut counts: HashMap<u32, f64> = HashMap::new();
        let mut n = 0.0;
        for r in 0..self.rows {
            if level.map_or(true, |d| seen.insert(self.e.codes[d][r])) {
                *counts.entry(self.e.codes[a][r]).or_default() += 1.0;
                n += 1.0;
            }
        }
        let agree: f64 = counts.values().map(|c| (c / n) * (c / n)).sum();
        let bits = -agree.max(1e-9).log2();
        self.chance.insert((level, a), bits);
        bits
    }

    /// `x` is the name of something that has an identifier, nearly one name per identifier (two breweries share a name).
    /// What it decides belongs to the identifier.
    fn labels_another(&self, x: usize, a: usize) -> bool {
        !id_like(&self.names[x])
            && place(&self.names[x]).is_none()
            && (0..self.names.len()).any(|d| {
                d != a
                    && d != x
                    && id_like(&self.names[d])
                    && self.distinct[d] < self.rows
                    && self.single[d].contains(&a)
                    && self.distinct[x] * 10 >= self.distinct[d] * 9
                    // An identifier used twice by mistake still names one thing.
                    && (self.single[d].contains(&x) || self.pairs(d, x) * 20 <= self.distinct[d] * 21)
            })
    }

    fn pairs(&self, d: usize, x: usize) -> usize {
        let count = || {
            let rows = self.e.codes[d].iter().copied().zip(self.e.codes[x].iter().copied());
            rows.collect::<HashSet<(u32, u32)>>().len()
        };
        match self.paired.lock() {
            Ok(mut known) => *known.entry((d, x)).or_insert_with(count),
            Err(_) => count(),
        }
    }

    /// The coarsest column that stands between the rows and the columns `xs` and `a`.
    fn level(&self, xs: &[usize], a: usize) -> Option<usize> {
        (0..self.names.len())
            .filter(|d| !xs.contains(d) && *d != a && self.single[*d].contains(&a))
            .filter(|d| xs.iter().all(|x| self.single[*d].contains(x)))
            .filter(|d| xs.len() > 1 || self.rep[*d] != self.rep[xs[0]])
            // In a few rows, nearly every column with long texts decides the others.
            .filter(|d| !self.short || id_like(&self.names[*d]))
            .min_by_key(|d| (self.distinct[*d], *d))
    }

    /// Evidence for the rule "column `x` decides column `a`".
    fn evidence(&mut self, x: usize, a: usize) -> f64 {
        let level = self.level(&[x], a);
        let entities = level.map_or(self.rows, |d| self.distinct[d]);
        entities.saturating_sub(self.distinct[x]) as f64 * self.surprise(level, a)
    }

    /// Evidence that all of `xs` together decide `a`, beyond what they decide without one of them.
    fn joint_evidence(&self, xs: &[usize], a: usize) -> f64 {
        let level = self.level(xs, a);
        let mut seen = HashSet::new();
        let rows: Vec<usize> = (0..self.rows)
            .filter(|&r| level.map_or(true, |d| seen.insert(self.e.codes[d][r])))
            .collect();
        // Up to three columns, so the codes of a row fit in one number.
        let part = |r: usize, skip: Option<usize>| -> u128 {
            let others = xs.iter().filter(|x| Some(**x) != skip);
            others.fold(0, |key, x| (key << 32) | u128::from(self.e.codes[*x][r]))
        };
        let whole: HashSet<u128> = rows.iter().map(|&r| part(r, None)).collect();
        if whole.len() == rows.len() {
            return 0.0;
        }
        xs.iter()
            .map(|&left_out| {
                // Per group of the other columns: rows, the values of `a`, and the combinations it splits into.
                type Group = (f64, HashMap<u32, f64>, HashSet<u32>);
                let mut groups: HashMap<u128, Group> = HashMap::new();
                for &r in &rows {
                    let g = groups.entry(part(r, Some(left_out))).or_default();
                    g.0 += 1.0;
                    *g.1.entry(self.e.codes[a][r]).or_default() += 1.0;
                    g.2.insert(self.e.codes[left_out][r]);
                }
                groups
                    .values()
                    .map(|(n, values, split)| {
                        let agree: f64 = values.values().map(|c| (c / n) * (c / n)).sum();
                        (n - split.len() as f64) * -agree.log2()
                    })
                    .sum::<f64>()
            })
            .fold(f64::INFINITY, f64::min)
    }
}

/// `37 patients`, `12 oz`, `98%`.
fn starts_with_number(v: &str) -> bool {
    let digits = v
        .bytes()
        .take_while(|b| b.is_ascii_digit() || matches!(b, b'.' | b','))
        .count();
    digits > 0
        && v[digits..]
            .trim_start()
            .chars()
            .all(|c| c.is_alphabetic() || matches!(c, '%' | '.' | ' '))
}

/// `material_english` is named after `material`, so it describes it.
fn named_after(a: &str, x: &str) -> bool {
    let (a, x) = (a.to_lowercase(), x.to_lowercase());
    a.strip_prefix(x.as_str())
        .is_some_and(|rest| rest.starts_with(['_', ' ', '-']) && rest.chars().any(char::is_alphabetic))
}

impl Facts<'_> {
    /// Bits of evidence that "column `x` decides column `a`" needs.
    fn needed(&self, x: usize, a: usize) -> f64 {
        if !self.short {
            return if id_like(&self.names[x]) {
                IDENTIFIER_BITS
            } else {
                OTHER_BITS
            };
        }
        if id_like(&self.names[x]) {
            0.0
        } else if named_after(&self.names[a], &self.names[x]) {
            IDENTIFIER_BITS
        } else {
            self.chance_bits()
        }
    }

    /// Two values of `x` occur more than once. One repeated value (`Knots`, four times) is a single case.
    fn repeats(&self, x: usize) -> bool {
        let mut count: HashMap<u32, usize> = HashMap::new();
        for c in self.e.codes[x].iter().filter(|c| **c != 0) {
            *count.entry(*c).or_default() += 1;
        }
        count.values().filter(|n| **n > 1).count() > 1
    }

    /// Evidence that no pair of columns is expected to reach by chance.
    fn chance_bits(&self) -> f64 {
        let n = self.names.len() as f64;
        (n * (n - 1.0)).max(2.0).log2()
    }

    fn joint_needed(&self) -> f64 {
        if self.short {
            // Pairs of columns that decide a third one.
            let n = self.names.len() as f64;
            self.chance_bits() + (n / 2.0).log2()
        } else {
            OTHER_BITS
        }
    }

    /// Only columns that belong to `x`, or never vary, lie between `x` and `a`.
    fn beside(&self, x: usize, a: usize, belongs: &HashSet<usize>) -> bool {
        (x.min(a) + 1..x.max(a)).all(|c| belongs.contains(&c) || self.distinct[c] < 2)
    }
}

/// Single columns that the miner leaves out as determinants because some of their cells are empty or their values hardly
/// repeat, though they name something: a postcode that 11 of 10,000 rows lack still decides its city. Returns the rules
/// `x -> a` that hold wherever `x` is filled in, with enough evidence, and are missing from `fds`.
pub fn overlooked(t: &Table, fds: &[Fd], key: &[String]) -> Vec<Fd> {
    if t.len() < MIN_ROWS || key.is_empty() {
        return Vec::new();
    }
    let mut f = Facts::new(t, fds, key);
    let columns = f.names.len();
    let mut found = Vec::new();
    for x in (0..columns).filter(|&x| !key.contains(&f.names[x])) {
        let filled: Vec<usize> = (0..f.rows).filter(|&r| f.e.codes[x][r] != 0).collect();
        let values = f.e.values[x].len() - 1;
        let blank = f.rows - filled.len();
        let hardly_repeats = values * 10 > filled.len() * 9;
        // A column that is mostly empty describes a few rows, not a thing they have in common.
        if f.quantity[x]
            || values < 2
            || values == filled.len()
            || blank * 2 > f.rows
            || (blank == 0 && !hardly_repeats)
        {
            continue;
        }
        for a in (0..columns).filter(|&a| a != x && !key.contains(&f.names[a])) {
            if f.distinct[a] < 2 || f.single[x].contains(&a) {
                continue;
            }
            // Without a value of `x`, the value of `a` needs a place of its own. That is for exceptions.
            let stray = (0..f.rows)
                .filter(|&r| f.e.codes[x][r] == 0 && f.e.codes[a][r] != 0)
                .count();
            if stray * 20 > f.rows {
                continue;
            }
            let mut first: Vec<Option<u32>> = vec![None; values + 1];
            let holds = filled.iter().all(|&r| {
                let v = f.e.codes[a][r];
                *first[f.e.codes[x][r] as usize].get_or_insert(v) == v
            });
            if !holds {
                continue;
            }
            // Only rows with both values count as evidence, once per entity.
            let level = f.level(&[x], a);
            let mut seen = HashSet::new();
            let mut per_value: HashMap<u32, usize> = HashMap::new();
            for &r in filled.iter().filter(|&&r| f.e.codes[a][r] != 0) {
                if level.map_or(true, |d| seen.insert(f.e.codes[d][r])) {
                    *per_value.entry(f.e.codes[x][r]).or_default() += 1;
                }
            }
            let cases: usize = per_value.values().map(|n| n - 1).sum();
            let repeated = per_value.values().filter(|n| **n > 1).count();
            let sure = known(&f.names[x], &f.names[a])
                || (cases as f64 * f.surprise(level, a) >= f.needed(x, a)
                    && (id_like(&f.names[x]) || repeated >= MIN_REPEATED));
            if sure {
                let coverage = filled.len() as f64 / f.rows as f64;
                found.push(Fd::new(
                    vec![f.names[x].clone()],
                    f.names[a].clone(),
                    1.0,
                    coverage,
                    0.0,
                    values as f64,
                ));
            }
        }
    }
    found
}

enum Judgement {
    Keep,
    /// Another column of the same class speaks for this one, or the dependent never varies.
    Redundant,
    Doubtful(String),
}

fn judge(f: &mut Facts, lhs: &[String], a: usize, entities: &HashSet<usize>) -> Judgement {
    let xs: Vec<usize> = lhs.iter().filter_map(|c| f.index.get(c.as_str()).copied()).collect();
    if xs.len() != lhs.len() {
        return Judgement::Keep;
    }
    if f.distinct[a] < 2 {
        return Judgement::Redundant;
    }
    if let [x] = xs[..] {
        if f.rep[x] != x || f.distinct[x] == f.rows || f.labels_another(x, a) {
            return Judgement::Redundant;
        }
        if known(&f.names[x], &f.names[a]) {
            return Judgement::Keep;
        }
        // The postcode that decides both keeps them: a city's name alone does not decide its county.
        let within = |d: usize| {
            known(&f.names[d], &f.names[x])
                && known(&f.names[d], &f.names[a])
                && f.single[d].contains(&x)
                && f.single[d].contains(&a)
        };
        if f.quantity[x] || (0..f.names.len()).any(within) {
            return Judgement::Redundant;
        }
        let repeats = !f.short || id_like(&f.names[x]) || f.repeats(x);
        if repeats && f.evidence(x, a) >= f.needed(x, a) {
            return Judgement::Keep;
        }
        return Judgement::Doubtful(
            "Holds on every row, but too few different cases could have contradicted it".into(),
        );
    }
    if !may_join(f, &xs, entities) || f.joint_evidence(&xs, a) < f.joint_needed() {
        Judgement::Redundant
    } else {
        Judgement::Keep
    }
}

/// Columns that could identify something together.
fn may_join(f: &Facts, xs: &[usize], entities: &HashSet<usize>) -> bool {
    let identifies = |x: &usize| id_like(&f.names[*x]) || entities.contains(x) || place(&f.names[*x]).is_some();
    xs.len() <= 3 && !xs.iter().any(|x| f.quantity[*x] || f.rep[*x] != *x) && xs.iter().all(identifies)
}

/// Keep the dependencies that should shape the schema. The others are replaced by "the key decides it". Returns the
/// coincidences worth showing.
pub fn keep_meaningful(t: &Table, fds: &mut Vec<Fd>, key: &[String], decisions: &Decisions) -> Vec<Verdict> {
    let textbook = t.len() < MIN_ROWS && t.columns_raw().len() < WIDE;
    if textbook || key.is_empty() || fds.is_empty() {
        return Vec::new();
    }
    let mut f = Facts::new(t, fds, key);
    let mut listed: Vec<Verdict> = Vec::new();
    let mut kept: Vec<Fd> = Vec::new();
    let mut entities: HashSet<usize> = HashSet::new();
    // Single columns first: what they establish as entities decides which combinations make sense.
    let (singles, joint): (Vec<Fd>, Vec<Fd>) = std::mem::take(fds).into_iter().partition(|d| d.lhs.len() == 1);
    let split = singles.len();
    let mut proven: Vec<bool> = Vec::new();
    let mut all = singles;
    all.extend(joint);
    for i in 0..all.len() {
        if i == split {
            // The costly test, for all combinations at once.
            proven = crate::par_map(&all[split..], |d| {
                let xs: Vec<usize> = d.lhs.iter().filter_map(|c| f.index.get(c.as_str()).copied()).collect();
                let a = f.index.get(d.rhs_name().as_str());
                a.is_some_and(|&a| {
                    f.distinct[a] > 1 && may_join(&f, &xs, &entities) && f.joint_evidence(&xs, a) >= f.joint_needed()
                })
            });
        }
        let d = all[i].clone();
        let rhs = d.rhs_name();
        let Some(&a) = f.index.get(rhs.as_str()) else {
            kept.push(d);
            continue;
        };
        if same_set(&d.lhs, key) {
            if f.distinct[a] > 1 {
                kept.push(d);
            }
            continue;
        }
        // A verdict settles a doubt. That a rule is real does not make a second table for an entity that has one.
        let judgement = match i.checked_sub(split) {
            Some(k) if proven[k] => Judgement::Keep,
            Some(_) => Judgement::Redundant,
            None => judge(&mut f, &d.lhs, a, &entities),
        };
        let judged = match (judgement, decisions.verdict(&d.lhs, &rhs)) {
            (Judgement::Redundant, _) => Judgement::Redundant,
            (_, Some(v)) if v.real => Judgement::Keep,
            (_, Some(v)) => Judgement::Doubtful(v.reason.clone()),
            (judged, None) => judged,
        };
        match judged {
            Judgement::Keep => {
                if let [x] = &d.lhs[..] {
                    entities.insert(f.index[x.as_str()]);
                }
                kept.push(d);
            }
            Judgement::Doubtful(reason) if f.short || listed.len() < MAX_LISTED => listed.push(Verdict {
                determinant: d.lhs,
                dependent: rhs,
                real: false,
                reason,
            }),
            _ => {}
        }
    }
    // With few rows, a weak rule about something established is believed if the column stands beside it: in
    // `prefix, buyer, role, date`, the prefix belongs to the buyer that decides the date.
    if f.short {
        let mut again = true;
        while again {
            again = false;
            for v in std::mem::take(&mut listed) {
                let (x, a) = (f.index[v.determinant[0].as_str()], f.index[v.dependent.as_str()]);
                let own = |d: &&Fd| d.lhs.len() == 1 && d.lhs[0] == f.names[x];
                let belongs: HashSet<usize> = kept
                    .iter()
                    .filter(own)
                    .map(|d| f.index[d.rhs_name().as_str()])
                    .collect();
                let refuted = decisions.verdict(&v.determinant, &v.dependent).is_some();
                let taken = entities.contains(&a)
                    || kept
                        .iter()
                        .any(|d| d.rhs_name() == v.dependent && !same_set(&d.lhs, key) && d.lhs != v.determinant);
                if !refuted && !taken && entities.contains(&x) && f.beside(x, a, &belongs) {
                    kept.push(Fd::new(v.determinant, v.dependent, 1.0, 1.0, 0.0, f.distinct[x] as f64));
                    again = true;
                } else {
                    listed.push(v);
                }
            }
        }
    }
    listed.truncate(MAX_LISTED);
    // A column that never varies says nothing about where it belongs; its neighbours do.
    let varies = |c: &usize| f.distinct[*c] > 1;
    let decides = |x: &str, c: usize, kept: &[Fd]| {
        x == f.names[c]
            || kept
                .iter()
                .any(|d| d.lhs.len() == 1 && d.lhs[0] == x && d.rhs_name() == f.names[c])
    };
    for c in (0..f.names.len()).filter(|c| !varies(c) && !key.contains(&f.names[*c])) {
        let before = (0..c).rev().find(varies);
        let after = (c + 1..f.names.len()).find(varies);
        // A constant country belongs to the largest place there is a table for.
        let region = (0..f.names.len())
            .filter(|x| entities.contains(x) && !key.contains(&f.names[*x]) && known(&f.names[*x], &f.names[c]))
            .max_by_key(|x| place(&f.names[*x]).map(|p| p.0));
        let home = match (before, after) {
            _ if region.is_some() => region,
            (Some(p), Some(q)) => (0..f.names.len())
                .filter(|x| entities.contains(x) && !key.contains(&f.names[*x]))
                .find(|&x| decides(&f.names[x], p, &kept) && decides(&f.names[x], q, &kept)),
            _ => None,
        };
        if let Some(x) = home {
            kept.push(Fd::new(
                vec![f.names[x].clone()],
                f.names[c].clone(),
                1.0,
                1.0,
                0.0,
                f.distinct[x] as f64,
            ));
        }
    }
    let by_key: HashSet<String> = kept
        .iter()
        .filter(|d| same_set(&d.lhs, key))
        .map(Fd::rhs_name)
        .collect();
    for c in f.names.iter().filter(|c| !key.contains(c) && !by_key.contains(*c)) {
        kept.push(Fd::new(key.to_vec(), c.clone(), 1.0, 1.0, 0.0, f.rows as f64));
    }
    *fds = kept;
    listed
}

/// The dependencies a language model should judge: single columns that name something, where the rules above decide on
/// evidence alone.
pub fn worth_asking(t: &Table, fds: &[Fd]) -> Vec<(Vec<String>, String)> {
    let mut f = Facts::new(t, fds, &[]);
    let mut out: Vec<(f64, Vec<String>, String)> = Vec::new();
    for d in fds.iter().filter(|d| d.lhs.len() == 1) {
        let rhs = d.rhs_name();
        let (Some(&x), Some(&a)) = (f.index.get(d.lhs[0].as_str()), f.index.get(rhs.as_str())) else {
            continue;
        };
        let names_something =
            f.rep[x] == x && !f.labels_another(x, a) && !f.quantity[x] && f.distinct[x] < f.rows && f.distinct[a] > 1;
        let settled = known(&f.names[x], &f.names[a]) || (id_like(&f.names[x]) && f.rows - f.distinct[x] >= 30);
        let judged = matches!(judge(&mut f, &d.lhs, a, &HashSet::new()), Judgement::Redundant);
        if names_something && !settled && !judged {
            out.push((f.evidence(x, a), d.lhs.clone(), rhs));
        }
    }
    // Pairs of columns that would become a table of their own.
    if let Some(key) = (0..f.names.len()).find(|c| f.distinct[*c] == f.rows) {
        let mut kept = fds.to_vec();
        keep_meaningful(t, &mut kept, &[f.names[key].clone()], &Decisions::default());
        out.extend(
            kept.iter()
                .filter(|d| d.lhs.len() > 1)
                .map(|d| (-1.0, d.lhs.clone(), d.rhs_name())),
        );
    }
    // The weakest evidence first: those are the likely coincidences.
    out.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| (&a.1, &a.2).cmp(&(&b.1, &b.2))));
    out.into_iter().map(|(_, l, r)| (l, r)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::Cell;

    #[test]
    fn geography() {
        assert!(known("zip", "city") && known("ship_city", "ship_region") && known("City Code", "region"));
        assert!(!known("city", "state") && !known("ship_city", "bill_region") && !known("state", "city"));
        assert!(starts_with_number("37 patients") && starts_with_number("98%") && !starts_with_number("2nd-street 4"));
    }

    /// Four purchases of 14 objects in a sheet of 11 columns: the buyer decides the date, and nothing else is a rule.
    #[test]
    fn short_wide_tables_need_evidence_too() {
        let names = [
            "object", "prefix", "buyer", "date", "title", "culture", "period", "dated", "size", "medium", "colour",
        ];
        let mut t = Table::with_columns(&names);
        for (i, b) in [0, 0, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3].into_iter().enumerate() {
            let row = [
                format!("O{i}"),
                if b < 3 {
                    "bought in 1898 from"
                } else {
                    "bought in 1899 from"
                }
                .into(),
                format!("Buyer {}", ["A", "B", "C", "D"][b]),
                format!("1898-0{}-01", b + 1),
                format!("Title {i}"),
                format!("Culture {}", i / 2),
                if b < 3 { "" } else { "late" }.into(),
                format!("c{i}"),
                format!("{i} cm"),
                format!("m{}", i % 5),
                format!("k{}", i % 7),
            ];
            t.push_row(row.map(Cell::str).to_vec());
        }
        let fd = |l: &str, r: &str| Fd::new(vec![l.into()], r.into(), 1.0, 1.0, 0.0, 1.0);
        let mut fds: Vec<Fd> = names[1..].iter().map(|c| fd("object", c)).collect();
        fds.extend([
            fd("buyer", "date"),
            fd("date", "buyer"),
            fd("buyer", "prefix"),
            fd("buyer", "period"),
            fd("prefix", "period"),
            fd("period", "prefix"),
        ]);
        keep_meaningful(&t, &mut fds, &["object".into()], &Decisions::default());
        let mut rules: Vec<(String, String)> = fds
            .iter()
            .filter(|f| f.lhs != ["object"])
            .map(|f| (f.lhs[0].clone(), f.rhs_name()))
            .collect();
        rules.sort();
        let want = [("buyer", "date"), ("buyer", "prefix")].map(|(a, b)| (a.to_string(), b.to_string()));
        assert_eq!(rules, want);
        assert!(named_after("Material English", "material") && !named_after("Place 2", "Place"));
    }

    /// 200 visits to 20 clinics in 16 districts: `district -> open` holds because few districts have two clinics.
    #[test]
    fn evidence_is_counted_per_entity() {
        let mut t = Table::with_columns(&["visit_id", "clinic_id", "district", "open"]);
        for i in 0..200 {
            let c = i % 20;
            let open = if c % 16 < 8 { "yes" } else { "no" };
            t.push_row(
                [format!("{i}"), format!("K{c}"), format!("D{}", c % 16), open.into()]
                    .map(Cell::str)
                    .to_vec(),
            );
        }
        let fd = |l: &str, r: &str| Fd::new(vec![l.into()], r.into(), 1.0, 1.0, 0.0, 1.0);
        let mut fds = vec![
            fd("visit_id", "clinic_id"),
            fd("visit_id", "district"),
            fd("visit_id", "open"),
            fd("clinic_id", "district"),
            fd("clinic_id", "open"),
            fd("district", "open"),
        ];
        let listed = keep_meaningful(&t, &mut fds, &["visit_id".into()], &Decisions::default());
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].determinant, ["district"]);
        let has = |l: &str, r: &str| fds.iter().any(|f| f.lhs == [l] && f.rhs_name() == r);
        assert!(has("clinic_id", "open") && has("clinic_id", "district") && !has("district", "open"));
    }
}
