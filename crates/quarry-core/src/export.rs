//! Result export: CSV, JSON and SQL INSERT statements.

use std::path::Path;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::clip::{Cells, CopyFormat};
use crate::query::QueryResult;
use crate::schema::TableRef;
use crate::sql::Dialect;
use crate::value::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    Csv,
    Json,
    Sql,
    Xlsx,
    Markdown,
}

impl ExportFormat {
    pub const ALL: [ExportFormat; 5] = [ExportFormat::Csv, ExportFormat::Xlsx, ExportFormat::Json, ExportFormat::Sql, ExportFormat::Markdown];

    pub fn extension(self) -> &'static str {
        match self {
            ExportFormat::Csv => "csv",
            ExportFormat::Json => "json",
            ExportFormat::Sql => "sql",
            ExportFormat::Xlsx => "xlsx",
            ExportFormat::Markdown => "md",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ExportFormat::Csv => "CSV",
            ExportFormat::Json => "JSON",
            ExportFormat::Sql => "SQL",
            ExportFormat::Xlsx => "Excel",
            ExportFormat::Markdown => "Markdown",
        }
    }
}

/// Writes a result to a file. `table` names the INSERT target for SQL and
/// the sheet of a spreadsheet.
pub fn write(result: &QueryResult, format: ExportFormat, dialect: Dialect, table: &TableRef, path: &Path) -> Result<()> {
    if format == ExportFormat::Xlsx {
        return to_xlsx(result, &table.name, path);
    }
    std::fs::write(path, export(result, format, dialect, table))?;
    Ok(())
}

/// The same as text; a spreadsheet, which is none, becomes its CSV.
pub fn export(result: &QueryResult, format: ExportFormat, dialect: Dialect, table: &TableRef) -> String {
    match format {
        ExportFormat::Xlsx => to_csv(result),
        ExportFormat::Markdown => {
            let picked: Vec<usize> = (0..result.columns.len()).collect();
            Cells { columns: &result.columns, rows: &result.rows, picked: &picked, table, key: &[] }.copy(CopyFormat::Markdown, dialect)
        }
        ExportFormat::Csv => to_csv(result),
        ExportFormat::Json => serde_json::to_string_pretty(&result.rows_as_objects(usize::MAX)).unwrap_or_default(),
        ExportFormat::Sql => to_inserts(result, dialect, table),
    }
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

pub fn to_csv(result: &QueryResult) -> String {
    let mut out = result.columns.iter().map(|c| csv_field(&c.name)).collect::<Vec<_>>().join(",");
    out.push('\n');
    for row in &result.rows {
        let line: Vec<String> = row
            .iter()
            .map(|v| match v {
                Value::Null => String::new(),
                v => csv_field(&v.display()),
            })
            .collect();
        out.push_str(&line.join(","));
        out.push('\n');
    }
    out
}

pub fn to_inserts(result: &QueryResult, dialect: Dialect, table: &TableRef) -> String {
    let cols = result.columns.iter().map(|c| dialect.quote_ident(&c.name)).collect::<Vec<_>>().join(", ");
    result
        .rows
        .iter()
        .map(|row| {
            let vals = row.iter().map(|v| dialect.literal(v)).collect::<Vec<_>>().join(", ");
            format!("INSERT INTO {} ({cols}) VALUES ({vals});\n", dialect.table(table))
        })
        .collect()
}

/// A workbook with one sheet. Numbers go in as numbers, everything else as
/// text, so that a code like 007 or a formula stays what it is.
pub fn to_xlsx(result: &QueryResult, sheet: &str, path: &Path) -> Result<()> {
    use rust_xlsxwriter::{Format, Workbook};
    // Excel's own limits.
    if result.rows.len() >= 1_048_576 || result.columns.len() > 16_384 {
        bail!("a sheet holds 1,048,575 rows and 16,384 columns at most. Export as CSV instead");
    }
    let mut book = Workbook::new();
    let page = book.add_worksheet();
    let name: String = sheet.chars().map(|c| if "[]:*?/\\".contains(c) { '_' } else { c }).take(31).collect();
    let name = name.trim_matches('\'');
    page.set_name(if name.is_empty() { "Rows" } else { name })?;
    let bold = Format::new().set_bold();
    for (c, column) in result.columns.iter().enumerate() {
        page.write_string_with_format(0, c as u16, &column.name, &bold)?;
        let longest = result.rows.iter().take(200).map(|r| r[c].display().chars().take(60).count()).chain([column.name.chars().count()]).max().unwrap_or(8);
        page.set_column_width(c as u16, (longest as f64 + 2.).clamp(6., 60.))?;
    }
    page.set_freeze_panes(1, 0)?;
    for (r, row) in result.rows.iter().enumerate() {
        for (c, v) in row.iter().enumerate() {
            let (r, c) = (r as u32 + 1, c as u16);
            match v {
                Value::Null => {}
                Value::Bool(b) => drop(page.write_boolean(r, c, *b)?),
                // Past 15 digits Excel would round.
                Value::Int(i) if i.unsigned_abs() < 1_000_000_000_000_000 => drop(page.write_number(r, c, *i as f64)?),
                Value::Float(f) if f.is_finite() => drop(page.write_number(r, c, *f)?),
                v => match decimal(v, &result.columns[c as usize].type_name) {
                    Some(n) => drop(page.write_number(r, c, n)?),
                    None => {
                        let text = v.display();
                        if text.encode_utf16().count() > 32_767 {
                            bail!("the value of {} in row {r} has more than 32,767 characters, which is all a cell holds. Export as CSV instead", result.columns[c as usize].name);
                        }
                        page.write_string(r, c, text)?;
                    }
                },
            }
        }
    }
    book.save(path)?;
    Ok(())
}

/// An exact decimal, which comes as text, when Excel can hold it.
fn decimal(v: &Value, type_name: &str) -> Option<f64> {
    let t = type_name.to_lowercase();
    match v {
        Value::Text(s) if (t.contains("numeric") || t.contains("decimal") || t.contains("money")) && s.bytes().filter(u8::is_ascii_digit).count() <= 15 => s.parse().ok(),
        _ => None,
    }
}

/// Tab-separated rows for the clipboard ("Copy" in the grid).
pub fn to_tsv(columns: Option<&[String]>, rows: &[Vec<Value>]) -> String {
    let mut out = String::new();
    if let Some(cols) = columns {
        out.push_str(&cols.join("\t"));
        out.push('\n');
    }
    for row in rows {
        out.push_str(&row.iter().map(|v| v.display().replace(['\t', '\n'], " ")).collect::<Vec<_>>().join("\t"));
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DriverKind;
    use crate::query::ResultColumn;

    #[test]
    fn formats() {
        let r = QueryResult {
            columns: vec![ResultColumn { name: "a".into(), ..Default::default() }, ResultColumn { name: "b".into(), ..Default::default() }],
            rows: vec![vec![Value::Int(1), Value::Text("x, \"y\"".into())], vec![Value::Null, Value::Text("z".into())]],
            ..Default::default()
        };
        assert_eq!(to_csv(&r), "a,b\n1,\"x, \"\"y\"\"\"\n,z\n");
        assert_eq!(
            to_inserts(&r, Dialect(DriverKind::MySql), &TableRef::new(None, "t")),
            "INSERT INTO `t` (`a`, `b`) VALUES (1, 'x, \"y\"');\nINSERT INTO `t` (`a`, `b`) VALUES (NULL, 'z');\n"
        );
        assert!(export(&r, ExportFormat::Json, Dialect(DriverKind::MySql), &TableRef::new(None, "t")).contains("\"a\": 1"));
    }
}
