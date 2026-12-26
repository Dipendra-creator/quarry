//! A new table, column by column or from a file: CSV, JSON and spreadsheets.
//! What a file's columns hold is worked out from every one of its values.

use std::path::Path;

use anyhow::{Context as _, Result, bail};
use chrono::NaiveDate;

use crate::import::{parse_csv, parse_json};
use crate::model::DriverKind;
use crate::schema::TableRef;
use crate::session::Session;
use crate::sql::Dialect;
use crate::types::{Generic, convert, parse_datetime};
use crate::value::Value;

/// One table of a file; a spreadsheet can hold several.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sheet {
    pub name: String,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NewColumn {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub key: bool,
    /// Which column of the file fills it.
    pub from: Option<usize>,
}

/// Text in the encodings that spreadsheets write.
pub fn decode(bytes: &[u8]) -> String {
    let wide = |b: &[u8], of: fn([u8; 2]) -> u16| String::from_utf16_lossy(&b.chunks_exact(2).map(|c| of([c[0], c[1]])).collect::<Vec<_>>());
    match bytes {
        [0xFF, 0xFE, rest @ ..] => wide(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => wide(rest, u16::from_be_bytes),
        _ => match std::str::from_utf8(bytes) {
            Ok(s) => s.trim_start_matches('\u{feff}').to_string(),
            // Windows-1252, which is Latin-1 but for these.
            Err(_) => bytes
                .iter()
                .map(|b| match b {
                    0x80 => '€',
                    0x85 => '…',
                    0x91 => '‘',
                    0x92 => '’',
                    0x93 => '“',
                    0x94 => '”',
                    0x96 => '–',
                    0x97 => '—',
                    0x99 => '™',
                    b => *b as char,
                })
                .collect(),
        },
    }
}

/// The character between the cells: the one the first line has most of.
pub fn delimiter(text: &str) -> char {
    let (mut inside, mut counts) = (false, [(',', 0), (';', 0), ('\t', 0), ('|', 0)]);
    for c in text.trim_start().chars() {
        match c {
            '"' => inside = !inside,
            '\n' if !inside => break,
            c if !inside => counts.iter_mut().filter(|x| x.0 == c).for_each(|x| x.1 += 1),
            _ => {}
        }
    }
    // The first of equals, so a single column counts as comma separated.
    counts.iter().rev().max_by_key(|x| x.1).map_or(',', |x| x.0)
}

fn is(path: &Path, kinds: &[&str]) -> bool {
    path.extension().is_some_and(|e| kinds.iter().any(|k| e.eq_ignore_ascii_case(k)))
}

/// Reads every table of a file. The first row names the columns.
pub fn read(path: &Path) -> Result<Vec<Sheet>> {
    let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    if is(path, &["xlsx", "xlsm", "xlsb", "xls", "ods"]) {
        return read_book(path, &name);
    }
    let text = decode(&std::fs::read(path)?);
    let (columns, rows) = if is(path, &["json", "jsonl", "ndjson"]) {
        parse_json(&text)?
    } else {
        let mut rows = parse_csv(&text, delimiter(&text)).into_iter();
        let columns = rows.next().unwrap_or_default();
        let mut out = vec![];
        for (i, r) in rows.enumerate() {
            if r.len() != columns.len() {
                bail!("line {} has {} cells, and the first line names {} columns", i + 2, r.len(), columns.len());
            }
            out.push(r.into_iter().map(|c| if c.is_empty() { Value::Null } else { Value::Text(c) }).collect());
        }
        (columns, out)
    };
    if columns.is_empty() {
        bail!("the file is empty");
    }
    Ok(vec![Sheet { name, columns: names(columns), rows }])
}

fn read_book(path: &Path, file: &str) -> Result<Vec<Sheet>> {
    use calamine::{Data, Reader};
    let mut book = calamine::open_workbook_auto(path).context("this spreadsheet cannot be read")?;
    let mut out = vec![];
    let sheets = book.worksheets();
    let only = sheets.iter().filter(|(_, r)| !r.is_empty()).count() == 1;
    for (name, range) in sheets {
        let value = |d: &Data| match d {
            Data::Empty | Data::Error(_) => Value::Null,
            Data::String(s) if s.is_empty() => Value::Null,
            Data::String(s) => Value::Text(s.clone()),
            Data::Bool(b) => Value::Bool(*b),
            Data::Int(i) => Value::Int(*i),
            // Every number of a spreadsheet is a float.
            Data::Float(f) if f.fract() == 0.0 && f.abs() < 9e15 => Value::Int(*f as i64),
            Data::Float(f) => Value::Float(*f),
            Data::DateTime(t) => match t.as_datetime() {
                Some(t) if t.time() == chrono::NaiveTime::MIN => Value::Text(t.format("%Y-%m-%d").to_string()),
                Some(t) => Value::Text(t.format("%Y-%m-%d %H:%M:%S").to_string()),
                None => Value::Float(t.as_f64()),
            },
            other => Value::Text(other.to_string()),
        };
        let mut rows = range.rows().map(|r| r.iter().map(value).collect::<Vec<_>>()).skip_while(|r| r.iter().all(Value::is_null));
        let Some(head) = rows.next() else { continue };
        // Columns to the right that nothing names and nothing fills.
        let rows: Vec<Vec<Value>> = rows.filter(|r| !r.iter().all(Value::is_null)).collect();
        let used: Vec<usize> = (0..head.len()).filter(|c| !head[*c].is_null() || rows.iter().any(|r| !r[*c].is_null())).collect();
        out.push(Sheet {
            name: if only { file.to_string() } else { name },
            columns: names(used.iter().map(|c| head[*c].as_edit_text().unwrap_or_default()).collect()),
            rows: rows.into_iter().map(|r| used.iter().map(|c| r[*c].clone()).collect()).collect(),
        });
    }
    if out.is_empty() {
        bail!("the spreadsheet is empty");
    }
    Ok(out)
}

/// Column names without line breaks, empty ones and doubles.
fn names(columns: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for (i, c) in columns.into_iter().enumerate() {
        let c = c.split_whitespace().collect::<Vec<_>>().join(" ");
        let base = if c.is_empty() { format!("column_{}", i + 1) } else { c };
        let taken = |n: &str, out: &[String]| out.iter().any(|o| o.eq_ignore_ascii_case(n));
        let name = std::iter::once(base.clone()).chain((2..).map(|n| format!("{base}_{n}"))).find(|n| !taken(n, &out)).unwrap_or(base);
        out.push(name);
    }
    out
}

/// A name for the table that needs no quotes anywhere.
pub fn table_name(file: &str) -> String {
    let mut out = String::new();
    for c in file.trim().chars() {
        match c {
            c if c.is_alphanumeric() => out.extend(c.to_lowercase()),
            _ if !out.ends_with('_') && !out.is_empty() => out.push('_'),
            _ => {}
        }
    }
    let out = out.trim_end_matches('_');
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) { format!("table_{out}").trim_end_matches('_').into() } else { out.into() }
}

