//! What the values of a column are: how many, how many different ones, the
//! least and the greatest, and the ones that come up most.

use std::collections::HashMap;

use anyhow::Result;

use crate::model::DriverKind;
use crate::query::{Filter, compare_values};
use crate::schema::{ColumnInfo, TableRef};
use crate::session::Session;
use crate::sql::Dialect;
use crate::types::{Generic, parse};
use crate::value::Value;

/// Values listed at most.
pub const TOP: usize = 12;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub rows: u64,
    pub nulls: u64,
    /// Empty texts, which are not NULL.
    pub empty: u64,
    pub distinct: u64,
    pub least: Option<Value>,
    pub greatest: Option<Value>,
    pub average: Option<f64>,
    /// The values that come up most, and how often each does.
    pub top: Vec<(Value, u64)>,
}

impl Summary {
    /// Whether every value is there once, as in a key.
    pub fn unique(&self) -> bool {
        self.rows > 1 && self.distinct == self.rows - self.nulls && self.distinct > 1
    }
}

/// A key that two equal values share.
fn same(v: &Value) -> String {
    format!("{}{}", if matches!(v, Value::Text(_)) { "t" } else { "" }, v.display())
}

/// The summary of values that are here.
pub fn of<'a>(values: impl Iterator<Item = &'a Value>) -> Summary {
    let mut s = Summary::default();
    let mut counts: HashMap<String, (&Value, u64, usize)> = HashMap::new();
    let (mut sum, mut numbers) = (0f64, 0u64);
    for (at, v) in values.enumerate() {
        s.rows += 1;
        if v.is_null() {
            s.nulls += 1;
            continue;
        }
        s.empty += matches!(v, Value::Text(t) if t.is_empty()) as u64;
        let number = match v {
            Value::Int(i) => Some(*i as f64),
            Value::Float(f) => Some(*f),
            // Decimals come as text, so that no digit is lost.
            Value::Text(t) => t.parse::<f64>().ok(),
            _ => None,
        };
        if let Some(n) = number.filter(|n| n.is_finite()) {
            (sum, numbers) = (sum + n, numbers + 1);
        }
        let less = |a: &Option<Value>, than| a.as_ref().is_none_or(|a| compare_values(v, a) == than);
        if less(&s.least, std::cmp::Ordering::Less) {
            s.least = Some(v.clone());
        }
        if less(&s.greatest, std::cmp::Ordering::Greater) {
            s.greatest = Some(v.clone());
        }
        counts.entry(same(v)).or_insert((v, 0, at)).1 += 1;
    }
    s.distinct = counts.len() as u64;
    s.average = (numbers > 0 && numbers == s.rows - s.nulls).then(|| sum / numbers as f64);
    let mut top: Vec<_> = counts.into_values().collect();
    top.sort_by_key(|(_, n, at)| (std::cmp::Reverse(*n), *at));
    s.top = top.into_iter().take(TOP).map(|(v, n, _)| (v.clone(), n)).collect();
    s
}

