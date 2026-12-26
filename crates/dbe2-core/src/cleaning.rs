//! Repairing messy data before dependencies are mined.
//!
//! Only dependencies that hold on every row shape the schema, so one misspelt city or one date in another format is
//! enough to hide a real rule and leave entities unsplit. This step repairs what the data itself settles:
//!
//! 1. placeholders for "no value" (`-`, `?`, `#N/A`), stray whitespace, mixed number and date formats;
//! 2. spellings that differ only in case, spacing or punctuation;
//! 3. cells that contradict a dependency nearly every other row obeys (a typo, a gap, or a conflicting value).
//!
//! What the data does not settle is reported, not changed, unless a language model's answer ([`crate::agent`])
//! decides it. Model answers are only ever choices between values and columns that exist in the table. Every repair is
//! listed in the [`CleaningReport`] with an id, and a repair whose id is in `keep` is not made.

use crate::table::{Cell, Table};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// "Treat `from` as `to`", confirmed by the model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Merge {
    pub column: String,
    pub from: String,
    pub to: String,
    pub reason: String,
}

/// Whether `determinant -> dependent` is a rule of the domain or a coincidence of the rows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Verdict {
    pub determinant: Vec<String>,
    pub dependent: String,
    pub real: bool,
    pub reason: String,
}

/// The validated answers for one table.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Decisions {
    pub merges: Vec<Merge>,
    pub dependencies: Vec<Verdict>,
    /// Ids of the rule-based repairs the model approved; nothing else is repaired. `None`: every repair is made.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approved: Option<HashSet<String>>,
}

impl Decisions {
    /// The verdict on `determinant -> dependent`, if the model gave one.
    pub fn verdict(&self, determinant: &[String], dependent: &str) -> Option<&Verdict> {
        self.dependencies
            .iter()
            .find(|v| v.dependent == dependent && crate::types::same_set(&v.determinant, determinant))
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Repair {
    /// Stable across runs of the same data, so the user can keep the original values of one repair.
    pub id: String,
    pub kind: &'static str,
    pub column: String,
    pub from: String,
    pub to: String,
    pub cells: usize,
    /// `rule` (settled by the data) or `model` (settled by the language model's answer).
    pub source: &'static str,
    pub reason: String,
}

/// Something that looks wrong and was left as it is.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    pub kind: &'static str,
    pub column: String,
    pub message: String,
    pub cells: usize,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleaningReport {
    pub table: String,
    pub cells_changed: usize,
    pub rows_removed: usize,
    pub repairs: Vec<Repair>,
    pub issues: Vec<Issue>,
    /// Dependencies that hold on every row but were judged coincidental, and so do not shape the schema.
    pub ignored_dependencies: Vec<Verdict>,
}

impl CleaningReport {
    pub fn is_empty(&self) -> bool {
        self.repairs.is_empty() && self.issues.is_empty() && self.ignored_dependencies.is_empty()
    }
}

/// A dependency that nearly every row obeys, and the first value that breaks it.
#[derive(Clone, Debug)]
pub struct NearRule {
    pub determinant: String,
    pub dependent: String,
    pub conflicts: usize,
    pub support: usize,
    /// `(determinant value, usual value, conflicting value)`.
    pub example: (String, String, String),
}

/// Two similar values of a column, the first much rarer.
#[derive(Clone, Debug, PartialEq)]
pub struct Lookalike {
    pub column: String,
    pub from: String,
    pub to: String,
}

/// What the rules left open.
#[derive(Clone, Debug, Default)]
pub struct Open {
    pub near_rules: Vec<NearRule>,
    pub lookalikes: Vec<Lookalike>,
}

/// A column whose name says it identifies something.
pub fn id_like(name: &str) -> bool {
    re!(r"(?i)(^|[_\s-])(id|ids|code|key|no|nr|num|number|sku|isbn|ean|upc|uuid|guid|email|ssn|vin|iban)$|[a-z](Id|ID|Code|No|Number)$")
        .is_match(name)
}

/// A column that records a measurement or a state, which may differ between rows about the same thing.
pub(crate) fn measure_like(name: &str) -> bool {
    re!(r"(?i)(price|cost|amount|total|qty|quantity|count|score|grade|mark|rate|status|state_of|balance|stock|weight|salary|average|avg|discount|tax|percent|rating|comment|note|remark|description)")
        .is_match(name)
}

/// A column whose exact text matters (case included).
fn opaque(name: &str) -> bool {
    re!(r"(?i)(hash|token|password|secret|signature|checksum|base64|url|path)").is_match(name)
}

/// `12`, `-3.5`, `5.`, `.5`. Runs on every value of every column, so no regular expression.
pub(crate) fn plain_number(s: &str) -> bool {
    let (mut digits, mut dots) = (0usize, 0usize);
    for b in s.strip_prefix(['-', '+']).unwrap_or(s).bytes() {
        match b {
            b'0'..=b'9' => digits += 1,
            b'.' => dots += 1,
            _ => return false,
        }
    }
    digits > 0 && dots <= 1
}

/// `$1,200.50`, `1,200`, `USD 12` as a plain number.
fn money(s: &str) -> Option<String> {
    let t = re!(r"(?i)^\s*(-?)\s*(?:[$€£¥₹৳]|usd|eur|gbp|bdt|inr)?\s*(-?[0-9][0-9,]*(?:\.[0-9]+)?)\s*(?:[$€£¥₹৳]|usd|eur|gbp|bdt|inr)?\s*$")
        .captures(s)?;
    let digits = &t[2];
    if digits.contains(',') && !re!(r"^-?[0-9]{1,3}(,[0-9]{3})+(\.[0-9]+)?$").is_match(digits) {
        return None;
    }
    Some(format!("{}{}", &t[1], digits.replace(',', "")))
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum DateForm {
    Iso,
    YearFirst,
    Numeric,
    Named,
}

pub(crate) type ReadDate = (DateForm, u32, u32, u32);

/// A date as `(form, year, a, b)`: `a, b` are month and day, except for [`DateForm::Numeric`], whose order is open.
pub(crate) fn read_date(s: &str) -> Option<ReadDate> {
    // Most values are not dates; tell without the patterns below.
    if !(8..=24).contains(&s.len()) {
        return None;
    }
    let (mut digits, mut dots, mut separated) = (0, 0, false);
    for (i, b) in s.bytes().enumerate() {
        match b {
            b'0'..=b'9' => digits += 1,
            b'.' => dots += 1,
            b'-' | b'/' | b' ' if i > 0 => separated = true,
            _ => {}
        }
    }
    if digits < 5 || !(separated || dots == 2) {
        return None;
    }
    let n = |t: &str| t.parse::<u32>().unwrap_or(0);
    if let Some(c) = re!(r"^([0-9]{4})([-/.])([0-9]{1,2})([-/.])([0-9]{1,2})$").captures(s) {
        let iso = &c[2] == "-" && &c[4] == "-" && c[3].len() == 2 && c[5].len() == 2;
        let form = if iso { DateForm::Iso } else { DateForm::YearFirst };
        return Some((form, n(&c[1]), n(&c[3]), n(&c[5])));
    }
    if let Some(c) = re!(r"^([0-9]{1,2})[-/.]([0-9]{1,2})[-/.]([0-9]{4})$").captures(s) {
        return Some((DateForm::Numeric, n(&c[3]), n(&c[1]), n(&c[2])));
    }
    let month = |m: &str| {
        const M: [&str; 12] = [
            "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
        ];
        let m = m.to_lowercase();
        M.iter().position(|x| m.starts_with(x)).map(|i| i as u32 + 1)
    };
    if let Some(c) =
        re!(r"(?i)^([0-9]{1,2})(?:st|nd|rd|th)?[\s-]+(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[a-z]*\.?,?[\s-]+([0-9]{4})$")
            .captures(s)
    {
        return Some((DateForm::Named, n(&c[3]), month(&c[2])?, n(&c[1])));
    }
    if let Some(c) =
        re!(r"(?i)^(jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)[a-z]*\.?\s+([0-9]{1,2})(?:st|nd|rd|th)?,?\s+([0-9]{4})$")
            .captures(s)
    {
        return Some((DateForm::Named, n(&c[3]), month(&c[1])?, n(&c[2])));
    }
    None
}

/// A clock time as minutes after midnight, with a date or a remark beside it or not: `6:55 a.m.`, `Thu 20:00`,
/// `12/02/2011 6:55 a.m.`, `7:10aDec 1`. The flag tells whether the value is the time alone.
fn read_time(s: &str) -> Option<(u32, bool)> {
    if s.len() > 60 || !s.contains(':') {
        return None;
    }
    let c = re!(r"(?i)(?:^|[\s(])([0-9]{1,2}):([0-9]{2})(?::[0-9]{2})?\s*(a\.?m\.?|p\.?m\.?|a|p)?").captures(s)?;
    let (h, m) = (c[1].parse::<u32>().ok()?, c[2].parse::<u32>().ok()?);
    if h > 23 || m > 59 {
        return None;
    }
    let h = match c.get(3).map(|x| x.as_str().to_lowercase()) {
        Some(half) if h <= 12 => h % 12 + if half.starts_with('p') { 12 } else { 0 },
        _ => h,
    };
    Some((h * 60 + m, c[0].len() == s.len()))
}

fn iso_date(y: u32, m: u32, d: u32) -> Option<String> {
    let s = format!("{y:04}-{m:02}-{d:02}");
    crate::data_utils::is_date_value(&s).then_some(s)
}

/// Edit distance with adjacent swaps, or `None` above `max`.
fn distance(a: &str, b: &str, max: usize) -> Option<usize> {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > max {
        return None;
    }
    let mut two: Vec<usize> = vec![0; b.len() + 1];
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                cur[j] = cur[j].min(two[j - 2] + 1);
            }
        }
        if cur.iter().min().is_some_and(|m| *m > max) {
            return None;
        }
        two = std::mem::replace(&mut prev, cur);
    }
    Some(prev[b.len()]).filter(|d| *d <= max)
}