/// What every value of a column fits in.
fn guess(values: &[&Value]) -> Generic {
    let texts: Vec<String> = values.iter().map(|v| v.display()).collect();
    let all = |f: &dyn Fn(&str) -> bool| !texts.is_empty() && texts.iter().all(|t| f(t));
    // 007 is a code, and so is +91.
    let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    let whole = |t: &str| digits(t) && (t == "0" || !t.starts_with('0'));
    let unsigned = |t: &str| t.strip_prefix('-').unwrap_or(t).to_string();
    if all(&|t| t.eq_ignore_ascii_case("true") || t.eq_ignore_ascii_case("false")) {
        return Generic::Bool;
    }
    if all(&|t| whole(&unsigned(t)) && t.parse::<i64>().is_ok()) {
        let small = texts.iter().all(|t| t.parse::<i64>().is_ok_and(|n| n.abs() < 1_000_000_000));
        return Generic::Int { bits: if small { 32 } else { 64 }, unsigned: false };
    }
    let parts = |t: &str| {
        let t = unsigned(t);
        let (a, b) = t.split_once('.').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or((t, String::new()));
        (whole(&a) && (b.is_empty() || digits(&b))).then_some((a.len() as u32, b.len() as u32))
    };
    if all(&|t| parts(t).is_some()) {
        let (a, b) = texts.iter().filter_map(|t| parts(t)).fold((0, 0), |m, p| (m.0.max(p.0), m.1.max(p.1)));
        // Room for larger ones to come.
        if a + b <= 30 && b <= 10 {
            return Generic::Decimal(Some(((a + b + 4).max(12), b.max(2))));
        }
    }
    if all(&|t| t.starts_with(|c: char| c.is_ascii_digit() || c == '-') && t.parse::<f64>().is_ok_and(f64::is_finite) && !t.starts_with("00")) && !texts.iter().any(|t| digits(t) && !whole(t)) {
        return Generic::Float64;
    }
    if all(&|t| t.len() == 10 && NaiveDate::parse_from_str(t, "%Y-%m-%d").is_ok()) {
        return Generic::Date;
    }
    if all(&|t| t.len() >= 10 && parse_datetime(t).is_some()) {
        let zone = texts.iter().any(|t| parse_datetime(t).is_some_and(|d| d.1.is_some()));
        return if zone { Generic::DateTimeTz(6) } else { Generic::DateTime(6) };
    }
    if all(&|t| t.len() == 36 && uuid::Uuid::parse_str(t).is_ok()) {
        return Generic::Uuid;
    }
    Generic::Text
}

