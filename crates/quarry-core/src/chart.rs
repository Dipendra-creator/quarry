//! Turns query results into chart data, and keeps the dashboards made of them.
//! What is drawn, and how, is the app's business.

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::query::QueryResult;
use crate::value::Value;

/// Lines a chart can hold before their colors stop telling them apart.
pub const MAX_SERIES: usize = 8;
const MAX_BARS: usize = 60;
const MAX_POINTS: usize = 2000;
const MAX_SLICES: usize = 7;
const OTHER: &str = "Other";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChartKind {
    #[default]
    Column,
    /// Lying bars, for long names.
    Bar,
    Line,
    Area,
    Pie,
    /// One big number.
    Number,
}

impl ChartKind {
    pub const ALL: [ChartKind; 6] = [ChartKind::Column, ChartKind::Bar, ChartKind::Line, ChartKind::Area, ChartKind::Pie, ChartKind::Number];

    pub fn label(self) -> &'static str {
        match self {
            ChartKind::Column => "Columns",
            ChartKind::Bar => "Bars",
            ChartKind::Line => "Lines",
            ChartKind::Area => "Areas",
            ChartKind::Pie => "Pie",
            ChartKind::Number => "Number",
        }
    }
}

/// What to do with several rows that share a label.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Combine {
    #[default]
    Sum,
    Average,
    Smallest,
    Largest,
    /// How many rows, whatever they hold.
    Count,
}

impl Combine {
    pub const ALL: [Combine; 5] = [Combine::Sum, Combine::Average, Combine::Smallest, Combine::Largest, Combine::Count];

    pub fn label(self) -> &'static str {
        match self {
            Combine::Sum => "Sum",
            Combine::Average => "Average",
            Combine::Smallest => "Smallest",
            Combine::Largest => "Largest",
            Combine::Count => "Count of rows",
        }
    }

    fn of(self, values: &[f64], rows: usize) -> Option<f64> {
        if self == Combine::Count {
            return Some(rows as f64);
        }
        if values.is_empty() {
            return None;
        }
        Some(match self {
            Combine::Sum => values.iter().sum(),
            Combine::Average => values.iter().sum::<f64>() / values.len() as f64,
            Combine::Smallest => values.iter().copied().fold(f64::INFINITY, f64::min),
            Combine::Largest => values.iter().copied().fold(f64::NEG_INFINITY, f64::max),
            Combine::Count => unreachable!(),
        })
    }

    /// Whether parts can be added up into an "Other".
    fn adds_up(self) -> bool {
        matches!(self, Combine::Sum | Combine::Count)
    }
}

/// How to draw a result. Columns go by name, so a query can gain others.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChartSpec {
    pub kind: ChartKind,
    /// The column that names the bars, points or slices.
    pub label: Option<String>,
    /// The columns of numbers.
    pub values: Vec<String>,
    /// A column whose values each become a series of their own.
    pub split: Option<String>,
    pub combine: Combine,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub name: String,
    /// One per label; `None` where the result has no number.
    pub values: Vec<Option<f64>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChartData {
    pub labels: Vec<String>,
    pub series: Vec<Series>,
    /// What the reader must know, such as rows that are not shown.
    pub notes: Vec<String>,
}

/// The number in a value. Decimals arrive as text, to keep every digit.
fn number(v: &Value) -> Option<f64> {
    match v {
        Value::Int(i) => Some(*i as f64),
        Value::Float(f) => Some(*f),
        Value::Text(t) => t.trim().parse().ok(),
        _ => None,
    }
    .filter(|n: &f64| n.is_finite())
}

/// `2026`, `2026-12`, `2026-12-26`, `2026-12-26 10:30:00`, not `2026` alone.
fn is_time(text: &str) -> bool {
    let b = text.as_bytes();
    let digits = |r: std::ops::Range<usize>| b.get(r).is_some_and(|s| s.iter().all(u8::is_ascii_digit));
    b.len() >= 7 && digits(0..4) && b[4] == b'-' && digits(5..7) && (b.len() == 7 || b[7] == b'-')
}

/// All values are numbers, and there is one.
fn is_numeric(result: &QueryResult, column: usize) -> bool {
    let mut seen = false;
    for v in result.rows.iter().map(|r| &r[column]).filter(|v| **v != Value::Null) {
        if number(v).is_none() {
            return false;
        }
        seen = true;
    }
    seen
}