fn has_digit(s: &str) -> bool {
    s.bytes().any(|b| b.is_ascii_digit())
}

/// One is a likely misspelling of the other. Values with digits never are: `A1` and `A2` are different codes.
fn misspelt(a: &str, b: &str) -> bool {
    let len = a.chars().count().min(b.chars().count());
    if len < 4 || has_digit(a) || has_digit(b) {
        return false;
    }
    distance(&a.to_lowercase(), &b.to_lowercase(), if len >= 8 { 2 } else { 1 }).is_some()
}

/// Digits as `9`, letters as `a`: `ami-7b` is `aaa-9a`.
fn shape(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            _ if c.is_ascii_digit() => '9',
            _ if c.is_alphabetic() => 'a',
            _ => c,
        })
        .collect()
}

/// How many characters of `b` have one and the same character written over them in `a`: 3 for `x00xx` and `10011`.
/// 0 if the texts differ in another way.
fn written_over(a: &str, b: &str) -> usize {
    let len = a.chars().count();
    if len < 5 || len != b.chars().count() {
        return 0;
    }
    let over: Vec<char> = a
        .chars()
        .zip(b.chars())
        .filter(|(x, y)| x != y)
        .map(|(x, _)| x)
        .collect();
    let one = over.iter().all(|c| *c == over[0] && !c.is_ascii_digit());
    if one && over.len() * 3 < len * 2 {
        over.len()
    } else {
        0
    }
}

/// `a` could be a damaged copy of `b`: few letters differ, and no digit was exchanged for another one. A damaged digit
/// shows by its shape (`1xx19` among five-digit numbers), which the caller checks (`foreign`).
fn damaged(a: &str, b: &str, foreign: bool) -> bool {
    // Another number, date or time is another value.
    if plain_number(a) || read_date(a).is_some() || read_time(a).is_some() {
        return false;
    }
    let len = a.chars().count();
    if written_over(a, b) > 0 {
        return true;
    }
    let digits = |s: &str| s.chars().filter(char::is_ascii_digit).collect::<String>();
    if !foreign && digits(a) != digits(b) {
        return false;
    }
    let max = if len >= 4 { len.div_ceil(3) } else { 1 };
    distance(&a.to_lowercase(), &b.to_lowercase(), max).is_some()
}

/// Either text could be a damaged copy of the other.
pub(crate) fn alike(a: &str, b: &str) -> bool {
    damaged(a, b, false) || damaged(b, a, false)
}

/// The part of a spelling that carries meaning.
fn fingerprint(s: &str) -> String {
    let strict = has_digit(s);
    // `12 oz.` is `12 oz`.
    let s = match s.strip_suffix('.') {
        Some(t) if t.ends_with(char::is_alphabetic) => t,
        _ => s,
    };
    // `12 ounces` is `12 oz`.
    let unit = match s.rsplit_once(' ') {
        Some((number, unit)) if strict && plain_number(number) => match unit.to_lowercase().as_str() {
            "ounce" | "ounces" => "oz",
            "pound" | "pounds" | "lbs" => "lb",
            "kilogram" | "kilograms" | "kgs" => "kg",
            "gram" | "grams" => "g",
            "liter" | "liters" | "litre" | "litres" => "l",
            "inch" | "inches" => "in",
            "minutes" | "minute" | "mins" => "min",
            "hours" | "hour" | "hrs" => "hr",
            _ => "",
        },
        _ => "",
    };
    if !unit.is_empty() {
        return s.split(' ').next().unwrap_or("").to_string() + unit;
    }
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_whitespace() || (!strict && matches!(c, '.' | ',' | '\'' | '’' | '"' | '-' | '_')) {
            continue;
        }
        out.extend(c.to_lowercase());
    }
    out
}

fn cell_text(row: &[Cell], c: usize) -> &str {
    row.get(c).and_then(Cell::as_str).unwrap_or("")
}

fn counts(t: &Table, c: usize) -> HashMap<String, usize> {
    let mut m: HashMap<&str, usize> = HashMap::new();
    for row in &t.rows {
        let v = cell_text(row, c);
        if !v.is_empty() {
            *m.entry(v).or_default() += 1;
        }
    }
    m.into_iter().map(|(k, n)| (k.to_string(), n)).collect()
}

/// The distinct values of one column with how often each occurs. Values are counted once and replaced here; the rows
/// are touched only at the end, and only when something changed.
struct Values {
    name: String,
    counts: HashMap<String, usize>,
    /// Original value to its replacement.
    map: HashMap<String, String>,
}

impl Values {
    fn of(t: &Table, c: usize) -> Self {
        Values {
            name: t.columns_raw()[c].clone(),
            counts: counts(t, c),
            map: HashMap::new(),
        }
    }

    fn replace(&mut self, pairs: &[(&String, &String)]) {
        let taken: Vec<(&String, usize)> = pairs
            .iter()
            .filter_map(|(from, to)| Some((*to, self.counts.remove(*from)?)))
            .collect();
        for (to, n) in taken {
            if !to.is_empty() {
                *self.counts.entry(to.clone()).or_default() += n;
            }
        }
        let next: HashMap<&str, &str> = pairs.iter().map(|(f, to)| (f.as_str(), to.as_str())).collect();
        for v in self.map.values_mut() {
            if let Some(to) = next.get(v.as_str()) {
                *v = to.to_string();
            }
        }
        for (from, to) in pairs {
            self.map.entry(from.to_string()).or_insert_with(|| to.to_string());
        }
    }
}

fn apply(t: &mut Table, c: usize, map: &HashMap<String, String>) {
    if map.is_empty() {
        return;
    }
    for row in &mut t.rows {
        if let Some(to) = map.get(cell_text(row, c)) {
            row[c] = Cell::str(to.clone());
        }
    }
}

struct Cleaner<'a> {
    keep: &'a HashSet<String>,
    approved: Option<&'a HashSet<String>>,
    report: CleaningReport,
}

impl<'a> Cleaner<'a> {
    fn new(table: &str, decisions: &'a Decisions, keep: &'a HashSet<String>) -> Self {
        Cleaner {
            keep,
            approved: decisions.approved.as_ref(),
            report: CleaningReport {
                table: table.to_string(),
                ..Default::default()
            },
        }
    }

    /// The user keeps the original, or the model did not approve this repair.
    fn refused(&self, id: &str) -> bool {
        self.keep.contains(id) || self.approved.is_some_and(|a| !a.contains(id))
    }

    fn id(&self, kind: &str, column: &str, from: &str, to: &str) -> String {
        format!("{}/{kind}/{column}/{from}/{to}", self.report.table)
    }

    /// Replace values of column `c` by `map`. With `each`, every value pair is a repair of its own; otherwise the whole
    /// change is one repair, shown by its first example.
    fn replace(
        &mut self,
        values: &mut Values,
        map: &HashMap<String, String>,
        how: (&'static str, &'static str, bool),
        reason: &dyn Fn(&str, &str) -> String,
    ) {
        let (kind, source, each) = how;
        let column = values.name.clone();
        let mut pairs: Vec<(&String, &String)> = map.iter().filter(|(f, to)| f != to).collect();
        pairs.sort();
        if !each && self.refused(&self.id(kind, &column, "", "")) {
            return;
        }
        pairs.retain(|(f, to)| !each || !self.refused(&self.id(kind, &column, f, to)));
        if pairs.is_empty() {
            return;
        }
        pairs.retain(|(f, _)| values.counts.contains_key(*f));
        let done: HashMap<&str, usize> = pairs.iter().map(|(f, _)| (f.as_str(), values.counts[*f])).collect();
        let total: usize = done.values().sum();
        if total == 0 {
            return;
        }
        self.report.cells_changed += total;
        values.replace(&pairs);
        let listed = if each { &pairs[..] } else { &pairs[..1] };
        for (from, to) in listed {
            self.report.repairs.push(Repair {
                id: if each {
                    self.id(kind, &column, from, to)
                } else {
                    self.id(kind, &column, "", "")
                },
                kind,
                column: column.clone(),
                from: from.to_string(),
                to: to.to_string(),
                cells: if each { done[from.as_str()] } else { total },
                source,
                reason: reason(from, to),
            });
        }
    }

    fn issue(&mut self, kind: &'static str, column: &str, cells: usize, message: String) {
        self.report.issues.push(Issue {
            kind,
            column: column.to_string(),
            message,
            cells,
        });
    }

    fn whitespace(&mut self, values: &mut Values) {
        let odd = |ch: char| {
            matches!(
                ch,
                '\u{a0}' | '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{feff}' | '\u{202f}' | '\t' | '\n' | '\r'
            )
        };
        let mut map = HashMap::new();
        for v in values.counts.keys() {
            if v.contains("  ") || v.contains(odd) {
                let kept: String = v
                    .chars()
                    .filter(|ch| !matches!(ch, '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{feff}'))
                    .collect();
                // Line breaks separate paragraphs of a long text; leave those alone.
                if !(kept.contains('\n') && kept.len() > 80) {
                    map.insert(v.to_string(), kept.split_whitespace().collect::<Vec<_>>().join(" "));
                }
            }
        }
        self.replace(values, &map, ("whitespace", "rule", false), &|_, _| {
            "Extra or invisible spaces removed".into()
        });
    }

    fn placeholders(&mut self, values: &mut Values) {
        const ALWAYS: [&str; 17] = [
            "-", "--", "---", "–", "—", "?", "??", "???", "#n/a", "#ref!", "#value!", "#div/0!", "#name?", "<na>",
            "n.a.", "(blank)", "(null)",
        ];
        let all = &values.counts;
        let total: usize = all.values().sum();
        let typed = all
            .iter()
            .filter(|(v, _)| plain_number(v) || read_date(v).is_some() || read_time(v).is_some())
            .map(|(_, n)| n)
            .sum::<usize>();
        let is_typed = typed * 10 >= total * 7;
        let hits: HashMap<String, String> = all
            .keys()
            .filter(|v| v.len() <= 14 && !v.as_bytes()[0].is_ascii_digit())
            .filter(|v| {
                let l = v.to_lowercase();
                ALWAYS.contains(&l.as_str()) || (is_typed && NO_VALUE.contains(&l.as_str()))
            })
            .map(|v| (v.clone(), String::new()))
            .collect();
        let n: usize = hits.keys().map(|v| all[v]).sum();
        // A column of signs or flags ("+", "-") is data, not gaps.
        if n * 2 > total || all.contains_key("+") {
            return;
        }
        self.replace(values, &hits, ("placeholder", "rule", true), &|_, _| {
            "Stands for a missing value".into()
        });
    }

