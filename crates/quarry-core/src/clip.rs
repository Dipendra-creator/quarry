//! Cells on the clipboard: what is selected in a grid, as text in several
//! formats, and what comes from a spreadsheet, as cells.

use crate::export::{to_csv, to_inserts};
use crate::query::{QueryResult, ResultColumn};
use crate::schema::TableRef;
use crate::sql::Dialect;
use crate::value::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyFormat {
    /// What spreadsheets paste: tabs between cells.
    Cells,
    CellsWithNames,
    Csv,
    Json,
    Markdown,
    Insert,
    Update,
    /// `(1, 2, 3)`, for an `IN`.
    List,
}

impl CopyFormat {
    pub const ALL: [CopyFormat; 8] = [
        CopyFormat::Cells,
        CopyFormat::CellsWithNames,
        CopyFormat::Csv,
        CopyFormat::Json,
        CopyFormat::Markdown,
        CopyFormat::Insert,
        CopyFormat::Update,
        CopyFormat::List,
    ];

    pub fn label(self) -> &'static str {
        match self {
            CopyFormat::Cells => "Copy",
            CopyFormat::CellsWithNames => "Text with column names",
            CopyFormat::Csv => "CSV",
            CopyFormat::Json => "JSON",
            CopyFormat::Markdown => "Markdown table",
            CopyFormat::Insert => "INSERT statements",
            CopyFormat::Update => "UPDATE statements",
            CopyFormat::List => "List for IN (...)",
        }
    }

    pub fn needs_sql(self) -> bool {
        matches!(self, CopyFormat::Insert | CopyFormat::Update | CopyFormat::List)
    }
}

/// The selected cells: whole rows, and which of their columns.
pub struct Cells<'a> {
    pub columns: &'a [ResultColumn],
    pub rows: &'a [Vec<Value>],
    pub picked: &'a [usize],
    pub table: &'a TableRef,
    /// Primary key columns; empty when the table has none or is not known.
    pub key: &'a [String],
}

impl Cells<'_> {
    pub fn copy(&self, format: CopyFormat, dialect: Dialect) -> String {
        match format {
            // One cell goes as it is, quotes and line breaks included.
            CopyFormat::Cells if self.rows.len() == 1 && self.picked.len() == 1 => match &self.rows[0][self.picked[0]] {
                Value::Null => "NULL".into(),
                v => v.display(),
            },
            CopyFormat::Cells => self.tabbed(false),
            CopyFormat::CellsWithNames => self.tabbed(true),
            CopyFormat::Csv => to_csv(&self.part()),
            CopyFormat::Json => serde_json::to_string_pretty(&self.part().rows_as_objects(usize::MAX)).unwrap_or_default(),
            CopyFormat::Markdown => self.markdown(),
            CopyFormat::Insert => to_inserts(&self.part(), dialect, self.table),
            CopyFormat::Update => self.updates(dialect),
            CopyFormat::List => {
                let mut list: Vec<String> = vec![];
                for v in self.rows.iter().flat_map(|r| self.picked.iter().map(|c| &r[*c])).filter(|v| !v.is_null()) {
                    let v = dialect.literal(v);
                    if !list.contains(&v) {
                        list.push(v);
                    }
                }
                format!("({})", list.join(", "))
            }
        }
    }

    fn part(&self) -> QueryResult {
        QueryResult {
            columns: self.picked.iter().map(|c| self.columns[*c].clone()).collect(),
            rows: self.rows.iter().map(|r| self.picked.iter().map(|c| r[*c].clone()).collect()).collect(),
            ..Default::default()
        }
    }

    fn tabbed(&self, names: bool) -> String {
        let quote = |s: String| if s.contains(['\t', '\n', '\r']) || s.starts_with('"') { format!("\"{}\"", s.replace('"', "\"\"")) } else { s };
        let mut lines: Vec<String> = vec![];
        if names {
            lines.push(self.picked.iter().map(|c| quote(self.columns[*c].name.clone())).collect::<Vec<_>>().join("\t"));
        }
        for r in self.rows {
            lines.push(self.picked.iter().map(|c| quote(r[*c].display())).collect::<Vec<_>>().join("\t"));
        }
        lines.join("\n")
    }

    fn markdown(&self) -> String {
        let cell = |s: String| s.replace('\\', "\\\\").replace('|', "\\|").replace("\r\n", "<br>").replace(['\n', '\r'], "<br>");
        let line = |cells: Vec<String>| format!("| {} |\n", cells.join(" | "));
        let part = self.part();
        let mut out = line(part.columns.iter().map(|c| cell(c.name.clone())).collect());
        let number = |i: usize| part.rows.iter().any(|r| r[i].is_numeric()) && part.rows.iter().all(|r| r[i].is_null() || r[i].is_numeric());
        out.push_str(&line((0..part.columns.len()).map(|i| if number(i) { "---:".into() } else { "---".into() }).collect()));
        for r in &part.rows {
            out.push_str(&line(r.iter().map(|v| if v.is_null() { String::new() } else { cell(v.display()) }).collect()));
        }
        out
    }

    /// One statement a row, found by the primary key, or by every column
    /// where there is none.
    fn updates(&self, dialect: Dialect) -> String {
        let has_key = !self.key.is_empty() && self.key.iter().all(|k| self.columns.iter().any(|c| c.name == *k));
        let is_key = |c: usize| has_key && self.key.contains(&self.columns[c].name);
        let set: Vec<usize> = self.picked.iter().copied().filter(|c| !is_key(*c)).collect();
        // Only the key is selected: nothing to set but the rest of the row.
        let set = if set.is_empty() { (0..self.columns.len()).filter(|c| !is_key(*c)).collect() } else { set };
        let name = |c: usize| dialect.quote_ident(&self.columns[c].name);
        self.rows
            .iter()
            .map(|r| {
                let sets = set.iter().map(|c| format!("{} = {}", name(*c), dialect.literal(&r[*c]))).collect::<Vec<_>>().join(", ");
                let finds = (0..self.columns.len())
                    .filter(|c| is_key(*c) || !has_key)
                    .map(|c| if r[c].is_null() { format!("{} IS NULL", name(c)) } else { format!("{} = {}", name(c), dialect.literal(&r[c])) })
                    .collect::<Vec<_>>()
                    .join(" AND ");
                format!("UPDATE {} SET {sets} WHERE {finds};\n", dialect.table(self.table))
            })
            .collect()
    }
}