fn is_temporal(result: &QueryResult, column: usize) -> bool {
    let mut values = result.rows.iter().map(|r| &r[column]).filter(|v| **v != Value::Null).peekable();
    values.peek().is_some() && values.all(|v| matches!(v, Value::Text(t) if is_time(t)))
}

/// Looks like a key, whose sum means nothing.
fn is_key(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n == "id" || n.ends_with("_id") || (name.ends_with("Id") && name.len() > 2)
}

/// The columns that hold numbers.
pub fn numeric_columns(result: &QueryResult) -> Vec<String> {
    (0..result.columns.len()).filter(|c| is_numeric(result, *c)).map(|c| result.columns[c].name.clone()).collect()
}

/// A first guess for a result, `None` when it has nothing to draw.
pub fn suggest(result: &QueryResult) -> Option<ChartSpec> {
    let n = result.columns.len();
    if n == 0 || result.rows.is_empty() {
        return None;
    }
    let name = |c: usize| result.columns[c].name.clone();
    let numeric: Vec<usize> = (0..n).filter(|c| is_numeric(result, *c)).collect();
    let time = (0..n).find(|c| is_temporal(result, *c));
    let text = (0..n).find(|c| !numeric.contains(c));
    if result.rows.len() == 1 && !numeric.is_empty() && text.is_none() {
        return Some(ChartSpec { kind: ChartKind::Number, values: numeric.iter().take(4).map(|c| name(*c)).collect(), ..Default::default() });
    }
    // A year or another number can be the label when nothing else is.
    let label = time.or(text).or(numeric.first().copied().filter(|_| numeric.len() > 1))?;
    let mut values: Vec<usize> = numeric.iter().copied().filter(|c| *c != label && !is_key(&name(*c))).collect();
    values.truncate(MAX_SERIES);
    // With no number to draw, how often each label comes up still says something.
    let combine = if values.is_empty() { Combine::Count } else { Combine::Sum };
    let distinct = |c: usize| result.rows.iter().map(|r| r[c].display()).collect::<std::collections::HashSet<_>>().len();
    let labels = distinct(label);
    // One number and a second text column with few values: a series for each.
    let split = (0..n)
        .find(|c| *c != label && !numeric.contains(c) && values.len() <= 1 && labels < result.rows.len() && (2..=MAX_SERIES).contains(&distinct(*c)))
        .map(name);
    let long = result.rows.iter().any(|r| r[label].display().chars().count() > 14);
    let kind = match () {
        _ if time == Some(label) && labels > 2 => ChartKind::Line,
        _ if long || labels > 16 => ChartKind::Bar,
        _ => ChartKind::Column,
    };
    Some(ChartSpec { kind, label: Some(name(label)), values: values.into_iter().map(name).collect(), split, combine })
}

