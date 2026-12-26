//! CSV and JSON import: parse, map header names to table columns, insert in batches
//! inside one transaction.

use std::collections::HashSet;

use anyhow::{Context as _, Result, bail};

use crate::schema::{TableRef, TableStructure};
use crate::sql::Dialect;
use crate::value::Value;

/// RFC 4180 CSV: quoted fields may hold the delimiter, quotes ("") and newlines.
pub fn parse_csv(text: &str, delimiter: char) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    field.push('"');
                    chars.next();
                }
                '"' => quoted = false,
                c => field.push(c),
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => quoted = true,
            c if c == delimiter => row.push(std::mem::take(&mut field)),
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' | '\r' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            c => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows.retain(|r| !(r.len() == 1 && r[0].is_empty()));
    rows
}

/// Rows of a JSON file: a list of objects, or an object per line. The first
/// row is the header with every key that any of them has; what an object
/// lacks is NULL, and a list or object inside becomes its JSON text.
pub fn parse_json(text: &str) -> Result<(Vec<String>, Vec<Vec<Value>>)> {
    let text = text.trim_start_matches('\u{feff}').trim();
    let mut objects = vec![];
    for (n, value) in serde_json::Deserializer::from_str(text).into_iter::<serde_json::Value>().enumerate() {
        match value.with_context(|| format!("this is not JSON that Quarry can read (after {n} entries)"))? {
            serde_json::Value::Array(list) if n == 0 => objects.extend(list),
            one => objects.push(one),
        }
    }
    let mut header: Vec<String> = vec![];
    let mut seen = HashSet::new();
    let mut maps = vec![];
    for (i, o) in objects.into_iter().enumerate() {
        let serde_json::Value::Object(map) = o else { bail!("entry {} is not an object with a value per column", i + 1) };
        for key in map.keys() {
            if seen.insert(key.clone()) {
                header.push(key.clone());
            }
        }
        maps.push(map);
    }
    let rows = maps
        .into_iter()
        .map(|mut map| {
            let value = |v| match v {
                None | Some(serde_json::Value::Null) => Value::Null,
                Some(serde_json::Value::Bool(b)) => Value::Bool(b),
                Some(serde_json::Value::String(s)) => Value::Text(s),
                // As text, so that no digit is lost; the column's type decides.
                Some(other) => Value::Text(other.to_string()),
            };
            header.iter().map(|k| value(map.remove(k))).collect()
        })
        .collect();
    Ok((header, rows))
}

/// INSERT statements for CSV rows whose header names table columns.
pub fn insert_statements(
    dialect: Dialect,
    table: &TableRef,
    structure: &TableStructure,
    rows: &[Vec<String>],
    empty_as_null: bool,
    batch: usize,
) -> Result<Vec<String>> {
    let Some((header, data)) = rows.split_first() else { return Ok(vec![]) };
    if let Some((i, r)) = data.iter().enumerate().find(|(_, r)| r.len() != header.len()) {
        bail!("CSV line {} has {} fields, expected {}", i + 2, r.len(), header.len());
    }
    let data: Vec<Vec<Value>> = data
        .iter()
        .map(|r| r.iter().map(|f| if f.is_empty() && empty_as_null { Value::Null } else { Value::Text(f.clone()) }).collect())
        .collect();
    insert_rows(dialect, table, structure, header, &data, batch)
}

/// INSERT statements for rows whose header names table columns.
pub fn insert_rows(dialect: Dialect, table: &TableRef, structure: &TableStructure, header: &[String], rows: &[Vec<Value>], batch: usize) -> Result<Vec<String>> {
    let mut columns: Vec<String> = vec![];
    for h in header {
        let h = h.trim();
        let Some(c) = structure.columns.iter().find(|c| c.name == h).or_else(|| structure.columns.iter().find(|c| c.name.eq_ignore_ascii_case(h))) else {
            bail!("\"{h}\" is in the file but is not a column of {}", table.qualified());
        };
        if columns.contains(&c.name) {
            bail!("the file has the column {} twice", c.name);
        }
        columns.push(c.name.clone());
    }
    let cols = columns.iter().map(|c| dialect.quote_ident(c)).collect::<Vec<_>>().join(", ");
    Ok(rows
        .chunks(batch.max(1))
        .map(|chunk| {
            let values = chunk.iter().map(|r| format!("({})", r.iter().map(|v| dialect.literal(v)).collect::<Vec<_>>().join(", "))).collect::<Vec<_>>().join(",\n");
            format!("INSERT INTO {} ({cols}) VALUES\n{values};", dialect.table(table))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DriverKind;
    use crate::schema::ColumnInfo;

    #[test]
    fn csv() {
        let rows = parse_csv("\u{feff}id,name\r\n1,\"Smith, \"\"Jo\"\"\"\n2,\"multi\nline\"\n3,\n", ',');
        assert_eq!(rows, vec![
            vec!["id", "name"],
            vec!["1", "Smith, \"Jo\""],
            vec!["2", "multi\nline"],
            vec!["3", ""],
        ]);
        assert_eq!(parse_csv("a;b\n1;2", ';'), vec![vec!["a", "b"], vec!["1", "2"]]);
    }

    #[test]
    fn json() {
        let (header, rows) = parse_json("[{\"id\": 1, \"name\": \"a\"}, {\"id\": 12345678901234567890, \"tags\": [1, \"x\"], \"name\": null, \"ok\": true}]").unwrap();
        assert_eq!(header.len(), 4);
        let at = |r: usize, c: &str| rows[r][header.iter().position(|h| h == c).unwrap()].clone();
        assert_eq!((at(0, "id"), at(0, "tags"), at(1, "name"), at(1, "ok")), (Value::Text("1".into()), Value::Null, Value::Null, Value::Bool(true)));
        assert_eq!(at(1, "tags"), Value::Text("[1,\"x\"]".into()));
        assert!(matches!(at(1, "id"), Value::Text(t) if t.starts_with("123456789012345678")));
        assert_eq!(parse_json("{\"a\": 1}\n{\"a\": 2}\n").unwrap().1.len(), 2);
        assert_eq!(parse_json("").unwrap().1.len(), 0);
        assert!(parse_json("[1, 2]").is_err() && parse_json("a,b\n1,2").is_err() && parse_json("[{\"a\": 1}").is_err());
    }

    #[test]
    fn inserts() {
        let s = TableStructure {
            table: TableRef::new(None, "t"),
            columns: vec![
                ColumnInfo { name: "id".into(), ..Default::default() },
                ColumnInfo { name: "Name".into(), ..Default::default() },
            ],
            indexes: vec![],
            foreign_keys: vec![],
        };
        let rows = parse_csv("ID,name\n1,a\n2,\n3,c", ',');
        let d = Dialect(DriverKind::Sqlite);
        let sql = insert_statements(d, &s.table, &s, &rows, true, 2).unwrap();
        assert_eq!(sql, vec![
            "INSERT INTO \"t\" (\"id\", \"Name\") VALUES\n('1', 'a'),\n('2', NULL);",
            "INSERT INTO \"t\" (\"id\", \"Name\") VALUES\n('3', 'c');",
        ]);
        assert!(insert_statements(d, &s.table, &s, &parse_csv("nope\n1", ','), true, 10).is_err());
        assert!(insert_statements(d, &s.table, &s, &parse_csv("id,name\n1", ','), true, 10).is_err());
        assert!(insert_statements(d, &s.table, &s, &parse_csv("id,ID\n1,2", ','), true, 10).is_err());
    }
}