    fn numbers(&mut self, values: &mut Values) {
        let name = values.name.clone();
        if id_like(&name) {
            return;
        }
        let all = &values.counts;
        let total: usize = all.values().sum();
        let plain: usize = all.iter().filter(|(v, _)| plain_number(v)).map(|(_, n)| n).sum();
        let signed: usize = all
            .iter()
            .filter(|(v, _)| v.strip_suffix('%').is_some_and(plain_number))
            .map(|(_, n)| n)
            .sum();
        let grouped: usize = all
            .iter()
            .filter(|(v, _)| v.contains(',') && money(v).is_some())
            .map(|(_, n)| n)
            .sum();
        let plain = plain + grouped;
        if total == 0 || plain * 2 < total || (plain + signed) * 10 < total * 7 {
            return;
        }
        let map: HashMap<String, String> = all
            .keys()
            .filter(|v| !plain_number(v))
            .filter_map(|v| money(v).map(|m| (v.clone(), m)))
            .collect();
        self.replace(values, &map, ("number", "rule", false), &|_, _| {
            "Written as a plain number, like the rest of the column".into()
        });
        // `0.09%` among `0.05`, `0.07`: the sign adds nothing when both stand for the same scale.
        let mean = |percent: bool| {
            let part = values.counts.iter().filter_map(|(v, n)| match v.strip_suffix('%') {
                Some(x) if percent && plain_number(x.trim()) => Some((x.trim().parse::<f64>().ok()?.abs(), *n as f64)),
                None if !percent && plain_number(v) => Some((v.parse::<f64>().ok()?.abs(), *n as f64)),
                _ => None,
            });
            let (sum, n) = part.fold((0.0, 0.0), |(s, m), (v, n)| (s + v * n, m + n));
            sum / n
        };
        let scale = mean(true) / mean(false);
        if (0.33..=3.0).contains(&scale) {
            let map = values
                .counts
                .keys()
                .filter_map(|v| Some((v.clone(), v.strip_suffix('%')?.trim().to_string())))
                .filter(|(_, v)| plain_number(v))
                .collect();
            self.replace(values, &map, ("percent", "rule", false), &|_, _| {
                "The rest of the column has the same scale without the percent sign".into()
            });
        }
        // `0.052000000000000005` is a rounding artefact of 0.052.
        let map = values
            .counts
            .keys()
            .filter(|v| plain_number(v) && v.contains('.') && v.bytes().filter(u8::is_ascii_digit).count() >= 16)
            .filter_map(|v| {
                let short = format!("{:.12}", v.parse::<f64>().ok()?);
                let short = short.trim_end_matches('0').trim_end_matches('.').to_string();
                (short.len() + 5 < v.len() && short.bytes().any(|b| (b'1'..=b'9').contains(&b)))
                    .then(|| (v.clone(), short))
            })
            .collect();
        self.replace(values, &map, ("number", "rule", false), &|_, _| {
            "Digits left by computer rounding removed".into()
        });
        // `25`, `25.0` and `25.00` are one value; the most common spelling stays.
        let mut same: HashMap<String, Vec<(String, usize)>> = HashMap::new();
        for (v, &n) in &values.counts {
            let key = v.trim_start_matches('+');
            let key = if key.contains('.') {
                key.trim_end_matches('0').trim_end_matches('.')
            } else {
                key
            };
            if key != v && plain_number(v) {
                same.entry(key.to_string()).or_default().push((v.clone(), n));
            }
        }
        // The shortest spelling itself, where another one occurs.
        for (key, group) in &mut same {
            if let Some(&n) = values.counts.get(key) {
                group.push((key.clone(), n));
            }
        }
        self.unify(values, same, "number", "The same number written another way");
        let odd: Vec<String> = {
            let mut v: Vec<String> = values.counts.keys().filter(|v| !plain_number(v)).cloned().collect();
            v.sort();
            v
        };
        if !odd.is_empty() {
            let n = odd.len();
            self.issue(
                "type",
                &name,
                n,
                format!(
                    "{n} value(s) are not numbers in a numeric column, for example “{}”",
                    odd[0]
                ),
            );
        }
        let mut nums: Vec<f64> = values
            .counts
            .iter()
            .filter(|(v, _)| plain_number(v))
            .filter_map(|(v, n)| Some((v.parse::<f64>().ok()?, *n)))
            .flat_map(|(v, n)| std::iter::repeat(v).take(n))
            .collect();
        if nums.len() >= 20 {
            nums.sort_by(f64::total_cmp);
            let (q1, q3) = (nums[nums.len() / 4], nums[nums.len() * 3 / 4]);
            let reach = (q3 - q1) * 10.0;
            let far: Vec<f64> = nums
                .iter()
                .copied()
                .filter(|v| reach > 0.0 && (*v < q1 - reach || *v > q3 + reach))
                .collect();
            if !far.is_empty() && far.len() * 50 <= nums.len() {
                self.issue(
                    "outlier",
                    &name,
                    far.len(),
                    format!(
                        "{} value(s) are far outside the usual range ({q1} to {q3}), for example {}",
                        far.len(),
                        far[far.len() - 1]
                    ),
                );
            }
        }
    }

    fn dates(&mut self, values: &mut Values) {
        let all = &values.counts;
        let total: usize = all.values().sum();
        let read: Vec<(&String, ReadDate)> = all.keys().filter_map(|v| read_date(v).map(|d| (v, d))).collect();
        let forms: HashSet<DateForm> = read.iter().map(|(_, d)| d.0).collect();
        let covered: usize = read.iter().map(|(v, _)| all[*v]).sum();
        if forms.len() < 2 || covered * 10 < total * 8 {
            return;
        }
        let numeric = || read.iter().filter(|(_, d)| d.0 == DateForm::Numeric);
        let mut day_first = numeric().any(|(_, d)| d.2 > 12);
        let mut month_first = numeric().any(|(_, d)| d.3 > 12);
        if !day_first && !month_first {
            // Only one reading may fall within the period the column's unambiguous dates cover.
            let mut known: Vec<String> = read
                .iter()
                .filter(|(_, d)| d.0 != DateForm::Numeric)
                .filter_map(|(_, (_, y, a, b))| iso_date(*y, *a, *b))
                .collect();
            known.sort();
            if let (Some(first), Some(last)) = (known.first(), known.last()) {
                let within = |d: Option<String>| d.is_some_and(|d| *first <= d && d <= *last);
                let day = numeric().all(|(_, (_, y, a, b))| within(iso_date(*y, *b, *a)));
                let month = numeric().all(|(_, (_, y, a, b))| within(iso_date(*y, *a, *b)));
                (day_first, month_first) = (day && !month, month && !day);
            }
        }
        let name = values.name.clone();
        let mut map = HashMap::new();
        let mut open = 0usize;
        for (v, (form, y, a, b)) in &read {
            let iso = match form {
                DateForm::Numeric if day_first && !month_first => iso_date(*y, *b, *a),
                DateForm::Numeric if month_first && !day_first => iso_date(*y, *a, *b),
                // Both orders occur, or nothing shows which one is meant: only impossible months settle it.
                DateForm::Numeric if *a > 12 => iso_date(*y, *b, *a),
                DateForm::Numeric if *b > 12 || a == b => iso_date(*y, *a, *b),
                DateForm::Numeric => None,
                _ => iso_date(*y, *a, *b),
            };
            match iso {
                Some(d) => {
                    map.insert(v.to_string(), d);
                }
                None => open += all[*v],
            }
        }
        self.replace(values, &map, ("date", "rule", false), &|_, _| {
            "Dates in several formats rewritten as year-month-day".into()
        });
        if open > 0 {
            self.issue(
                "date",
                &name,
                open,
                format!("{open} date(s) could be day-month or month-day, so they were left as they are"),
            );
        }
    }

    fn times(&mut self, values: &mut Values) {
        let all = &values.counts;
        let total: usize = all.values().sum();
        let read: Vec<(&String, (u32, bool))> = all.keys().filter_map(|v| read_time(v).map(|t| (v, t))).collect();
        let alone: usize = read.iter().filter(|(_, t)| t.1).map(|(v, _)| all[*v]).sum();
        let forms: HashSet<String> = read.iter().map(|(v, _)| shape(v).replace("99:", "9:")).collect();
        if alone * 10 < total * 7 || forms.len() < 3 {
            return;
        }
        let map = read
            .iter()
            .map(|(v, (t, _))| (v.to_string(), format!("{:02}:{:02}", t / 60, t % 60)))
            .collect();
        self.replace(values, &map, ("time", "rule", false), &|_, _| {
            "Clock times in several formats rewritten as hours:minutes, without the date or remark beside some of them"
                .into()
        });
    }