/// The rows as the chart shows them: grouped by label, in the result's order,
/// or by time for lines and areas.
pub fn build(result: &QueryResult, spec: &ChartSpec) -> Result<ChartData> {
    let find = |name: &String| match result.column_index(name) {
        Some(i) => Ok(i),
        None => bail!("The result has no column \"{name}\" any more."),
    };
    let values = spec.values.iter().map(find).collect::<Result<Vec<_>>>()?;
    let mut notes = Vec::new();
    if values.is_empty() && spec.combine != Combine::Count {
        bail!("Choose a column of numbers.");
    }
    if spec.kind == ChartKind::Number {
        let series = match values.is_empty() {
            true => vec![Series { name: "rows".into(), values: vec![Some(result.rows.len() as f64)] }],
            false => values
                .iter()
                .map(|c| {
                    let all: Vec<f64> = result.rows.iter().filter_map(|r| number(&r[*c])).collect();
                    Series { name: result.columns[*c].name.clone(), values: vec![spec.combine.of(&all, result.rows.len())] }
                })
                .collect(),
        };
        if result.rows.len() > 1 {
            notes.push(format!("{} of {} rows.", spec.combine.label().replace(" of rows", ""), result.rows.len()));
        }
        return Ok(ChartData { labels: vec![String::new()], series, notes });
    }
    let Some(label_name) = &spec.label else { bail!("Choose the column that names the bars or points.") };
    let label = find(label_name)?;
    let split = spec.split.as_ref().map(find).transpose()?;

    let text = |v: &Value| if *v == Value::Null { "NULL".to_string() } else { v.display() };
    let mut labels: Vec<String> = Vec::new();
    let mut label_at: HashMap<String, usize> = HashMap::new();
    let mut names: Vec<String> = match split {
        Some(_) => vec![],
        None if values.is_empty() => vec!["rows".into()],
        None => values.iter().map(|c| result.columns[*c].name.clone()).collect(),
    };
    let mut name_at: HashMap<String, usize> = names.iter().cloned().enumerate().map(|(i, n)| (n, i)).collect();
    // (series, label) → its numbers, and how many rows.
    let mut cells: HashMap<(usize, usize), (Vec<f64>, usize)> = HashMap::new();
    let mut not_numbers = 0;
    for row in &result.rows {
        let l = text(&row[label]);
        let l = *label_at.entry(l.clone()).or_insert_with(|| {
            labels.push(l);
            labels.len() - 1
        });
        let columns: &[usize] = if values.is_empty() { &[usize::MAX] } else { &values };
        for (i, c) in columns.iter().enumerate() {
            let series = match split {
                None => i,
                Some(s) => {
                    let mut n = text(&row[s]);
                    if values.len() > 1 {
                        n = format!("{n}, {}", result.columns[*c].name);
                    }
                    *name_at.entry(n.clone()).or_insert_with(|| {
                        names.push(n);
                        names.len() - 1
                    })
                }
            };
            let cell = cells.entry((series, l)).or_default();
            cell.1 += 1;
            if let Some(v) = row.get(*c) {
                match number(v) {
                    Some(n) => cell.0.push(n),
                    None if *v != Value::Null => not_numbers += 1,
                    None => {}
                }
            }
        }
    }
    if not_numbers > 0 && spec.combine != Combine::Count {
        notes.push(format!("{not_numbers} values are not numbers and are left out."));
    }
    let shared = cells.values().any(|(_, rows)| *rows > 1);
    if shared && spec.combine != Combine::Count {
        notes.push(format!("{} where rows share a label.", spec.combine.label()));
    }
    let mut series: Vec<Series> = names
        .into_iter()
        .enumerate()
        .map(|(s, name)| Series { name, values: (0..labels.len()).map(|l| cells.get(&(s, l)).and_then(|(v, rows)| spec.combine.of(v, *rows))).collect() })
        .collect();

    if matches!(spec.kind, ChartKind::Line | ChartKind::Area) && labels.iter().all(|l| is_time(l) || l == "NULL") {
        let mut order: Vec<usize> = (0..labels.len()).filter(|i| labels[*i] != "NULL").collect();
        order.sort_by(|a, b| labels[*a].cmp(&labels[*b]));
        keep(&mut labels, &mut series, &order);
    }
    if spec.kind == ChartKind::Pie {
        pie(&mut labels, &mut series, &mut notes, spec.combine)?;
    }
    if series.len() > MAX_SERIES {
        fold_series(&mut series, &mut notes, spec.combine);
    }
    let most = if matches!(spec.kind, ChartKind::Line | ChartKind::Area) { MAX_POINTS } else { MAX_BARS };
    if labels.len() > most {
        notes.push(format!("The first {most} of {} labels.", labels.len()));
        keep(&mut labels, &mut series, &(0..most).collect::<Vec<_>>());
    }
    Ok(ChartData { labels, series, notes })
}

/// Keeps only the labels at `order`, in that order.
fn keep(labels: &mut Vec<String>, series: &mut [Series], order: &[usize]) {
    *labels = order.iter().map(|i| labels[*i].clone()).collect();
    for s in series {
        s.values = order.iter().map(|i| s.values[*i]).collect();
    }
}

/// Largest first, with the small ones together.
fn pie(labels: &mut Vec<String>, series: &mut Vec<Series>, notes: &mut Vec<String>, combine: Combine) -> Result<()> {
    if series.len() > 1 {
        notes.push(format!("A pie shows one column: {}.", series[0].name));
        series.truncate(1);
    }
    let Some(s) = series.first() else { bail!("There is nothing to draw.") };
    if s.values.iter().flatten().any(|v| *v < 0.) {
        bail!("A pie cannot show negative numbers. Use columns or bars.");
    }
    let mut order: Vec<usize> = (0..labels.len()).filter(|i| s.values[*i].is_some_and(|v| v > 0.)).collect();
    if order.is_empty() {
        bail!("Every number is zero, so there are no slices.");
    }
    order.sort_by(|a, b| s.values[*b].partial_cmp(&s.values[*a]).unwrap_or(std::cmp::Ordering::Equal));
    let rest: Vec<usize> = if order.len() > MAX_SLICES + 1 { order.split_off(MAX_SLICES) } else { vec![] };
    let other: f64 = rest.iter().filter_map(|i| s.values[*i]).sum();
    keep(labels, series, &order);
    if !rest.is_empty() {
        if combine.adds_up() {
            labels.push(OTHER.into());
            series[0].values.push(Some(other));
            notes.push(format!("{OTHER} is the {} smallest together.", rest.len()));
        } else {
            notes.push(format!("The {} smallest are left out.", rest.len()));
        }
    }
    Ok(())
}