/// The columns to make for a sheet on `kind`.
pub fn columns_for(sheet: &Sheet, kind: DriverKind) -> Vec<NewColumn> {
    let short = matches!(kind.base(), DriverKind::MySql | DriverKind::MariaDb | DriverKind::SqlServer);
    sheet
        .columns
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let values: Vec<&Value> = sheet.rows.iter().map(|r| &r[i]).filter(|v| !v.is_null()).collect();
            let full = values.len() == sheet.rows.len() && !values.is_empty();
            let mut g = guess(&values);
            if g == Generic::Text && short && values.iter().all(|v| v.display().chars().count() <= 255) {
                g = Generic::VarChar(255);
            }
            let key = full && name.eq_ignore_ascii_case("id") && {
                let mut seen = std::collections::HashSet::new();
                values.iter().all(|v| seen.insert(v.display()))
            };
            NewColumn { name: name.clone(), data_type: g.render(kind, key).0, nullable: !key, key, from: Some(i) }
        })
        .collect()
}

pub fn create_sql(d: Dialect, table: &TableRef, columns: &[NewColumn]) -> String {
    if d.0 == DriverKind::ClickHouse {
        return create_clickhouse(d, table, columns);
    }
    let mut lines: Vec<String> =
        columns.iter().map(|c| format!("  {} {}{}", d.quote_ident(c.name.trim()), c.data_type.trim(), if c.nullable && !c.key { "" } else { " NOT NULL" })).collect();
    let key: Vec<String> = columns.iter().filter(|c| c.key).map(|c| d.quote_ident(c.name.trim())).collect();
    if !key.is_empty() {
        lines.push(format!("  PRIMARY KEY ({})", key.join(", ")));
    }
    format!("CREATE TABLE {} (\n{}\n);", d.table(table), lines.join(",\n"))
}