    /// `San Francisco CA` in the city column while the state is empty: move the state to its own column.
    fn misplaced(&mut self, t: &mut Table) {
        let names = t.columns_raw().to_vec();
        for to in 0..names.len() {
            let blank: Vec<usize> = (0..t.len()).filter(|&r| cell_text(&t.rows[r], to).is_empty()).collect();
            if blank.len() < 3 || blank.len() * 2 > t.len() {
                continue;
            }
            let known: HashSet<String> = counts(t, to)
                .into_iter()
                .filter(|(v, n)| *n >= 2 && v.len() <= 24)
                .map(|(v, _)| v)
                .collect();
            if known.len() < 3 || known.len() > 400 {
                continue;
            }
            for from in (0..names.len()).filter(|&c| c != to) {
                let split: Vec<(usize, String, String)> = blank
                    .iter()
                    .filter_map(|&r| {
                        let (rest, last) = cell_text(&t.rows[r], from).rsplit_once(' ')?;
                        let rest = rest.trim_end_matches([',', ' ']);
                        (!has_digit(last) && !rest.is_empty() && known.contains(last))
                            .then(|| (r, rest.to_string(), last.to_string()))
                    })
                    .collect();
                let used = blank
                    .iter()
                    .filter(|&&r| !cell_text(&t.rows[r], from).is_empty())
                    .count();
                let id = self.id("misplaced", &names[from], "", &names[to]);
                if split.len() < 3 || split.len() * 10 < used * 6 || self.refused(&id) {
                    continue;
                }
                let (r, rest, last) = &split[0];
                self.report.repairs.push(Repair {
                    id,
                    kind: "misplaced",
                    column: names[from].clone(),
                    from: cell_text(&t.rows[*r], from).to_string(),
                    to: format!("{rest} | {last}"),
                    cells: split.len() * 2,
                    source: "rule",
                    reason: format!(
                        "The {} was written into {} and its own column was empty",
                        names[to], names[from]
                    ),
                });
                self.report.cells_changed += split.len() * 2;
                for (r, rest, last) in split {
                    t.rows[r][from] = Cell::str(rest);
                    t.rows[r][to] = Cell::str(last);
                }
                break;
            }
        }
    }

    /// Keep the most common spelling of each group of equal values.
    fn unify(
        &mut self,
        values: &mut Values,
        groups: HashMap<String, Vec<(String, usize)>>,
        kind: &'static str,
        reason: &'static str,
    ) {
        let mut map = HashMap::new();
        for (_, mut g) in groups {
            if g.len() < 2 {
                continue;
            }
            let mixed = |s: &str| s.chars().any(char::is_uppercase) && s.chars().any(char::is_lowercase);
            g.sort_by(|a, b| {
                b.1.cmp(&a.1)
                    .then(mixed(&b.0).cmp(&mixed(&a.0)))
                    .then_with(|| a.0.cmp(&b.0))
            });
            let to = g[0].0.clone();
            for (from, _) in g.drain(1..) {
                map.insert(from, to.clone());
            }
        }
        self.replace(values, &map, (kind, "rule", true), &|_, _| reason.into());
    }

    fn spellings(&mut self, values: &mut Values) {
        let name = values.name.clone();
        let all = &values.counts;
        let total: usize = all.values().sum();
        if opaque(&name) || all.len() * 10 > total * 9 {
            return;
        }
        let mut groups: HashMap<String, Vec<(String, usize)>> = HashMap::new();
        for (v, &n) in all {
            if v.len() <= 80 && v.chars().any(char::is_alphabetic) {
                groups.entry(fingerprint(v)).or_default().push((v.clone(), n));
            }
        }
        self.unify(
            values,
            groups,
            "spelling",
            "Differs only in case, spacing or punctuation",
        );
    }
}

/// Rows grouped by the values of one column.
struct Groups {
    order: Vec<u32>,
    /// Ranges of `order` with two or more rows.
    ranges: Vec<(usize, usize)>,
}

pub(crate) struct Encoded {
    /// Per column, per row: 0 for an empty cell, otherwise the value's number.
    pub codes: Vec<Vec<u32>>,
    pub values: Vec<Vec<String>>,
}

/// Digits of one length, five or more: a phone number or postcode, not a quantity. `values[0]` stands for empty cells.
pub(crate) fn code_shaped(values: &[String]) -> bool {
    let sample: Vec<&String> = values[1..].iter().take(400).collect();
    let mut lengths: HashMap<usize, usize> = HashMap::new();
    for v in sample
        .iter()
        .filter(|v| v.len() >= 5 && v.bytes().all(|b| b.is_ascii_digit()))
    {
        *lengths.entry(v.len()).or_default() += 1;
    }
    sample.len() >= 3 && lengths.values().any(|n| n * 10 >= sample.len() * 7)
}

pub(crate) fn encode(t: &Table) -> Encoded {
    let cols: Vec<usize> = (0..t.columns_raw().len()).collect();
    let done = crate::par_map(&cols, |&c| {
        let mut ids: HashMap<&str, u32> = HashMap::new();
        let mut values = vec![String::new()];
        let codes = t
            .rows
            .iter()
            .map(|row| {
                let v = cell_text(row, c);
                if v.is_empty() {
                    return 0;
                }
                *ids.entry(v).or_insert_with(|| {
                    values.push(v.to_string());
                    values.len() as u32 - 1
                })
            })
            .collect::<Vec<u32>>();
        (codes, values)
    });
    let (codes, values) = done.into_iter().unzip();
    Encoded { codes, values }
}

fn group(codes: &[u32], distinct: usize) -> Groups {
    let mut start = vec![0usize; distinct + 2];
    for &x in codes {
        start[x as usize + 1] += 1;
    }
    for i in 1..start.len() {
        start[i] += start[i - 1];
    }
    let bounds = start.clone();
    let mut order = vec![0u32; codes.len()];
    for (r, &x) in codes.iter().enumerate() {
        order[start[x as usize]] = r as u32;
        start[x as usize] += 1;
    }
    let ranges = (1..=distinct)
        .map(|x| (bounds[x], bounds[x + 1]))
        .filter(|(a, b)| b - a >= 2)
        .collect();
    Groups { order, ranges }
}

struct Fix {
    row: usize,
    col: usize,
    to: u32,
    kind: &'static str,
    source: &'static str,
    /// Identifier columns outrank descriptive ones as evidence.
    by_id: bool,
    determinant: usize,
    error: f64,
    /// Several sources reported the value and most agree.
    reported: bool,
}

/// How often each value of a column occurs, and what the values look like (worked out when first needed).
struct Frequencies {
    value: Vec<usize>,
    looks: std::sync::OnceLock<Looks>,
}

struct Looks {
    shape_of: Vec<u32>,
    shape: Vec<usize>,
    /// The value has a word that hardly any other row of the column has. `ak_ami-1` is made of words that recur
    /// (`ak`, `ami`), so it is a code of its own and not a damaged `al_ami-1`.
    novel: Vec<bool>,
}

impl Looks {
    fn of(value: &[usize], values: &[String]) -> Self {
        let mut ids: HashMap<String, u32> = HashMap::new();
        let mut shapes: Vec<usize> = Vec::new();
        let shape_of = values
            .iter()
            .zip(value)
            .map(|(v, n)| {
                let id = *ids.entry(shape(v)).or_insert_with(|| {
                    shapes.push(0);
                    shapes.len() as u32 - 1
                });
                shapes[id as usize] += n;
                id
            })
            .collect();
        let words = |v: &'_ String| -> Vec<String> {
            v.split(|c: char| !c.is_alphanumeric())
                .filter(|w| !w.is_empty())
                .map(str::to_string)
                .collect()
        };
        let mut rows: HashMap<String, usize> = HashMap::new();
        for (v, n) in values.iter().zip(value) {
            for w in words(v) {
                *rows.entry(w).or_default() += n;
            }
        }
        let novel = values
            .iter()
            .zip(value)
            .map(|(v, n)| words(v).iter().any(|w| rows[w] <= (*n).max(3)))
            .collect();
        Looks {
            shape_of,
            shape: shapes,
            novel,
        }
    }
}

impl Frequencies {
    fn of(codes: &[u32], distinct: usize) -> Self {
        let mut value = vec![0usize; distinct];
        codes.iter().for_each(|&v| value[v as usize] += 1);
        Frequencies {
            value,
            looks: Default::default(),
        }
    }

    fn looks(&self, values: &[String]) -> &Looks {
        self.looks.get_or_init(|| Looks::of(&self.value, values))
    }

    /// Much rarer than `top`, so it may be a damaged copy of it.
    fn rare(&self, v: u32, top: u32, values: &[String]) -> bool {
        let (n, of) = (self.value[v as usize], self.value[top as usize]);
        n * 5 <= of && n <= (of / 20).max(5) && self.looks(values).novel[v as usize]
    }

    fn foreign(&self, v: u32, top: u32, values: &[String]) -> bool {
        let looks = self.looks(values);
        let n = |x: u32| looks.shape[looks.shape_of[x as usize] as usize];
        n(v) * 5 <= n(top)
    }
}

/// Everything the check of one determinant reads.
struct Evidence<'a> {
    t: &'a Table,
    e: Encoded,
    typed: Vec<bool>,
    blanks: Vec<usize>,
    /// Rows with fewer than half their cells filled: something else than a record with a gap.
    sparse: Vec<bool>,
    frequencies: Vec<Frequencies>,
    /// The column that names the source of each row, if there is one.
    source: Option<usize>,
    decisions: &'a Decisions,
}

impl<'a> Evidence<'a> {
    fn new(t: &'a Table, decisions: &'a Decisions) -> Self {
        let e = encode(t);
        let blanks = e.codes.iter().map(|c| c.iter().filter(|v| **v == 0).count()).collect();
        let typed = e
            .values
            .iter()
            .map(|v| {
                !code_shaped(v)
                    && v[1..]
                        .iter()
                        .take(200)
                        .all(|s| plain_number(s) || read_date(s).is_some() || read_time(s).is_some())
            })
            .collect();
        let cols: Vec<usize> = (0..e.codes.len()).collect();
        let frequencies = crate::par_map(&cols, |&c| Frequencies::of(&e.codes[c], e.values[c].len()));
        let sparse = (0..t.len())
            .map(|r| e.codes.iter().filter(|c| c[r] == 0).count() * 2 > e.codes.len())
            .collect();
        let source = t
            .columns_raw()
            .iter()
            .position(|c| re!(r"(?i)^(data[_ -]?)?(src|source|website|feed)([_ -]?name)?$").is_match(c));
        Evidence {
            t,
            e,
            typed,
            blanks,
            sparse,
            frequencies,
            source,
            decisions,
        }
    }