/// Keeps the biggest series, and the rest together.
fn fold_series(series: &mut Vec<Series>, notes: &mut Vec<String>, combine: Combine) {
    let room = if combine.adds_up() { MAX_SERIES - 1 } else { MAX_SERIES };
    let weight = |s: &Series| s.values.iter().flatten().map(|v| v.abs()).sum::<f64>();
    let mut order: Vec<usize> = (0..series.len()).collect();
    order.sort_by(|a, b| weight(&series[*b]).total_cmp(&weight(&series[*a])));
    let (mut big, small) = (order[..room].to_vec(), order[room..].to_vec());
    // The result's order, so that a series keeps its place.
    big.sort_unstable();
    let mut out: Vec<Series> = big.iter().map(|i| series[*i].clone()).collect();
    if combine.adds_up() {
        let n = series[0].values.len();
        let values = (0..n)
            .map(|l| {
                let part: Vec<f64> = small.iter().filter_map(|i| series[*i].values[l]).collect();
                (!part.is_empty()).then(|| part.iter().sum())
            })
            .collect();
        out.push(Series { name: OTHER.into(), values });
        notes.push(format!("{OTHER} is {} smaller series together.", small.len()));
    } else {
        notes.push(format!("The {room} largest of {} series.", series.len()));
    }
    *series = out;
}

/// 1,284 · 12.9K · 4.2M, for axes and big numbers.
pub fn compact(n: f64) -> String {
    let a = n.abs();
    let (v, unit) = match a {
        a if a >= 999_950_000_000. => (n / 1e12, "T"),
        a if a >= 999_950_000. => (n / 1e9, "B"),
        a if a >= 999_950. => (n / 1e6, "M"),
        a if a >= 10_000. => (n / 1e3, "K"),
        _ => return full(n),
    };
    let s = format!("{v:.1}");
    format!("{}{unit}", s.strip_suffix(".0").unwrap_or(&s))
}

/// "1 row", "1,200 rows".
pub fn count(n: u64, one: &str) -> String {
    format!("{} {one}{}", full(n as f64), if n == 1 { "" } else { "s" })
}

/// Every digit that means something: 1,234,567.89
pub fn full(n: f64) -> String {
    let a = n.abs();
    if a != 0. && !(1e-4..1e15).contains(&a) {
        return format!("{n:e}");
    }
    let places = if a >= 1000. { 2 } else { 4 };
    let s = format!("{a:.places$}");
    let (whole, part) = s.split_once('.').unwrap_or((&s, ""));
    let mut out = String::new();
    for (i, c) in whole.chars().enumerate() {
        if i > 0 && (whole.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    let part = part.trim_end_matches('0');
    if !part.is_empty() {
        out = format!("{out}.{part}");
    }
    if n < 0. && out.chars().any(|c| c.is_ascii_digit() && c != '0') { format!("-{out}") } else { out }
}

/// Round numbers from below the smallest to above the largest, zero included.
pub fn ticks(min: f64, max: f64) -> Vec<f64> {
    let (lo, hi) = (min.min(0.), max.max(0.));
    let span = if hi > lo { hi - lo } else { 1. };
    let raw = span / 4.;
    let base = 10f64.powf(raw.log10().floor());
    let step = [1., 2., 2.5, 5., 10.].into_iter().map(|m| m * base).find(|s| *s >= raw * 0.999).unwrap_or(raw);
    let (first, last) = ((lo / step).floor() as i64, ((if hi > lo { hi } else { lo + 1. }) / step).ceil() as i64);
    (first..=last).map(|i| i as f64 * step).collect()
}

// ---------------------------------------------------------------------------

/// One query and its chart on a dashboard.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tile {
    pub id: String,
    pub title: String,
    pub connection_id: String,
    pub database: String,
    pub schema: Option<String>,
    pub sql: String,
    pub spec: ChartSpec,
    /// Takes the whole width.
    pub wide: bool,
}

impl Default for Tile {
    fn default() -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            title: String::new(),
            connection_id: String::new(),
            database: String::new(),
            schema: None,
            sql: String::new(),
            spec: ChartSpec::default(),
            wide: false,
        }
    }
}

