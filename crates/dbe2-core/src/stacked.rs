//! Several tables in one text file: exports of a workbook often put one sheet under another, and files joined by hand
//! repeat the header line. Read as one table, the narrower rows look like records with nearly every value missing.
//!
//! A new table starts at a short row of labels that repeats a column name of the first header (`Returned, Order ID`
//! under an orders table) when all rows up to the next such row, or the end, are no wider than it.

struct Record {
    start: usize,
    end: usize,
    /// Cells up to the last one that is not empty.
    width: usize,
}

fn delimiter(bytes: &[u8]) -> u8 {
    let line = bytes
        .split(|b| *b == b'\n')
        .find(|l| !l.trim_ascii().is_empty())
        .unwrap_or(&[]);
    let count = |d: u8| line.iter().filter(|b| **b == d).count();
    *b",;\t|"
        .iter()
        .max_by_key(|d| (count(**d), **d == b','))
        .unwrap_or(&b',')
}

fn records(bytes: &[u8], delimiter: u8) -> Vec<Record> {
    let mut out = Vec::new();
    let (mut start, mut cell, mut width, mut quoted, mut filled) = (0, 1, 0, false, false);
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'"' {
            quoted = !quoted;
        } else if !quoted && (b == delimiter || b == b'\n') {
            if filled {
                width = cell;
            }
            filled = false;
            cell += 1;
            if b == b'\n' {
                out.push(Record {
                    start,
                    end: i + 1,
                    width,
                });
                (start, cell, width) = (i + 1, 1, 0);
            }
        } else if !b.is_ascii_whitespace() {
            filled = true;
        }
    }
    if start < bytes.len() {
        let width = if filled { cell } else { width };
        out.push(Record {
            start,
            end: bytes.len(),
            width,
        });
    }
    out
}

/// The cells of a header line, which has no line breaks inside quotes.
fn cells(line: &[u8], delimiter: u8) -> Vec<String> {
    let text = String::from_utf8_lossy(line);
    let (rows, _) = crate::csv::parse_cells(text.trim_start_matches('\u{feff}').trim_end(), delimiter as char);
    rows.into_iter()
        .next()
        .unwrap_or_default()
        .into_iter()
        .map(|c| c.value.trim().to_string())
        .collect()
}

/// File name and content.
type NamedFile = (String, Vec<u8>);