    /// Some other value goes with `v` in three or more rows and never with anything else, so `v` is no accident.
    fn established(&self, a: usize, v: u32) -> bool {
        let rows: Vec<usize> = (0..self.t.len()).filter(|&r| self.e.codes[a][r] == v).collect();
        rows.len() >= 3
            && (0..self.e.codes.len()).filter(|c| *c != a).any(|c| {
                let mut tally: HashMap<u32, usize> = HashMap::new();
                rows.iter()
                    .for_each(|&r| *tally.entry(self.e.codes[c][r]).or_default() += 1);
                tally
                    .iter()
                    .any(|(u, n)| *u != 0 && *n >= 3 && self.frequencies[c].value[*u as usize] == *n)
            })
    }

    /// The rows are statements of several sources about the things in column `x`: each source speaks once per thing.
    fn reported(&self, x: usize, groups: usize) -> bool {
        let Some(s) = self.source.filter(|s| *s != x) else {
            return false;
        };
        let pairs: HashSet<(u32, u32)> = self.e.codes[s]
            .iter()
            .copied()
            .zip(self.e.codes[x].iter().copied())
            .collect();
        pairs.len() * 20 >= self.t.len() * 19 && self.t.len() >= groups * 5
    }
}

/// Compare every column with the groups of column `x`: cells to repair, and rules with unexplained exceptions.
fn check_determinant(evidence: &Evidence, x: usize) -> (Vec<Fix>, Vec<NearRule>) {
    let Evidence {
        t,
        e,
        typed,
        blanks,
        frequencies,
        decisions,
        ..
    } = evidence;
    let names = t.columns_raw();
    let (mut fixes, mut near) = (Vec::new(), Vec::new());
    let distinct = e.values[x].len() - 1;
    let filled = t.len() - blanks[x];
    let x_id = id_like(&names[x]);
    // Values that hardly repeat cannot show a rule; plain measurements and dates do not name things.
    if distinct < 3 || distinct * 10 > filled * 9 || (typed[x] && !x_id) {
        return (fixes, near);
    }
    let g = group(&e.codes[x], distinct);
    if g.ranges.len() < 3 {
        return (fixes, near);
    }
    let reported = evidence.reported(x, distinct);
    for a in 0..names.len() {
        let codes = &e.codes[a];
        if a == x || e.values[a].len() < 3 || (reported && evidence.source == Some(a)) {
            continue;
        }
        let freq = &frequencies[a];
        let (mut support, mut conflicts, mut dirty, mut seen) = (0usize, 0usize, 0usize, 0usize);
        // Conflicts and groups explained by damaged copies of the usual value.
        let (mut explained, mut explained_groups) = (0usize, 0usize);
        let established: std::cell::RefCell<HashMap<u32, bool>> = Default::default();
        let looks_damaged = |v: u32, top: u32, n: usize| {
            let (from, to) = (&e.values[a][v as usize], &e.values[a][top as usize]);
            let short = from.chars().count() < 4;
            n >= if short { 5 } else { 3 }
                && (freq.rare(v, top, &e.values[a])
                    || ({
                        // Several positions overwritten by one wrong character are proof enough.
                        let k = freq.value[v as usize];
                        (k == 1 || k * 3 <= freq.value[top as usize]) && written_over(from, to) >= 2
                    }))
                && (!short
                    || x_id
                    || crate::plausibility::known(&names[x], &names[a])
                    || freq.foreign(v, top, &e.values[a]))
                && damaged(from, to, freq.foreign(v, top, &e.values[a]))
                && !*established
                    .borrow_mut()
                    .entry(v)
                    .or_insert_with(|| evidence.established(a, v))
        };
        // Per group with something to repair: its range, the usual value and how often it occurs.
        let mut broken: Vec<(usize, usize, u32, usize, usize)> = Vec::new();
        // Values that are the usual one of some group are no accidents.
        let mut usual: HashSet<u32> = HashSet::new();
        let mut hopeless = false;
        for &(lo, hi) in &g.ranges {
            let rows = &g.order[lo..hi];
            let first = codes[rows[0] as usize];
            if first != 0 && rows.iter().all(|&r| codes[r as usize] == first) {
                support += rows.len();
                seen += 1;
                usual.insert(first);
                continue;
            }
            let mut tally: Vec<(u32, usize)> = Vec::new();
            for &r in rows {
                let v = codes[r as usize];
                if v == 0 {
                    continue;
                }
                match tally.iter_mut().find(|(k, _)| *k == v) {
                    Some(slot) => slot.1 += 1,
                    None => tally.push((v, 1)),
                }
                if tally.len() > 16 {
                    break;
                }
            }
            let nonblank: usize = tally.iter().map(|(_, n)| n).sum();
            let Some(&(top, n)) = tally.iter().max_by_key(|(v, n)| (*n, std::cmp::Reverse(*v))) else {
                continue;
            };
            support += nonblank;
            seen += 1;
            if n >= 2 {
                usual.insert(top);
            }
            if nonblank > n {
                conflicts += nonblank - n;
                dirty += 1;
                let copies: usize = tally
                    .iter()
                    .filter(|(v, _)| *v != top && n * 3 >= nonblank * 2 && looks_damaged(*v, top, n))
                    .map(|(_, k)| k)
                    .sum();
                explained += copies;
                explained_groups += usize::from(copies == nonblank - n);
            }
            broken.push((lo, hi, top, n, nonblank));
            if support >= 2000 && (conflicts - explained) * 5 > support {
                hopeless = true;
                break;
            }
        }
        if hopeless || support < 6 || seen < 3 || broken.is_empty() {
            continue;
        }
        let error = (conflicts - explained) as f64 / support as f64;
        let dirty = dirty - explained_groups;
        // A column that is nearly constant "depends" on everything; ask for a rule much better than that.
        let mode = freq.value[1..].iter().copied().max().unwrap_or(0) as f64 / (t.len() - blanks[a]).max(1) as f64;
        // Sources that mostly agree settle the value by majority.
        let agreed = reported && error <= 0.15;
        if (!agreed && (error > 0.1 || dirty * 3 > seen)) || error > 0.25 * (1.0 - mode) {
            continue;
        }
        let det = std::slice::from_ref(&names[x]);
        let verdict = decisions.verdict(det, &names[a]).map(|v| v.real);
        if verdict == Some(false) {
            continue;
        }
        let a_id = id_like(&names[a]);
        let measure = measure_like(&names[a]);
        let trusted = x_id && !measure && error <= 0.05;
        let mut open = 0usize;
        let mut example = None;
        // Empty cells whose value only the rule itself could supply.
        let mut gaps = 0usize;
        let mut gap_example = None;
        for (lo, hi, top, n, nonblank) in broken {
            // "no data" on the other rows is not a value to copy.
            if says_nothing(&e.values[a][top as usize]) {
                continue;
            }
            // More sources say this than any other value.
            let plurality = agreed && n * 3 >= nonblank && {
                let mut others: HashMap<u32, usize> = HashMap::new();
                g.order[lo..hi]
                    .iter()
                    .for_each(|&r| *others.entry(codes[r as usize]).or_default() += 1);
                others.iter().all(|(v, k)| *v == 0 || *v == top || *k < n)
            };
            for &r in &g.order[lo..hi] {
                let r = r as usize;
                let v = codes[r];
                if v == top || evidence.sparse[r] {
                    continue;
                }
                let clear = n >= 2 && n * 3 >= nonblank * 2;
                // A slip is rare; a value given about as often is a second thing with the same identifier.
                let slip = (trusted || verdict == Some(true)) && {
                    let k = g.order[lo..hi].iter().filter(|&&q| codes[q as usize] == v).count();
                    k == 1 || k * 5 <= n
                };
                let fix = if agreed && plurality {
                    Some(if v == 0 { "gap" } else { "conflict" })
                } else if v == 0 {
                    let safe = error <= 0.03 && (x_id || (!a_id && conflicts == 0)) && !measure;
                    let few = blanks[a] * 5 <= t.len();
                    let confirmed = verdict == Some(true) && (clear || n == nonblank);
                    let fill = few && ((n >= 2 && clear && safe) || confirmed);
                    if !fill && n == nonblank && !measure {
                        gaps += 1;
                        gap_example.get_or_insert_with(|| {
                            let x = e.values[x][e.codes[x][r] as usize].clone();
                            (x, e.values[a][top as usize].clone(), String::new())
                        });
                    }
                    fill.then_some("gap")
                } else if clear
                    && (misspelt(&e.values[a][v as usize], &e.values[a][top as usize])
                        || (!usual.contains(&v) && looks_damaged(v, top, n)))
                {
                    Some("typo")
                } else if clear && slip && (verdict == Some(true) || n >= 3) {
                    Some("conflict")
                } else {
                    open += 1;
                    example.get_or_insert_with(|| {
                        (
                            e.values[x][e.codes[x][r] as usize].clone(),
                            e.values[a][top as usize].clone(),
                            e.values[a][v as usize].clone(),
                        )
                    });
                    None
                };
                if let Some(kind) = fix {
                    let by_model = verdict == Some(true) && (kind == "conflict" && !trusted && !agreed);
                    fixes.push(Fix {
                        row: r,
                        col: a,
                        to: top,
                        kind,
                        source: if by_model { "model" } else { "rule" },
                        by_id: x_id,
                        determinant: x,
                        error,
                        reported: agreed,
                    });
                }
            }
        }
        // Without contradictions, a rule that would fill a few gaps is worth a question.
        if example.is_none() && gaps * 5 <= support && blanks[a] * 5 <= t.len() && verdict.is_none() {
            (open, example) = (gaps, gap_example);
        }
        if let Some(example) = example {
            near.push(NearRule {
                determinant: names[x].clone(),
                dependent: names[a].clone(),
                conflicts: open,
                support,
                example,
            });
        }
    }
    (fixes, near)
}