impl Tile {
    /// Whether its query may run by itself: one statement that only reads.
    pub fn check(kind: crate::DriverKind, sql: &str) -> Result<()> {
        let statements = crate::sql::split_for(kind, sql);
        match statements.as_slice() {
            [one] if crate::sql::is_read_only_for(kind, &one.text) => Ok(()),
            [_] => bail!("Only a query that just reads can be on a dashboard, because it runs by itself."),
            [] => bail!("There is no query."),
            _ => bail!("A chart on a dashboard holds one statement."),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Dashboard {
    pub id: String,
    pub name: String,
    pub tiles: Vec<Tile>,
    /// Minutes between refreshes while it is open; 0 = only when asked.
    pub refresh_minutes: u32,
}

impl Default for Dashboard {
    fn default() -> Self {
        Self { id: uuid::Uuid::new_v4().to_string(), name: "Dashboard".into(), tiles: vec![], refresh_minutes: 0 }
    }
}

/// `dashboards.json` in Quarry's folder. It holds queries, never their results.
#[derive(Clone, Debug, Default)]
pub struct Dashboards {
    pub list: Vec<Dashboard>,
    path: PathBuf,
}

impl Dashboards {
    pub fn load() -> Result<Self> {
        Self::load_from(crate::store::config_dir().join("dashboards.json"))
    }

    pub fn load_from(path: PathBuf) -> Result<Self> {
        Ok(Self { list: crate::store::read_json(&path)?, path })
    }

    pub fn save(&self) -> Result<()> {
        crate::store::write_json(&self.path, &self.list)
    }

    pub fn find(&mut self, id: &str) -> Option<&mut Dashboard> {
        self.list.iter_mut().find(|d| d.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::ResultColumn;

    fn result(columns: &[&str], rows: Vec<Vec<Value>>) -> QueryResult {
        QueryResult { columns: columns.iter().map(|c| ResultColumn { name: c.to_string(), ..Default::default() }).collect(), rows, ..Default::default() }
    }

    fn t(s: &str) -> Value {
        Value::Text(s.into())
    }

    #[test]
    fn suggests_by_what_the_columns_hold() {
        let one = result(&["orders", "revenue"], vec![vec![Value::Int(3), t("12.50")]]);
        let s = suggest(&one).unwrap();
        assert_eq!((s.kind, s.values.len()), (ChartKind::Number, 2));

        let by_day = result(&["day", "customer_id", "total"], vec![
            vec![t("2026-01-03"), Value::Int(9), t("5.5")],
            vec![t("2026-01-02"), Value::Int(8), t("1.5")],
            vec![t("2026-01-01"), Value::Int(7), Value::Null],
        ]);
        let s = suggest(&by_day).unwrap();
        assert_eq!((s.kind, s.label.as_deref(), s.values.clone()), (ChartKind::Line, Some("day"), vec!["total".to_string()]));
        let d = build(&by_day, &s).unwrap();
        assert_eq!(d.labels, ["2026-01-01", "2026-01-02", "2026-01-03"], "a line runs forward in time");
        assert_eq!(d.series[0].values, [None, Some(1.5), Some(5.5)], "no number is a gap, not a zero");

        let split = result(&["month", "status", "n"], vec![
            vec![t("2026-01"), t("paid"), Value::Int(3)],
            vec![t("2026-01"), t("open"), Value::Int(1)],
            vec![t("2026-02"), t("paid"), Value::Int(4)],
        ]);
        let s = suggest(&split).unwrap();
        assert_eq!(s.split.as_deref(), Some("status"));
        let d = build(&split, &s).unwrap();
        assert_eq!(d.series, [
            Series { name: "paid".into(), values: vec![Some(3.), Some(4.)] },
            Series { name: "open".into(), values: vec![Some(1.), None] },
        ]);

        // Nothing but text: how often each comes up.
        let words = result(&["city"], vec![vec![t("Pune")], vec![t("Agra")], vec![t("Pune")]]);
        let d = build(&words, &suggest(&words).unwrap()).unwrap();
        assert_eq!((d.labels, d.series[0].values.clone()), (vec!["Pune".to_string(), "Agra".into()], vec![Some(2.), Some(1.)]));

        assert_eq!(suggest(&result(&["a"], vec![])), None);
    }

    #[test]
    fn rows_that_share_a_label_are_combined_and_said_so() {
        let r = result(&["city", "n"], vec![vec![t("Pune"), Value::Int(1)], vec![t("Pune"), Value::Int(5)], vec![Value::Null, Value::Int(2)]]);
        let spec = |combine| ChartSpec { label: Some("city".into()), values: vec!["n".into()], combine, ..Default::default() };
        for (combine, first) in [(Combine::Sum, 6.), (Combine::Average, 3.), (Combine::Smallest, 1.), (Combine::Largest, 5.), (Combine::Count, 2.)] {
            let d = build(&r, &spec(combine)).unwrap();
            assert_eq!(d.labels, ["Pune", "NULL"]);
            assert_eq!(d.series[0].values[0], Some(first), "{combine:?}");
            assert_eq!(d.notes.len(), (combine != Combine::Count) as usize);
        }
        let gone = ChartSpec { values: vec!["m".into()], ..spec(Combine::Sum) };
        assert!(build(&r, &gone).unwrap_err().to_string().contains("\"m\""));
    }

    #[test]
    fn too_much_is_folded_and_nothing_is_lost_silently() {
        let r = result(&["k", "n"], (0..100).map(|i| vec![t(&format!("k{i}")), Value::Int(i)]).collect());
        let spec = |kind, combine| ChartSpec { kind, label: Some("k".into()), values: vec!["n".into()], combine, split: None };
        let d = build(&r, &spec(ChartKind::Pie, Combine::Sum)).unwrap();
        assert_eq!(d.labels.len(), 8);
        assert_eq!((d.labels[0].as_str(), d.labels[7].as_str()), ("k99", "Other"));
        assert_eq!(d.series[0].values.iter().flatten().sum::<f64>(), 4950., "the slices still add up");
        let d = build(&r, &spec(ChartKind::Column, Combine::Sum)).unwrap();
        assert_eq!((d.labels.len(), d.notes.len()), (MAX_BARS, 1));

        let split = ChartSpec { split: Some("k".into()), label: Some("n".into()), ..spec(ChartKind::Column, Combine::Sum) };
        let d = build(&result(&["k", "n"], (0..20).map(|i| vec![t(&format!("k{i}")), Value::Int(i)]).collect()), &split).unwrap();
        assert_eq!((d.series.len(), d.series[7].name.as_str()), (8, "Other"));
        assert_eq!(d.series.iter().flat_map(|s| s.values.iter().flatten()).sum::<f64>(), 190.);

        let negative = result(&["k", "n"], vec![vec![t("a"), Value::Int(-1)]]);
        assert!(build(&negative, &spec(ChartKind::Pie, Combine::Sum)).is_err());
    }

    #[test]
    fn numbers_read_well() {
        assert_eq!(["0", "1,284", "9,999.5", "12.9K", "1M", "4.2M", "-3B"].to_vec(), [0., 1284., 9999.5, 12_900., 999_990., 4_200_000., -3e9].map(compact).to_vec());
        assert_eq!(["1,234,567.89", "0.1", "-5", "0.3333", "0"].to_vec(), [1234567.891, 0.1, -5., 1. / 3., -0.0].map(full).to_vec());
        assert_eq!(ticks(0., 97.), [0., 25., 50., 75., 100.]);
        assert_eq!(ticks(3., 8.), [0., 2., 4., 6., 8.]);
        let t = ticks(-40., 100.);
        assert!(t[0] <= -40. && *t.last().unwrap() >= 100. && t.contains(&0.));
        assert_eq!(ticks(0., 0.).first(), Some(&0.));
    }

    #[test]
    fn only_reading_queries_go_on_a_dashboard() {
        use crate::DriverKind::Postgres;
        assert!(Tile::check(Postgres, "select 1;").is_ok());
        assert!(Tile::check(Postgres, "with x as (delete from t returning *) select * from x").is_err());
        assert!(Tile::check(Postgres, "select 1; drop table t").is_err());
        assert!(Tile::check(Postgres, "").is_err());
    }

    #[test]
    fn dashboards_are_saved_without_results() {
        let path = std::env::temp_dir().join(format!("quarry-dash-{}.json", uuid::Uuid::new_v4()));
        let mut d = Dashboards::load_from(path.clone()).unwrap();
        d.list.push(Dashboard { tiles: vec![Tile { sql: "select 1".into(), ..Default::default() }], ..Default::default() });
        d.save().unwrap();
        assert_eq!(Dashboards::load_from(path.clone()).unwrap().list, d.list);
        let _ = std::fs::remove_file(path);
    }
}