/// The tables of a text file and a note for the user, or `None` when it holds just one.
pub fn split(name: &str, bytes: &[u8]) -> Option<(Vec<NamedFile>, String)> {
    // UTF-16 and binary content are not read here.
    if bytes[..bytes.len().min(4096)].contains(&0) {
        return None;
    }
    let d = delimiter(bytes);
    let rows = records(bytes, d);
    let head = rows.iter().position(|r| r.width > 0)?;
    let header = cells(&bytes[rows[head].start..rows[head].end], d);
    let wide = rows[head].width;
    let same = |a: &str, b: &str| {
        let plain = |s: &str| {
            s.chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
                .to_lowercase()
        };
        plain(a) == plain(b)
    };
    let repeated: Vec<usize> = (head + 1..rows.len())
        .filter(|&i| {
            let r = &rows[i];
            wide >= 2 && r.width == wide && {
                let (a, b) = (&bytes[rows[head].start..rows[head].end], &bytes[r.start..r.end]);
                a.trim_ascii() == b.trim_ascii()
            }
        })
        .collect();
    let mut starts: Vec<usize> = Vec::new();
    let mut end = rows.len();
    // From the last row up: how wide the rows below are, and how many there are.
    let (mut below, mut count) = (0, 0);
    for i in (head + 1..rows.len()).rev() {
        let r = &rows[i];
        if r.width >= wide {
            break;
        }
        if r.width >= 2 && count >= 3 && below <= r.width && r.end - r.start < 2000 {
            let labels: Vec<String> = cells(&bytes[r.start..r.end], d).into_iter().take(r.width).collect();
            let label = |c: &String| !c.is_empty() && c.len() <= 60 && !c.bytes().any(|b| b.is_ascii_digit());
            let distinct = labels.iter().enumerate().all(|(i, c)| !labels[..i].contains(c));
            if labels.iter().all(label) && distinct && labels.iter().any(|c| header.iter().any(|h| same(c, h))) {
                starts.push(i);
                end = i;
                (below, count) = (0, 0);
                continue;
            }
        }
        if r.width > 0 {
            below = below.max(r.width);
            count += 1;
        }
    }
    starts.reverse();
    if (starts.is_empty() && repeated.is_empty()) || end <= head + 3 {
        return None;
    }
    let take = |from: usize, to: usize| -> Vec<u8> {
        let kept = (from..to).filter(|i| repeated.binary_search(i).is_err());
        kept.flat_map(|i| bytes[rows[i].start..rows[i].end].iter().copied())
            .collect()
    };
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, "csv"));
    let mut tables = vec![(name.to_string(), take(0, end))];
    for (k, &s) in starts.iter().enumerate() {
        let labels = cells(&bytes[rows[s].start..rows[s].end], d);
        // The first column that the main table does not have tells what the rows are about.
        let own = labels
            .iter()
            .find(|c| !c.is_empty() && !header.iter().any(|h| same(c, h)));
        let own = own.cloned().unwrap_or_else(|| format!("table {}", k + 2));
        let table: Vec<u8> = {
            let width = rows[s].width;
            let to = starts.get(k + 1).copied().unwrap_or(rows.len());
            // Without the empty cells that pad the rows to the width of the main table.
            let trim = |r: &Record| {
                let line = bytes[r.start..r.end].trim_ascii_end();
                let (mut quoted, mut cell) = (false, 1);
                for (i, &b) in line.iter().enumerate() {
                    if b == b'"' {
                        quoted = !quoted;
                    } else if b == d && !quoted {
                        cell += 1;
                        if cell > width {
                            return [&line[..i], b"\n"].concat();
                        }
                    }
                }
                [line, b"\n"].concat()
            };
            rows[s..to].iter().filter(|r| r.width > 0).flat_map(trim).collect()
        };
        tables.push((
            format!("{stem} {}.{extension}", own.replace(['/', '\\', '.'], " ")),
            table,
        ));
    }
    let mut note = Vec::new();
    if !starts.is_empty() {
        note.push(format!(
            "{name} holds {} tables under each other; each was read on its own.",
            tables.len()
        ));
    }
    if !repeated.is_empty() {
        note.push(format!("{name}: {} repeated header line(s) skipped.", repeated.len()));
    }
    Some((tables, note.join(" ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheets_under_each_other_are_separate_tables() {
        let mut f = String::from("Order ID,Region,Item,Price\n");
        for i in 0..9 {
            f += &format!("{i},West,\"Pen, blue\",{i}.5\n");
        }
        f += "Person,Region,,\nAnn,West,,\nBob,East,,\nCy,South,,\nReturned,Order ID,,\nYes,1,,\nYes,2,,\nYes,4,,\n";
        let (tables, note) = split("sales.csv", f.as_bytes()).unwrap();
        let names: Vec<&str> = tables.iter().map(|t| t.0.as_str()).collect();
        assert_eq!(names, ["sales.csv", "sales Person.csv", "sales Returned.csv"]);
        assert_eq!(tables[2].1, b"Returned,Order ID\nYes,1\nYes,2\nYes,4\n");
        assert_eq!(tables[0].1.iter().filter(|b| **b == b'\n').count(), 10);
        assert!(note.contains("3 tables"));
    }

    #[test]
    fn a_repeated_header_is_not_a_record() {
        let f = "id,name\n1,a\n2,b\n3,c\nid,name\n4,d\n";
        let (tables, _) = split("x.csv", f.as_bytes()).unwrap();
        assert_eq!(
            tables,
            [("x.csv".to_string(), b"id,name\n1,a\n2,b\n3,c\n4,d\n".to_vec())]
        );
    }

    #[test]
    fn short_rows_alone_are_no_table() {
        assert!(split("x.csv", b"id,name,city\n1,a,Rome\n2,b\n3,c\n4,d\n5,e\n").is_none());
        assert!(split("x.csv", b"a,b\n1,2\n").is_none());
    }
}