/// Damaged values that no single column decides: `al_amx-1` is `al_ami-1` when the row agrees with the rows of
/// `al_ami-1` in everything those have in common. Used for columns that several others decide together.
fn corroborated(evidence: &Evidence, a: usize) -> Vec<Fix> {
    let (e, freq) = (&evidence.e, &evidence.frequencies[a]);
    let names = evidence.t.columns_raw();
    let (rows, distinct) = (e.codes[a].len(), e.values[a].len());
    if evidence.typed[a] || opaque(&names[a]) || !(4..=2000).contains(&distinct) || distinct * 2 > rows {
        return Vec::new();
    }
    let common: Vec<u32> = (1..distinct as u32).filter(|v| freq.value[*v as usize] >= 5).collect();
    if common.is_empty() || !(1..distinct).any(|v| freq.value[v] <= 3) {
        return Vec::new();
    }
    let mut members: HashMap<u32, Vec<usize>> = HashMap::new();
    for (r, v) in e.codes[a].iter().enumerate() {
        members.entry(*v).or_default().push(r);
    }
    // Per usual value: the other columns in which nearly all its rows agree, and on what.
    let mut profiles: HashMap<u32, Vec<(usize, u32)>> = HashMap::new();
    let mut fixes = Vec::new();
    for v in (1..distinct as u32).filter(|v| freq.value[*v as usize] <= 3) {
        let near: Vec<u32> = common
            .iter()
            .copied()
            .filter(|w| {
                let foreign = freq.foreign(v, *w, &e.values[a]);
                freq.rare(v, *w, &e.values[a]) && damaged(&e.values[a][v as usize], &e.values[a][*w as usize], foreign)
            })
            .collect();
        for &w in &near {
            profiles.entry(w).or_insert_with(|| {
                let own = &members[&w];
                (0..names.len())
                    .filter(|c| *c != a)
                    .filter_map(|c| {
                        let mut tally: HashMap<u32, usize> = HashMap::new();
                        own.iter().for_each(|&r| *tally.entry(e.codes[c][r]).or_default() += 1);
                        let (x, n) = tally.into_iter().max_by_key(|(x, n)| (*n, std::cmp::Reverse(*x)))?;
                        // A value most rows have anyway says nothing.
                        let telling = evidence.frequencies[c].value[x as usize] * 2 < rows;
                        (x != 0 && telling && n * 20 >= own.len() * 19).then_some((c, x))
                    })
                    .collect()
            });
        }
        for &r in &members[&v] {
            let mut fitting = near.iter().filter(|w| {
                let p = &profiles[*w];
                p.len() >= 2 && p.iter().all(|(c, x)| e.codes[*c][r] == *x)
            });
            if let (Some(&to), None) = (fitting.next(), fitting.next()) {
                fixes.push(Fix {
                    row: r,
                    col: a,
                    to,
                    kind: "typo",
                    source: "rule",
                    by_id: false,
                    determinant: profiles[&to][0].0,
                    // Any single column that decides the value is better evidence.
                    error: 1.0,
                    reported: false,
                });
            }
        }
    }
    fixes
}

impl Cleaner<'_> {
    /// Repair the cells that contradict near-certain dependencies; returns the near rules left open.
    fn dependencies(&mut self, t: &mut Table, decisions: &Decisions) -> Vec<NearRule> {
        // A repair can complete the evidence for another one (a customer, then the customer's city).
        for pass in 0..4 {
            let evidence = Evidence::new(t, decisions);
            let cols: Vec<usize> = (0..t.columns_raw().len()).collect();
            let found = crate::par_map(&cols, |&x| {
                let (mut fixes, near) = check_determinant(&evidence, x);
                fixes.extend(corroborated(&evidence, x));
                (fixes, near)
            });
            let e = evidence.e;
            let mut near = Vec::new();
            let mut cells: HashMap<(usize, usize), Vec<Fix>> = HashMap::new();
            for (fixes, n) in found {
                near.extend(n);
                for f in fixes {
                    cells.entry((f.row, f.col)).or_default().push(f);
                }
            }
            // One value per cell: the best evidence wins, and equally good evidence that disagrees settles nothing.
            let mut chosen: HashMap<(usize, u32, u32), (Fix, usize)> = HashMap::new();
            for ((row, col), mut fs) in cells {
                fs.sort_by(|a, b| {
                    b.by_id
                        .cmp(&a.by_id)
                        .then(a.error.total_cmp(&b.error))
                        .then(a.determinant.cmp(&b.determinant))
                });
                let agree = fs.iter().filter(|f| f.by_id == fs[0].by_id).all(|f| f.to == fs[0].to);
                if !agree {
                    continue;
                }
                let best = fs.swap_remove(0);
                let from = e.codes[col][row];
                let id = self.id(
                    best.kind,
                    &t.columns_raw()[col],
                    &e.values[col][from as usize],
                    &e.values[col][best.to as usize],
                );
                if self.refused(&id) {
                    continue;
                }
                t.rows[row][col] = Cell::str(e.values[col][best.to as usize].clone());
                self.report.cells_changed += 1;
                let slot = chosen.entry((col, from, best.to)).or_insert((best, 0));
                slot.1 += 1;
            }
            if chosen.is_empty() || pass == 3 {
                near.sort_by(|a, b| {
                    (a.conflicts * b.support)
                        .cmp(&(b.conflicts * a.support))
                        .then_with(|| (&a.determinant, &a.dependent).cmp(&(&b.determinant, &b.dependent)))
                });
                return near;
            }
            let mut made: Vec<_> = chosen.into_iter().collect();
            made.sort_by_key(|(k, _)| *k);
            for ((col, from, to), (fix, n)) in made {
                let column = t.columns_raw()[col].clone();
                let det = &t.columns_raw()[fix.determinant];
                let (from, to) = (&e.values[col][from as usize], &e.values[col][to as usize]);
                let reason = match fix.kind {
                    _ if fix.reported => format!("Most sources report this value for the same {det}"),
                    "gap" => format!("Other rows with the same {det} have this value"),
                    "typo" => format!("Misspelling: other rows with the same {det} have “{to}”"),
                    _ => format!("Contradicts the other rows with the same {det}"),
                };
                let id = self.id(fix.kind, &column, from, to);
                if let Some(r) = self.report.repairs.iter_mut().find(|r| r.id == id) {
                    r.cells += n;
                    continue;
                }
                self.report.repairs.push(Repair {
                    id,
                    kind: fix.kind,
                    column,
                    from: from.clone(),
                    to: to.clone(),
                    cells: n,
                    source: fix.source,
                    reason,
                });
            }
        }
        Vec::new()
    }

    /// The model's own replacements. They need no approval: they are its decisions.
    /// Fill the empty cells of a column that is often empty, or whose determinant hardly repeats, from a rule that is
    /// confirmed again and again and never contradicted: a journal's title decides its abbreviation, which half of the
    /// articles lack. `dependencies` leaves such columns alone.
    fn settled_gaps(&mut self, t: &mut Table) {
        const MIN_CONFIRMED: usize = 10;
        const MIN_BITS: f64 = 30.0;
        let e = encode(t);
        let names = t.columns_raw().to_vec();
        let texts = |c: usize| {
            let sample = || e.values[c][1..].iter().take(200);
            !opaque(&names[c])
                && !measure_like(&names[c])
                && !(sample().all(|s| plain_number(s) || read_date(s).is_some() || read_time(s).is_some())
                    && !code_shaped(&e.values[c]))
        };
        let usable: Vec<bool> = (0..names.len()).map(texts).collect();
        let cols: Vec<usize> = (0..names.len()).collect();
        // Per cell: the value and the column that decides it, or that two columns disagree.
        type Found = Vec<(usize, usize, u32)>;
        let found: Vec<Found> = crate::par_map(&cols, |&x| {
            let distinct = e.values[x].len() - 1;
            if distinct < 3 || !(usable[x] || id_like(&names[x])) {
                return vec![];
            }
            let g = group(&e.codes[x], distinct);
            let mut out = vec![];
            for a in (0..names.len()).filter(|&a| a != x && usable[a]) {
                let codes = &e.codes[a];
                let (mut confirmed, mut gaps) = (0usize, vec![]);
                let holds = g.ranges.iter().all(|&(lo, hi)| {
                    let rows = &g.order[lo..hi];
                    let mut filled = rows.iter().map(|&r| codes[r as usize]).filter(|v| *v != 0);
                    let Some(value) = filled.next() else { return true };
                    let mut others = 0;
                    if !filled.all(|v| {
                        others += 1;
                        v == value
                    }) {
                        return false;
                    }
                    confirmed += usize::from(others > 0);
                    let empty = rows.iter().filter(|&&r| codes[r as usize] == 0);
                    gaps.extend(empty.map(|&r| (r as usize, a, value)));
                    true
                });
                // The rule has to be confirmed at least as often as it is used.
                if !holds || gaps.is_empty() || confirmed < MIN_CONFIRMED.max(gaps.len()) {
                    continue;
                }
                let mut count = vec![0usize; e.values[a].len()];
                codes.iter().for_each(|&v| count[v as usize] += 1);
                let n = count[1..].iter().sum::<usize>() as f64;
                let agree: f64 = count[1..].iter().map(|&c| (c as f64 / n).powi(2)).sum();
                if confirmed as f64 * -agree.log2() >= MIN_BITS {
                    out.extend(gaps);
                }
            }
            out
        });
        let mut cells: std::collections::BTreeMap<(usize, usize), (u32, usize, bool)> = Default::default();
        for (x, list) in found.into_iter().enumerate() {
            for (row, col, value) in list {
                let cell = cells.entry((col, row)).or_insert((value, x, true));
                cell.2 &= cell.0 == value;
            }
        }
        for ((col, row), (value, x, agreed)) in cells {
            let to = &e.values[col][value as usize];
            let id = self.id("gap", &names[col], "", to);
            if !agreed || says_nothing(to) || self.refused(&id) {
                continue;
            }
            t.rows[row][col] = Cell::str(to.clone());
            self.report.cells_changed += 1;
            if let Some(r) = self.report.repairs.iter_mut().find(|r| r.id == id) {
                r.cells += 1;
                continue;
            }
            self.report.repairs.push(Repair {
                id,
                kind: "gap",
                column: names[col].clone(),
                from: String::new(),
                to: to.clone(),
                cells: 1,
                source: "rule",
                reason: format!("Other rows with the same {} have this value", names[x]),
            });
        }
    }

    fn merges(&mut self, t: &mut Table, decisions: &Decisions) {
        let approved = self.approved.take();
        for m in &decisions.merges {
            if let Some(c) = t.col(&m.column) {
                let map = HashMap::from([(m.from.clone(), m.to.clone())]);
                let mut values = Values::of(t, c);
                self.replace(&mut values, &map, ("synonym", "model", true), &|_, _| m.reason.clone());
                apply(t, c, &values.map);
            }
        }
        self.approved = approved;
    }

    fn duplicates(&mut self, t: &mut Table) {
        let id = self.id("duplicate", "", "", "");
        let mut seen: HashSet<Vec<&str>> = HashSet::with_capacity(t.len());
        let repeated: Vec<bool> = t
            .rows
            .iter()
            .map(|row| !seen.insert((0..row.len()).map(|c| cell_text(row, c)).collect()))
            .collect();
        drop(seen);
        let n = repeated.iter().filter(|d| **d).count();
        if n == 0 {
            return;
        }
        // Without an identifier, two equal rows may be two equal events.
        if !t.columns_raw().iter().any(|c| id_like(c)) {
            self.issue(
                "duplicate",
                "",
                n,
                format!("{n} row(s) repeat another row exactly; they were kept because no column identifies a record"),
            );
            return;
        }
        if self.refused(&id) {
            return;
        }
        let mut flags = repeated.into_iter();
        t.rows.retain(|_| !flags.next().unwrap_or(false));
        self.report.rows_removed = n;
        self.report.repairs.push(Repair {
            id,
            kind: "duplicate",
            column: String::new(),
            from: String::new(),
            to: String::new(),
            cells: n,
            source: "rule",
            reason: format!("{n} row(s) that repeat another row exactly were removed"),
        });
    }
}