/// ClickHouse keeps "may be empty" in the type, and orders rows by a key that
/// does not have to be unique.
fn create_clickhouse(d: Dialect, table: &TableRef, columns: &[NewColumn]) -> String {
    let lines: Vec<String> = columns
        .iter()
        .map(|c| {
            let t = c.data_type.trim();
            // Lists and the like cannot be Nullable, and need not be.
            let wrap = c.nullable && !c.key && !["Nullable(", "LowCardinality(", "Array(", "Map(", "Tuple(", "Nested("].iter().any(|w| t.starts_with(w));
            format!("  {} {}", d.quote_ident(c.name.trim()), if wrap { format!("Nullable({t})") } else { t.to_string() })
        })
        .collect();
    let key: Vec<String> = columns.iter().filter(|c| c.key).map(|c| d.quote_ident(c.name.trim())).collect();
    format!("CREATE TABLE {} (\n{}\n) ENGINE = MergeTree ORDER BY ({});", d.table(table), lines.join(",\n"), key.join(", "))
}

impl Session {
    /// Makes the table and fills it from the sheet. If the rows don't go in,
    /// the table goes away again. Returns how many rows went in.
    pub async fn create_table(&self, table: &TableRef, columns: &[NewColumn], sheet: Option<&Sheet>) -> Result<usize> {
        if !self.kind().is_sql() {
            bail!("tables can be made on SQL databases");
        }
        if table.name.trim().is_empty() {
            bail!("the table needs a name");
        }
        if columns.is_empty() {
            bail!("the table needs a column");
        }
        for (i, c) in columns.iter().enumerate() {
            if c.name.trim().is_empty() || c.data_type.trim().is_empty() {
                bail!("column {} needs a name and a type", i + 1);
            }
            if columns[..i].iter().any(|o| o.name.trim().eq_ignore_ascii_case(c.name.trim())) {
                bail!("there are two columns called {}", c.name.trim());
            }
        }
        // ClickHouse would put in a zero or an empty text without a word.
        if let Some((c, line)) = sheet.filter(|_| self.kind() == DriverKind::ClickHouse).and_then(|s| {
            columns.iter().filter(|c| !c.nullable || c.key).find_map(|c| {
                let from = c.from?;
                Some((c, s.rows.iter().position(|r| r[from].is_null())? + 1))
            })
        }) {
            bail!("row {line} has no value for {}, which has to have one", c.name.trim());
        }
        let d = self.dialect();
        self.execute(&create_sql(d, table, columns)).await?;
        let Some(sheet) = sheet.filter(|s| !s.rows.is_empty()) else { return Ok(0) };
        let filled: Vec<(&NewColumn, usize, Generic)> =
            columns.iter().filter_map(|c| c.from.map(|f| (c, f, crate::types::parse(self.kind(), &c.data_type)))).collect();
        let names = filled.iter().map(|(c, ..)| d.quote_ident(c.name.trim())).collect::<Vec<_>>().join(", ");
        let kind = self.kind();
        let cell = |r: &[Value], from: usize, g: &Generic| {
            // MySQL and ClickHouse take no zone in a date; the moment is kept in UTC.
            let clickhouse = kind == DriverKind::ClickHouse;
            if let (Value::Text(t), Generic::DateTime(_) | Generic::DateTimeTz(_), true) = (&r[from], g, clickhouse || (kind.is_mysql() && matches!(g, Generic::DateTime(_)))) {
                if let Some((at, zone)) = parse_datetime(t).filter(|d| d.1.is_some() || clickhouse) {
                    let zone = zone.unwrap_or(chrono::FixedOffset::east_opt(0).unwrap());
                    return d.literal(&Value::Text((at - zone).format("%Y-%m-%d %H:%M:%S%.f").to_string()));
                }
            }
            d.literal(&convert(r[from].clone(), g, kind).unwrap_or_else(|_| r[from].clone()))
        };
        let inserts: Vec<String> = sheet
            .rows
            .chunks(500)
            .map(|rows| {
                let rows: Vec<String> = rows.iter().map(|r| format!("({})", filled.iter().map(|(_, from, g)| cell(r, *from, g)).collect::<Vec<_>>().join(", "))).collect();
                format!("INSERT INTO {} ({names}) VALUES\n{};", d.table(table), rows.join(",\n"))
            })
            .collect();
        if let Err(e) = self.batch(&inserts).await {
            let gone = self.execute(&format!("DROP TABLE {}", d.table(table))).await;
            return Err(e.context(if gone.is_ok() { "The rows did not fit, so the new table was removed again" } else { "The rows did not fit. The new table is there, but empty" }));
        }
        let what = format!("imported {} into the new table {}", crate::chart::count(sheet.rows.len() as u64, "row"), table.qualified());
        self.record_history(&format!("-- {what}"));
        self.note_change(&what, "An import cannot be undone from here. Delete the table if you don't want it.");
        Ok(sheet.rows.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn types(csv: &str, kind: DriverKind) -> Vec<String> {
        let mut rows = parse_csv(csv, delimiter(csv)).into_iter();
        let columns = names(rows.next().unwrap());
        let rows = rows.map(|r| r.into_iter().map(|c| if c.is_empty() { Value::Null } else { Value::Text(c) }).collect()).collect();
        columns_for(&Sheet { name: "t".into(), columns, rows }, kind).into_iter().map(|c| format!("{} {}{}", c.name, c.data_type, if c.key { " key" } else { "" })).collect()
    }

    #[test]
    fn guesses() {
        let csv = "id,big,price,code,day,at,ok,note,empty,ratio\n1,5000000000,3.5,007,2024-02-29,2024-01-01 10:00:00,true,hi,,1e-3\n2,1,-10.25,12,2024-03-01,2024-01-02T11:00:00,FALSE,1,,2.5\n";
        assert_eq!(
            types(csv, DriverKind::Postgres),
            [
                "id integer key",
                "big bigint",
                "price numeric(12,2)",
                "code text",
                "day date",
                "at timestamp(6) without time zone",
                "ok boolean",
                "note text",
                "empty text",
                "ratio double precision"
            ]
        );
        assert_eq!(types("id;when\n1;2024-01-01T00:00:00Z\n1;2024-01-01T00:00:00+05:30\n", DriverKind::MySql), ["id int", "when datetime(6)"]);
        assert_eq!(types("a\n2024-13-01\n", DriverKind::Sqlite), ["a TEXT"]);
        assert_eq!(types("phone\n+911234567890\n", DriverKind::Postgres), ["phone text"]);
    }

    #[test]
    fn text_of_files() {
        assert_eq!(decode(b"caf\xe9 \x80"), "café €");
        assert_eq!(decode(b"\xef\xbb\xbfid"), "id");
        assert_eq!(decode(b"\xff\xfea\x00\xe9\x00"), "aé");
        assert_eq!((delimiter("a;b,c;d\n,,,,"), delimiter("\"a,b,c\"\td\n"), delimiter("one\n")), (';', '\t', ','));
        assert_eq!(names(vec!["A".into(), "".into(), "a".into(), "two\nlines".into()]), ["A", "column_2", "a_2", "two lines"]);
        assert_eq!((table_name("Sales 2024 (final)"), table_name("2024"), table_name("--")), ("sales_2024_final".into(), "table_2024".into(), "table".to_string()));
    }

    #[test]
    fn sql() {
        let c = |name: &str, t: &str, nullable, key| NewColumn { name: name.into(), data_type: t.into(), nullable, key, from: None };
        assert_eq!(
            create_sql(Dialect(DriverKind::Postgres), &TableRef::new(Some("s"), "t"), &[c("id", "int", true, true), c("b c", "text", true, false), c("d", "int", false, false)]),
            "CREATE TABLE \"s\".\"t\" (\n  \"id\" int NOT NULL,\n  \"b c\" text,\n  \"d\" int NOT NULL,\n  PRIMARY KEY (\"id\")\n);"
        );
    }
}