/// Rows of text cells from the clipboard, as spreadsheets put them there.
pub fn parse(text: &str) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut cell) = (vec![], vec![], String::new());
    let mut chars = text.chars().peekable();
    // A quote opens a quoted cell only where a cell starts, and only if it closes at the end of one.
    let mut start = true;
    while let Some(c) = chars.next() {
        match c {
            '"' if start => {
                match quoted(chars.clone()) {
                    Some((value, used)) => {
                        cell = value;
                        for _ in 0..used {
                            chars.next();
                        }
                    }
                    None => cell.push('"'),
                }
                start = false;
            }
            '\t' => {
                row.push(std::mem::take(&mut cell));
                start = true;
            }
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' | '\r' => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
                start = true;
            }
            c => {
                cell.push(c);
                start = false;
            }
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    rows
}

/// The value after an opening quote, and how many characters it took.
fn quoted(mut chars: std::iter::Peekable<std::str::Chars>) -> Option<(String, usize)> {
    let (mut out, mut used) = (String::new(), 0);
    while let Some(c) = chars.next() {
        used += 1;
        if c != '"' {
            out.push(c);
        } else if chars.peek() == Some(&'"') {
            chars.next();
            used += 1;
            out.push('"');
        } else {
            return matches!(chars.peek(), None | Some('\t' | '\n' | '\r')).then_some((out, used));
        }
    }
    None
}