/// Rare values that look like a misspelling of a common one, with no dependency to confirm it.
fn lookalikes(t: &Table) -> Vec<Lookalike> {
    let columns: Vec<usize> = (0..t.columns_raw().len()).collect();
    let found = crate::par_map(&columns, |&c| {
        let name = &t.columns_raw()[c];
        let mut out = Vec::new();
        let all = counts(t, c);
        let total: usize = all.values().sum();
        if opaque(name) || id_like(name) || all.len() < 2 || all.len() > 2000 || all.len() * 10 > total * 9 {
            return out;
        }
        let mut common: Vec<(&String, usize)> = all.iter().filter(|(_, n)| **n >= 5).map(|(v, n)| (v, *n)).collect();
        common.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        let mut rare: Vec<(&String, usize)> = all.iter().filter(|(_, n)| **n <= 2).map(|(v, n)| (v, *n)).collect();
        rare.sort();
        for (from, n) in rare {
            if let Some((to, _)) = common.iter().find(|(to, m)| *m >= n * 5 && misspelt(from, to)) {
                out.push(Lookalike {
                    column: name.clone(),
                    from: from.clone(),
                    to: to.to_string(),
                });
            }
        }
        out
    });
    found.into_iter().flatten().collect()
}

/// Clean `t` in place. The table must have been through [`crate::data_processor::clean_in_place`] (text cells, trimmed).
pub fn clean(t: &mut Table, table: &str, decisions: &Decisions, keep: &HashSet<String>) -> (CleaningReport, Open) {
    let mut cl = Cleaner::new(table, decisions, keep);
    if t.is_empty() {
        return (cl.report, Open::default());
    }
    // The model's replacements name values as they stood when it looked, before or after the formats were settled.
    cl.merges(t, decisions);
    // Columns do not affect each other here, so they are cleaned in parallel.
    let columns: Vec<usize> = (0..t.columns_raw().len()).collect();
    let source = &*t;
    let cleaned = crate::par_map(&columns, |&c| {
        let mut values = Values::of(source, c);
        let mut cl = Cleaner::new(table, decisions, keep);
        cl.whitespace(&mut values);
        cl.placeholders(&mut values);
        cl.numbers(&mut values);
        cl.dates(&mut values);
        cl.times(&mut values);
        cl.spellings(&mut values);
        (cl.report, values.map)
    });
    for (c, (report, map)) in cleaned.into_iter().enumerate() {
        cl.report.cells_changed += report.cells_changed;
        cl.report.repairs.extend(report.repairs);
        cl.report.issues.extend(report.issues);
        apply(t, c, &map);
    }
    cl.misplaced(t);
    cl.merges(t, decisions);
    let mut near_rules = cl.dependencies(t, decisions);
    let before = cl.report.cells_changed;
    cl.settled_gaps(t);
    if cl.report.cells_changed > before {
        // The filled cells can complete the evidence for other rules.
        near_rules = cl.dependencies(t, decisions);
    }
    cl.duplicates(t);
    let looks = lookalikes(t);
    for n in &near_rules {
        let (x, usual, other) = &n.example;
        if other.is_empty() {
            let (many, a) = (n.conflicts, &n.dependent);
            cl.issue(
                "gap",
                a,
                many,
                format!(
                    "{many} row(s) have no {a}, though others with the same {} do, for example {x} has “{usual}”",
                    n.determinant
                ),
            );
            continue;
        }
        cl.issue(
            "conflict",
            &n.dependent,
            n.conflicts,
            format!(
                "{} row(s) disagree with the others that share their {}, for example {x} has both “{usual}” and “{other}”",
                n.conflicts, n.determinant
            ),
        );
    }
    for l in &looks {
        cl.issue(
            "lookalike",
            &l.column,
            1,
            format!("“{}” may be a misspelling of “{}”", l.from, l.to),
        );
    }
    let open = Open {
        near_rules,
        lookalikes: looks,
    };
    (cl.report, open)
}

/// Words that stand for a missing value. In a column of texts they may be real ("None"), so there they are not emptied
/// without being asked.
const NO_VALUE: [&str; 15] = [
    "na",
    "n/a",
    "none",
    "null",
    "nil",
    "unknown",
    "missing",
    "tbd",
    "not available",
    "not recorded",
    "not applicable",
    "not specified",
    "not known",
    "no data",
    "no value",
];