/// The two queries that sum up a column: its figures, and its most common values.
fn queries(d: Dialect, table: &TableRef, column: &ColumnInfo, filter: &str) -> (String, String) {
    let kind = d.0;
    let (t, c) = (d.table(table), d.quote_ident(&column.name));
    let generic = parse(kind, &column.data_type);
    let numeric = matches!(generic, Generic::Int { .. } | Generic::Decimal(_) | Generic::Float32 | Generic::Float64);
    let time = matches!(generic, Generic::Date | Generic::Time(_) | Generic::DateTime(_) | Generic::DateTimeTz(_));
    let text = matches!(generic, Generic::Char(_) | Generic::VarChar(_) | Generic::Text);
    // Types without an order or an equality of their own are taken as text.
    let v = match generic {
        _ if numeric || time || kind.base() == DriverKind::Sqlite => c.clone(),
        Generic::Bool | Generic::Uuid | Generic::Enum(_) => c.clone(),
        _ if text && kind.base() != DriverKind::SqlServer => c.clone(),
        _ => match kind.base() {
            DriverKind::SqlServer => format!("CAST({c} AS NVARCHAR(4000))"),
            DriverKind::MySql | DriverKind::MariaDb => format!("CAST({c} AS CHAR(4000))"),
            _ => format!("CAST({c} AS text)"),
        },
    };
    let count = if kind.base() == DriverKind::SqlServer { "COUNT_BIG" } else { "COUNT" };
    let ordered = numeric || time || text || kind.base() == DriverKind::Sqlite;
    let (least, greatest) = if ordered { (format!("MIN({v})"), format!("MAX({v})")) } else { ("NULL".into(), "NULL".into()) };
    let average = match kind.base() {
        _ if !numeric => "NULL".into(),
        DriverKind::SqlServer => format!("AVG(CAST({c} AS float))"),
        _ => format!("AVG({c})"),
    };
    let empty = if text { format!("{count}(CASE WHEN {v} = '' THEN 1 END)") } else { "0".into() };
    let figures = format!("SELECT {count}(*), {count}({c}), {empty}, {count}(DISTINCT {v}), {least}, {greatest}, {average} FROM {t}{filter}");
    let not_null = if filter.is_empty() { format!(" WHERE {c} IS NOT NULL") } else { format!("{filter} AND {c} IS NOT NULL") };
    let (first, last) = if kind.base() == DriverKind::SqlServer { (format!("TOP ({TOP}) "), String::new()) } else { (String::new(), format!(" LIMIT {TOP}")) };
    let top = format!("SELECT {first}{v}, {count}(*) FROM {t}{not_null} GROUP BY {v} ORDER BY {count}(*) DESC, {v}{last}");
    (figures, top)
}

impl Session {
    /// Sums up a column of a table, over all rows that the filters let through.
    pub async fn column_summary(&self, table: &TableRef, column: &ColumnInfo, filters: &[Filter]) -> Result<Summary> {
        let names = self.column_names(table, filters).await?;
        let d = self.dialect();
        let (figures, top) = queries(d, table, column, &d.where_clause(filters, &names));
        let r = self.stoppable(self.driver().execute(&figures)).await?;
        let row = r.rows.into_iter().next().unwrap_or_default();
        let number = |i: usize| row.get(i).and_then(|v| v.display().parse::<u64>().ok()).unwrap_or(0);
        let value = |i: usize| row.get(i).filter(|v| !v.is_null()).cloned();
        let mut s = Summary {
            rows: number(0),
            nulls: number(0) - number(1),
            empty: number(2),
            distinct: number(3),
            least: value(4),
            greatest: value(5),
            average: value(6).and_then(|v| v.display().parse().ok()),
            top: vec![],
        };
        // Where each value is there once, the first ones say nothing.
        if !s.unique() {
            let r = self.stoppable(self.driver().execute(&top)).await?;
            s.top = r.rows.into_iter().filter_map(|mut r| Some((r.pop()?.display().parse().ok()?, r.pop()?))).map(|(n, v)| (v, n)).collect();
        }
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_up_what_is_here() {
        let v = |t: &str| Value::Text(t.into());
        let s = of([v("b"), v("a"), Value::Null, v("b"), v(""), v("c")].iter());
        assert_eq!((s.rows, s.nulls, s.empty, s.distinct, s.average), (6, 1, 1, 4, None));
        assert_eq!(s.top[0], (v("b"), 2));
        assert_eq!(s.top[1], (v("a"), 1), "the first one seen comes first");
        assert_eq!((s.least.clone(), s.greatest.clone()), (Some(v("")), Some(v("c"))));
        assert!(!s.unique());
        let s = of([Value::Int(10), v("2.5"), Value::Int(-1)].iter());
        assert_eq!((s.least.clone(), s.greatest.clone(), s.unique()), (Some(Value::Int(-1)), Some(Value::Int(10)), true));
        assert!((s.average.unwrap() - 11.5 / 3.).abs() < 1e-9);
        assert_eq!(of([].iter()), Summary::default());
    }
}