/// "12 cells, 10 numbers: sum 55, average 5.5" of a selection.
pub fn summary<'a>(cells: impl Iterator<Item = &'a Value>) -> String {
    let (mut count, mut whole, mut sum, mut numbers) = (0u64, Some(0i128), 0f64, 0u64);
    for v in cells {
        count += 1;
        let number = match v {
            Value::Int(i) => {
                whole = whole.and_then(|w| w.checked_add(*i as i128));
                Some(*i as f64)
            }
            Value::Float(f) if f.is_finite() => {
                whole = None;
                Some(*f)
            }
            // Decimals come as text, so that no digit is lost.
            Value::Text(t) if t.len() < 40 && t.starts_with(|c: char| c.is_ascii_digit() || c == '-') => {
                let n = t.parse::<f64>().ok().filter(|n| n.is_finite());
                if n.is_some() {
                    whole = None;
                }
                n
            }
            _ => None,
        };
        if let Some(n) = number {
            numbers += 1;
            sum += n;
        }
    }
    let cells = crate::chart::count(count, "cell");
    if numbers < 2 {
        return cells;
    }
    let round = |n: f64| {
        let s = format!("{n:.4}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    let sum_text = whole.map(|w| w.to_string()).unwrap_or_else(|| round(sum));
    let of = if numbers == count { String::new() } else { format!(", {numbers} numbers") };
    format!("{cells}{of}: sum {sum_text}, average {}", round(sum / numbers as f64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DriverKind;

    fn copy(format: CopyFormat, picked: &[usize], key: &[String]) -> String {
        let columns: Vec<ResultColumn> = ["id", "name", "note"].iter().map(|n| ResultColumn { name: n.to_string(), ..Default::default() }).collect();
        let rows = vec![vec![Value::Int(1), "a|b".into(), Value::Null], vec![Value::Int(2), "two\nlines".into(), "it's".into()]];
        let table = TableRef::new(Some("s"), "t");
        Cells { columns: &columns, rows: &rows, picked, table: &table, key }.copy(format, Dialect(DriverKind::Postgres))
    }

    #[test]
    fn formats() {
        let id = ["id".to_string()];
        assert_eq!(copy(CopyFormat::Cells, &[0, 1], &id), "1\ta|b\n2\t\"two\nlines\"");
        assert_eq!(copy(CopyFormat::CellsWithNames, &[2, 0], &id), "note\tid\nNULL\t1\nit's\t2");
        assert_eq!(copy(CopyFormat::Csv, &[0, 2], &id), "id,note\n1,\n2,it's\n");
        assert_eq!(copy(CopyFormat::Markdown, &[0, 1], &id), "| id | name |\n| ---: | --- |\n| 1 | a\\|b |\n| 2 | two<br>lines |\n");
        assert_eq!(copy(CopyFormat::List, &[0], &id), "(1, 2)");
        assert_eq!(copy(CopyFormat::List, &[2], &id), "('it''s')");
        assert_eq!(copy(CopyFormat::Insert, &[0, 2], &id), "INSERT INTO \"s\".\"t\" (\"id\", \"note\") VALUES (1, NULL);\nINSERT INTO \"s\".\"t\" (\"id\", \"note\") VALUES (2, 'it''s');\n");
        assert_eq!(copy(CopyFormat::Update, &[0, 2], &id), "UPDATE \"s\".\"t\" SET \"note\" = NULL WHERE \"id\" = 1;\nUPDATE \"s\".\"t\" SET \"note\" = 'it''s' WHERE \"id\" = 2;\n");
        assert!(copy(CopyFormat::Update, &[1], &[]).starts_with("UPDATE \"s\".\"t\" SET \"name\" = 'a|b' WHERE \"id\" = 1 AND \"name\" = 'a|b' AND \"note\" IS NULL;"));
        assert!(copy(CopyFormat::Json, &[0], &id).contains("\"id\": 1"));
    }

    #[test]
    fn from_a_spreadsheet_and_back() {
        let rows = |s: &str| parse(s);
        assert_eq!(rows("a\tb\r\n1\t\"x\ny\"\r\n"), [["a", "b"], ["1", "x\ny"]]);
        assert_eq!(rows("\"say \"\"hi\"\"\"\t2"), [["say \"hi\"", "2"]]);
        // Not a quoted cell: the quote is a part of the text.
        assert_eq!(rows("\"5 inch\" pipe\tb"), [["\"5 inch\" pipe", "b"]]);
        assert_eq!(rows("\"open\tb"), [["\"open", "b"]]);
        assert_eq!(rows("a\t\nb\t"), [["a", ""], ["b", ""]]);
        assert!(rows("").is_empty());
        assert_eq!(rows(&copy(CopyFormat::Cells, &[0, 1], &[])), [["1", "a|b"], ["2", "two\nlines"]]);
    }

    #[test]
    fn summaries() {
        let v = |s: &str| Value::Text(s.into());
        assert_eq!(summary([Value::Int(1), Value::Int(2), Value::Int(4)].iter()), "3 cells: sum 7, average 2.3333");
        assert_eq!(summary([v("10.50"), v("2.25"), Value::Null, v("x")].iter()), "4 cells, 2 numbers: sum 12.75, average 6.375");
        assert_eq!(summary([v("a"), v("b")].iter()), "2 cells");
        assert_eq!(summary([v("2024-01-01"), v("2024-01-02")].iter()), "2 cells");
    }
}