fn says_nothing(v: &str) -> bool {
    NO_VALUE.contains(&v.trim().to_lowercase().as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(cols: &[&str], rows: &[&[&str]]) -> Table {
        let mut t = Table::with_columns(cols);
        for r in rows {
            t.push_row(r.iter().map(|v| Cell::str(*v)).collect());
        }
        t
    }

    fn run(t: &mut Table) -> CleaningReport {
        clean(t, "t", &Decisions::default(), &HashSet::new()).0
    }

    fn col(t: &Table, name: &str) -> Vec<String> {
        t.column(name).iter().map(|c| c.js_string()).collect()
    }

    /// Four customers with five orders each; `city` follows from the customer.
    fn orders() -> Table {
        let mut t = Table::with_columns(&["order_id", "customer_id", "city", "quantity"]);
        for i in 0..20 {
            let k = i % 4;
            let city = ["Dhaka", "Sylhet", "Khulna", "Rajshahi"][k];
            t.push_row(vec![
                Cell::str(format!("{}", 100 + i)),
                Cell::str(format!("C{k}")),
                Cell::str(city),
                Cell::str(format!("{}", 1 + i % 7)),
            ]);
        }
        t
    }

    #[test]
    fn clean_data_is_left_alone() {
        let mut t = orders();
        let before = t.to_json();
        let r = run(&mut t);
        assert!(r.is_empty(), "{r:?}");
        assert_eq!(t.to_json(), before);
    }

    #[test]
    fn dependency_settles_typos_gaps_and_conflicts() {
        let mut t = orders();
        t.set(4, "city", Cell::str("Dhka"));
        let r = run(&mut t);
        assert_eq!(t.get(4, "city").js_string(), "Dhaka");
        assert_eq!(
            (r.repairs.len(), r.repairs[0].kind, r.repairs[0].source),
            (1, "typo", "rule")
        );

        let mut t = orders();
        t.set(5, "city", Cell::str("-"));
        run(&mut t);
        assert_eq!(t.get(5, "city").js_string(), "Sylhet");

        let mut t = orders();
        t.set(6, "city", Cell::str("Dhaka"));
        let r = run(&mut t);
        assert_eq!(t.get(6, "city").js_string(), "Khulna");
        assert_eq!(r.repairs[0].kind, "conflict");
    }

    #[test]
    fn a_kept_original_is_not_changed() {
        let mut t = orders();
        t.set(4, "city", Cell::str("Dhka"));
        let id = run(&mut t.clone()).repairs[0].id.clone();
        let (r, _) = clean(&mut t, "t", &Decisions::default(), &HashSet::from([id]));
        assert_eq!(t.get(4, "city").js_string(), "Dhka");
        assert!(r.repairs.is_empty());
    }

    #[test]
    fn measures_wait_for_the_model() {
        let make = || {
            let mut t = orders();
            for r in 0..20 {
                t.set(r, "unit_price", Cell::str(["10", "20", "30", "40"][r % 4]));
            }
            t.set(7, "unit_price", Cell::str("45"));
            t
        };
        let mut t = make();
        let r = run(&mut t);
        assert_eq!(
            t.get(7, "unit_price").js_string(),
            "45",
            "a price may differ between orders"
        );
        assert!(r.issues.iter().any(|i| i.kind == "conflict"), "{r:?}");

        let real = |real| Decisions {
            dependencies: vec![
                Verdict {
                    determinant: vec!["customer_id".into()],
                    dependent: "unit_price".into(),
                    real,
                    ..Default::default()
                },
                Verdict {
                    determinant: vec!["city".into()],
                    dependent: "unit_price".into(),
                    real: false,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let mut t = make();
        let (r, _) = clean(&mut t, "t", &real(true), &HashSet::new());
        assert_eq!(t.get(7, "unit_price").js_string(), "40");
        assert_eq!(r.repairs[0].source, "model");
        let mut t = make();
        let (r, _) = clean(&mut t, "t", &real(false), &HashSet::new());
        assert!(r.is_empty(), "a rejected rule neither repairs nor warns: {r:?}");
    }

    #[test]
    fn formats_and_spellings() {
        let mut t = table(
            &["day", "price", "city"],
            &[
                &["2026-10-01", "25.0", "New York"],
                &["2026-10-02", "25.0", "New York"],
                &["23/10/2026", "$25.0", "new york"],
                &["05/10/2026", "1,200.50", "NEW  YORK"],
                &["2026/10/06", "25", "Oslo"],
                &["7 Oct 2026", "12", "Oslo"],
                &["2026-10-08", "14", "OSLO"],
                &["2026-10-08", "15", "Oslo"],
                &["2026-10-08", "16", "Oslo"],
            ],
        );
        run(&mut t);
        assert_eq!(
            col(&t, "day")[2..6],
            ["2026-10-23", "2026-10-05", "2026-10-06", "2026-10-07"]
        );
        assert_eq!(col(&t, "price")[2..5], ["25.0", "1200.50", "25.0"]);
        assert_eq!(col(&t, "city").iter().filter(|c| *c == "New York").count(), 4);
        assert_eq!(col(&t, "city").iter().filter(|c| *c == "Oslo").count(), 5);
    }

    #[test]
    fn ambiguous_dates_and_codes_are_not_touched() {
        let mut t = table(
            &["day", "code", "lang"],
            &[
                &["2026-10-01", "A1", "C"],
                &["05/10/2026", "A2", "C++"],
                &["2026-10-03", "A1", "C#"],
                &["2026-10-04", "A2", "C"],
            ],
        );
        let r = run(&mut t);
        assert_eq!(t.get(1, "day").js_string(), "05/10/2026");
        assert_eq!(r.issues[0].kind, "date");
        assert_eq!(col(&t, "code"), ["A1", "A2", "A1", "A2"]);
        assert_eq!(col(&t, "lang"), ["C", "C++", "C#", "C"]);
    }

    #[test]
    fn the_period_of_the_other_dates_settles_day_and_month() {
        let mut t = table(
            &["day"],
            &[
                &["2026-10-01"],
                &["06/10/2026"],
                &["2026-10-12"],
                &["2026-10-13"],
                &["2026-10-20"],
            ],
        );
        run(&mut t);
        assert_eq!(t.get(1, "day").js_string(), "2026-10-06");
    }

    #[test]
    fn duplicate_rows_go_only_when_records_have_an_identifier() {
        let mut t = orders();
        let copy = t.rows[3].clone();
        t.push_row(copy);
        assert_eq!(run(&mut t).rows_removed, 1);
        assert_eq!(t.len(), 20);

        let mut t = table(&["drink", "size"], &[&["tea", "S"], &["tea", "S"], &["milk", "L"]]);
        let r = run(&mut t);
        assert_eq!((t.len(), r.issues[0].kind), (3, "duplicate"));
    }

    #[test]
    fn a_text_for_no_value_is_not_copied_into_gaps() {
        let run_with = |name: &str| {
            let rows: Vec<[String; 3]> = (0..60)
                .map(|i| {
                    let c = i % 6;
                    let city = match (c, i) {
                        (_, 7) => String::new(),
                        (1, _) => name.to_string(),
                        _ => format!("Town {}", ["A", "B", "C", "D", "E", "F"][c]),
                    };
                    [format!("{i}"), format!("C{c}"), city]
                })
                .collect();
            let rows: Vec<Vec<&str>> = rows.iter().map(|r| r.iter().map(String::as_str).collect()).collect();
            let rows: Vec<&[&str]> = rows.iter().map(Vec::as_slice).collect();
            let mut t = table(&["order_id", "customer_id", "city"], &rows);
            run(&mut t).repairs.iter().filter(|r| r.kind == "gap").count()
        };
        assert_eq!(run_with("Springfield"), 1);
        assert_eq!(run_with("no data"), 0);
        assert_eq!(run_with("Not Recorded"), 0);
    }

    #[test]
    fn numbers_and_dates_are_recognized() {
        for ok in ["12", "-3.5", "+4", "5.", ".5", "007"] {
            assert!(plain_number(ok), "{ok}");
        }
        for no in ["", "-", ".", "1.2.3", "1,200", "1e5", "--1", "$1"] {
            assert!(!plain_number(no), "{no}");
        }
        for ok in [
            "1/2/2026",
            "2026-1-2",
            "7 Oct 2026",
            "September 30th, 2026",
            "2026/10/08",
        ] {
            assert!(read_date(ok).is_some(), "{ok}");
        }
        assert!(read_date("10-2026").is_none());
    }

    #[test]
    fn distances() {
        assert_eq!(distance("dhaka", "dhkaa", 1), Some(1));
        assert_eq!(distance("sylhet", "khulna", 2), None);
        assert!(!misspelt("Unit 1", "Unit 2"));
        assert!(!misspelt("Iran", "Oman"));
    }

    /// 8 clinics with 12 visits each; `edit` damages cells.
    fn visits(edit: &[(usize, usize, &str)]) -> Table {
        let mut t = Table::with_columns(&["visit", "clinic_no", "clinic", "phone", "state", "test_code"]);
        for i in 0..96 {
            let c = i % 8;
            let names = ["Alder", "Birch", "Cedar", "Dogwood", "Elder", "Fir", "Ginkgo", "Hazel"];
            let state = if c == 0 { "ak" } else { "al" };
            let row = [
                format!("{i}"),
                format!("100{c}7"),
                format!("{} clinic", names[c]),
                format!("20555501{c}4"),
                state.to_string(),
                format!("{state}_ami-{}", i / 8 % 4),
            ];
            t.push_row(row.map(Cell::str).to_vec());
        }
        for (r, c, v) in edit {
            t.rows[*r][*c] = Cell::str(v.to_string());
        }
        t
    }

    fn text(t: &Table, r: usize, c: usize) -> String {
        cell_text(&t.rows[r], c).to_string()
    }

    #[test]
    fn damaged_identifiers_are_restored_from_the_rest_of_the_row() {
        let mut t = visits(&[
            (3, 1, "1xx37"),
            (12, 3, "2x5xx501x4"),
            (21, 2, "Fxr clinic"),
            (30, 4, "xl"),
        ]);
        clean(&mut t, "v", &Decisions::default(), &HashSet::new());
        assert_eq!(text(&t, 3, 1), "10037");
        assert_eq!(text(&t, 12, 3), "2055550144");
        assert_eq!(text(&t, 21, 2), "Fir clinic");
        assert_eq!(text(&t, 30, 4), "al");
    }

    #[test]
    fn rare_but_established_values_stay() {
        // `ak` is one letter from `al` and seven times rarer, and `ak_ami-1` looks like `al_ami-1`.
        let mut t = visits(&[]);
        let before = t.rows.clone();
        let (report, _) = clean(&mut t, "v", &Decisions::default(), &HashSet::new());
        assert!(report.repairs.is_empty(), "{:?}", report.repairs);
        assert!((0..96).all(|r| (0..6).all(|c| cell_text(&before[r], c) == cell_text(&t.rows[r], c))));
    }

    #[test]
    fn two_things_with_one_identifier_are_not_merged() {
        // Clinic 10037 is two clinics, five rows against seven.
        let edits: Vec<(usize, usize, &str)> = (0..5).map(|k| (3 + 8 * k, 2, "Willow hospital")).collect();
        let mut t = visits(&edits);
        clean(&mut t, "v", &Decisions::default(), &HashSet::new());
        assert_eq!((0..96).filter(|&r| text(&t, r, 2) == "Willow hospital").count(), 5);
    }

    #[test]
    fn sources_that_mostly_agree_are_settled_by_majority() {
        let mut t = Table::with_columns(&["src", "flight", "departs", "landed"]);
        for i in 0..80 {
            let (s, f) = (i % 8, i / 8);
            let departs = match s {
                0 => String::new(),
                1 => format!("Thu {:02}:15", 8 + f),
                2 => format!("{}:15 {}", (7 + f) % 12 + 1, if 8 + f < 12 { "a.m." } else { "p.m." }),
                _ => format!("{:02}:15", 8 + f),
            };
            let departs = if i == 13 { "03:00".to_string() } else { departs };
            // Every site has its own idea of the landing time.
            let row = [
                format!("site{s}"),
                format!("AA-{f}"),
                departs,
                format!("{:02}:{:02}", 10 + f, s * 7),
            ];
            t.push_row(row.map(Cell::str).to_vec());
        }
        let landed: Vec<String> = (0..80).map(|r| text(&t, r, 3)).collect();
        clean(&mut t, "f", &Decisions::default(), &HashSet::new());
        for (r, before) in landed.iter().enumerate() {
            assert_eq!(text(&t, r, 2), format!("{:02}:15", 8 + r / 8), "row {r}");
            assert_eq!(&text(&t, r, 3), before);
        }
    }

    #[test]
    fn a_state_written_into_the_city_moves_to_its_column() {
        let mut t = Table::with_columns(&["id", "city", "state"]);
        for i in 0..60 {
            let (city, state) = [("San Diego", "CA"), ("Denton", "TX"), ("Detroit", "MI")][i % 3];
            let row = if i < 6 {
                [format!("{i}"), format!("{city} {state}"), String::new()]
            } else {
                [format!("{i}"), city.to_string(), state.to_string()]
            };
            t.push_row(row.map(Cell::str).to_vec());
        }
        clean(&mut t, "c", &Decisions::default(), &HashSet::new());
        assert_eq!((text(&t, 0, 1), text(&t, 0, 2)), ("San Diego".into(), "CA".into()));
        assert_eq!((text(&t, 5, 1), text(&t, 5, 2)), ("Detroit".into(), "MI".into()));
    }

    #[test]
    fn clock_times() {
        assert_eq!(read_time("6:55 a.m."), Some((415, true)));
        assert_eq!(read_time("12/02/2011 6:55 p.m."), Some((1135, false)));
        assert_eq!(read_time("7:10aDec 1").map(|t| t.0), Some(430));
        assert_eq!(read_time("Thu 20:00").map(|t| t.0), Some(1200));
        assert_eq!(read_time("12:05 a.m.").map(|t| t.0), Some(5));
        assert_eq!(read_time("25:00"), None);
    }
}
