//! Fills a table with made-up rows, to try something out with. Foreign keys
//! point to rows that are there, unique columns stay unique, and columns that
//! have rows already get values like those.

use std::collections::HashSet;

use anyhow::{Result, bail};
use chrono::{Duration, NaiveDateTime};

use crate::model::DriverKind;
use crate::newtable::Sheet;
use crate::query::{BrowseRequest, Sort};
use crate::schema::{ColumnInfo, TableRef};
use crate::session::Session;
use crate::testcopy::{Mask, Masker, WORDS, by_name, words};
use crate::types::{Generic, parse};
use crate::value::Value;

pub const MOST: usize = 100_000;
/// Existing rows that are looked at.
const SAMPLE: u32 = 1000;
/// Rows whose unique values are read, so that none comes twice.
const KNOWN: usize = 200_000;

/// What a column gets.
#[derive(Clone, Debug)]
enum How {
    /// Not written: the server fills it.
    Server,
    Null,
    /// One of these.
    Of(Vec<Value>),
    /// Column `1` of a row that key `0` can point to.
    Key(usize, usize),
    /// Counts up from here.
    Next(i64),
    /// Whole numbers.
    Int(i64, i64),
    /// Numbers with that many digits after the point.
    Number(f64, f64, usize),
    Person(Mask),
    /// Words, about so many, that fit so many letters.
    Words(usize, usize, usize),
    Moment { from: NaiveDateTime, to: NaiveDateTime, shape: Shape },
    Uuid,
    Json,
    Url,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    Date,
    Time,
    Moment,
    /// Seconds since 1970.
    Unix,
}

#[derive(Clone, Debug)]
pub struct Column {
    pub name: String,
    /// What it gets, in words.
    pub about: String,
    how: How,
    nullable: bool,
    generic: Generic,
    unique: bool,
}

pub struct Filler {
    pub table: TableRef,
    pub columns: Vec<Column>,
    /// The rows that each foreign key can point to.
    keys: Vec<Vec<Vec<Value>>>,
    /// Columns that are unique together, with what is there already.
    unique: Vec<(Vec<usize>, HashSet<String>)>,
    random: Random,
    masker: Masker,
}

/// SplitMix64. Good enough for values that only have to look varied.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }

    fn int(&mut self, from: i64, to: i64) -> i64 {
        let n = (to.max(from) as i128 - from as i128 + 1) as u128;
        (from as i128 + (self.next() as u128 % n) as i128) as i64
    }

    fn part(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// What a CHECK allows one column to be, as far as it is plain to see.
#[derive(Debug, Default, PartialEq)]
struct Allowed {
    list: Vec<String>,
    least: Option<f64>,
    most: Option<f64>,
}

/// The insides of every `CHECK (…)` in a text.
fn checks(sql: &str) -> Vec<String> {
    let lower = sql.to_ascii_lowercase();
    let (mut out, mut at) = (vec![], 0);
    while let Some(i) = lower[at..].find("check").map(|i| i + at) {
        at = i + 5;
        let rest = &sql[at..];
        let Some(start) = rest.find(|c: char| !c.is_whitespace()).filter(|s| rest[*s..].starts_with('(')) else { continue };
        let (mut depth, mut quoted) = (0, false);
        for (j, c) in rest[start..].char_indices() {
            match c {
                '\'' => quoted = !quoted,
                '(' if !quoted => depth += 1,
                ')' if !quoted => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                out.push(rest[start + 1..start + j].to_string());
                break;
            }
        }
    }
    out
}

/// Reads `status IN ('a', 'b')`, `rating BETWEEN 1 AND 5` and `amount > 0`, in
/// the ways that the engines write them. Nothing for anything else.
fn allowed(check: &str, column: &str, all: &[String]) -> Option<Allowed> {
    // MySQL writes _utf8mb4\'a\'.
    let check = check.replace("\\'", "'").replace("_utf8mb4'", "'");
    let mut literals = vec![];
    let mut bare = String::new();
    for (i, part) in check.split('\'').enumerate() {
        if i % 2 == 1 {
            literals.push(part.to_string());
        } else {
            bare.push_str(part);
        }
        bare.push(' ');
    }
    // PostgreSQL adds casts.
    let bare = bare.replace("::character varying", " ").replace("::", " cast_");
    let clean: String = bare.chars().map(|c| if matches!(c, '(' | ')' | '[' | ']' | '`' | '"' | ',') { ' ' } else { c }).collect();
    let clean = ["<=", ">=", "<>", "!="].iter().fold(clean, |s, op| s.replace(op, &format!(" {} ", op.replace('=', "~"))));
    let clean = clean.replace('=', " = ").replace('>', " > ").replace('<', " < ").replace("> ~", ">=").replace("<  ~", "<=").replace("< ~", "<=").replace(">  ~", ">=");
    let tokens: Vec<String> = clean.split_whitespace().filter(|t| !t.starts_with("cast_")).map(str::to_lowercase).collect();
    let is = |t: &str, name: &str| t.eq_ignore_ascii_case(name);
    if !tokens.iter().any(|t| is(t, column)) || tokens.iter().any(|t| all.iter().any(|n| !n.eq_ignore_ascii_case(column) && is(t, n))) {
        return None;
    }
    let plain = ["and", "or", "in", "any", "array", "between", "=", "<", ">", "<=", ">=", "is", "null"];
    if tokens.iter().any(|t| !is(t, column) && !plain.contains(&t.as_str()) && t.parse::<f64>().is_err()) {
        return None;
    }
    let has = |w: &str| tokens.iter().any(|t| t == w);
    if !literals.is_empty() {
        return (!has("<") && !has(">") && !has("<=") && !has(">=") && !has("and")).then(|| Allowed { list: literals, ..Default::default() });
    }
    let number = |i: usize| tokens.get(i).and_then(|t| t.parse::<f64>().ok());
    let mut out = Allowed::default();
    if has("or") || has("in") || has("any") || has("=") {
        out.list = tokens.iter().filter(|t| t.parse::<f64>().is_ok()).cloned().collect();
        return (!["<", ">", "<=", ">=", "and"].iter().any(|w| has(w)) && !out.list.is_empty()).then_some(out);
    }
    for (i, t) in tokens.iter().enumerate() {
        match t.as_str() {
            "between" => (out.least, out.most) = (number(i + 1), number(i + 3)),
            ">=" | ">" => out.least = number(i + 1).map(|n| if t == ">" { n + 1. } else { n }),
            "<=" | "<" => out.most = number(i + 1).map(|n| if t == "<" { n - 1. } else { n }),
            _ => {}
        }
    }
    (out.least.is_some() || out.most.is_some()).then_some(out)
}

fn moment(s: &str) -> Option<NaiveDateTime> {
    let s = s.trim().replace('T', " ");
    let day = chrono::NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok()?;
    let time = s.get(11..19).and_then(|t| chrono::NaiveTime::parse_from_str(t, "%H:%M:%S").ok()).unwrap_or_default();
    Some(day.and_time(time))
}

fn number(v: &Value) -> Option<f64> {
    v.display().parse().ok().filter(|n: &f64| n.is_finite())
}

/// The largest whole number that a type holds.
fn largest(bits: u8, unsigned: bool) -> i64 {
    let bits = u32::from(bits.clamp(8, 64));
    if unsigned && bits < 64 { (1i64 << bits) - 1 } else { ((1u64 << (bits - 1)) - 1) as i64 }
}

struct Look<'a> {
    table: &'a str,
    info: &'a ColumnInfo,
    generic: &'a Generic,
    unique: bool,
    /// Values of the rows there are, without NULL.
    there: Vec<Value>,
    allowed: Allowed,
    now: NaiveDateTime,
}

/// What a column gets, apart from keys and what the server fills.
fn choose(l: &Look) -> Option<(How, String)> {
    let w = words(&l.info.name);
    let has = |list: &[&str]| w.iter().any(|x| list.contains(&x.as_str()));
    let last = |list: &[&str]| w.last().is_some_and(|x| list.contains(&x.as_str()));
    let numeric = matches!(l.generic, Generic::Int { .. } | Generic::Decimal(_) | Generic::Float32 | Generic::Float64);
    let quoted = |list: &[String]| list.iter().take(4).cloned().collect::<Vec<_>>().join(", ") + if list.len() > 4 { ", ..." } else { "" };
    if !l.allowed.list.is_empty() {
        let list = l.allowed.list.iter().map(|s| Value::Text(s.clone())).collect();
        return Some((How::Of(list), format!("one of {}", quoted(&l.allowed.list))));
    }
    match l.generic {
        Generic::Bool => return Some((How::Of(vec![Value::Bool(true), Value::Bool(false)]), "true or false".into())),
        Generic::Enum(labels) if !labels.is_empty() => return Some((How::Of(labels.iter().map(|x| Value::Text(x.clone())).collect()), format!("one of {}", quoted(labels)))),
        Generic::Uuid => return Some((How::Uuid, "a new UUID".into())),
        Generic::Json => return Some((How::Json, "a small JSON object".into())),
        Generic::Bytes(_) | Generic::Other(_) => return None,
        _ => {}
    }
    let personal = by_name(l.table, &l.info.name).filter(|m| *m != Mask::BirthDate);
    if let Some(m) = personal.filter(|_| matches!(l.generic, Generic::Char(_) | Generic::VarChar(_) | Generic::Text) || numeric) {
        let about = if m == Mask::Secret { "the word \"masked\"".into() } else { m.label().to_lowercase() };
        // One word for all cannot be unique.
        let m = if m == Mask::Secret && l.unique { Mask::Username } else { m };
        return Some((How::Person(m), about));
    }
    // The few values that a column keeps to, like a status.
    let mut different: Vec<String> = l.there.iter().map(Value::display).collect();
    different.sort();
    different.dedup();
    if !l.unique && l.there.len() >= 4 && different.len() <= 20 && different.len() * 2 <= l.there.len() {
        let mut seen = HashSet::new();
        let list = l.there.iter().filter(|v| seen.insert(v.display())).cloned().collect();
        return Some((How::Of(list), format!("one of those there: {}", quoted(&different))));
    }
    let year = |n: i64| l.now - Duration::days(365 * n);
    let shape = match l.generic {
        Generic::Date => Some(Shape::Date),
        Generic::Time(_) => Some(Shape::Time),
        Generic::DateTime(_) | Generic::DateTimeTz(_) => Some(Shape::Moment),
        // SQLite keeps a moment as text or as a number.
        Generic::Text | Generic::VarChar(_) | Generic::Other(_) if l.there.is_empty() && last(&["at", "date", "time", "timestamp", "datetime"]) => Some(if last(&["date"]) { Shape::Date } else { Shape::Moment }),
        Generic::Text | Generic::VarChar(_) if !l.there.is_empty() && l.there.iter().all(|v| moment(&v.display()).is_some()) => Some(if l.there.iter().all(|v| v.display().trim().len() == 10) { Shape::Date } else { Shape::Moment }),
        Generic::Int { bits: 64 | 32, .. } if l.there.is_empty() && last(&["at", "timestamp"]) => Some(Shape::Unix),
        _ => None,
    };
    if let Some(shape) = shape {
        let seen: Vec<NaiveDateTime> = l.there.iter().filter_map(|v| moment(&v.display())).collect();
        let (from, to, about) = match (seen.iter().min(), seen.iter().max()) {
            (Some(a), Some(b)) if a < b => (*a, *b, format!("between {} and {}", a.format("%Y-%m-%d"), b.format("%Y-%m-%d"))),
            _ if has(&["birth", "birthday", "birthdate", "born", "dob"]) => (year(75), year(18), "a birthday".into()),
            _ if has(&["due", "expires", "expiry", "expire", "until", "deadline", "scheduled"]) => (l.now, l.now + Duration::days(180), "in the next half year".into()),
            _ => (year(1), l.now, "in the last year".into()),
        };
        let about = if shape == Shape::Time { "a time of day".into() } else { about };
        return Some((How::Moment { from, to, shape }, about));
    }
    if numeric {
        let digits = match l.generic {
            Generic::Int { .. } => 0,
            Generic::Decimal(Some((_, s))) => *s as usize,
            _ => 2,
        };
        let cap = match l.generic {
            Generic::Int { bits, unsigned } => largest(*bits, *unsigned) as f64,
            Generic::Decimal(Some((p, s))) => 10f64.powi(p.saturating_sub(*s).min(15) as i32) - 1.,
            _ => 1e9,
        };
        let seen: Vec<f64> = l.there.iter().filter_map(number).collect();
        let most_there = seen.iter().copied().fold(f64::MIN, f64::max);
        if l.unique && digits == 0 {
            let from = if seen.is_empty() { l.allowed.least.unwrap_or(1.) as i64 } else { (most_there as i64).saturating_add(1) };
            return Some((How::Next(from), format!("counts up from {from}")));
        }
        let least_there = seen.iter().copied().fold(f64::MAX, f64::min);
        let (a, b) = if !seen.is_empty() && least_there < most_there {
            (least_there, most_there)
        } else if has(&["price", "amount", "total", "cost", "salary", "balance", "fee", "tax", "subtotal", "revenue"]) {
            (1., 1000.)
        } else if has(&["quantity", "qty", "count"]) {
            (1., 10.)
        } else if has(&["rating", "stars", "score"]) {
            (1., 5.)
        } else if has(&["percent", "percentage", "discount", "progress"]) {
            (0., 100.)
        } else if has(&["age"]) {
            (18., 80.)
        } else if has(&["year"]) {
            (2000., l.now.format("%Y").to_string().parse().unwrap_or(2026.))
        } else if has(&["latitude", "lat"]) {
            (-60., 70.)
        } else if has(&["longitude", "lng", "lon"]) {
            (-180., 180.)
        } else {
            (1., 1000.)
        };
        let least = l.allowed.least.unwrap_or(a).max(-cap);
        let most = l.allowed.most.unwrap_or(b.max(least)).min(cap);
        let least = least.max(a).min(most);
        let about = format!("between {} and {}", crate::chart::full(least), crate::chart::full(most));
        let how = if digits == 0 { How::Int(least as i64, most as i64) } else { How::Number(least, most, digits) };
        return Some((how, about));
    }
    let max = match l.generic {
        Generic::Char(n) | Generic::VarChar(n) => (*n as usize).max(1),
        _ => usize::MAX,
    };
    if last(&["url", "link", "website", "homepage"]) && max >= 40 {
        return Some((How::Url, "a web address at example.com".into()));
    }
    if last(&["uuid", "guid"]) && max >= 36 {
        return Some((How::Uuid, "a new UUID".into()));
    }
    let long = has(&["description", "comment", "comments", "note", "notes", "body", "content", "message", "bio", "text", "summary"]);
    let (a, b) = if long { (6, 14) } else { (1, 3) };
    Some((How::Words(a, b, max), if long { "a few words".into() } else { "a word or three".into() }))
}

impl Column {
    /// Whether the server fills it.
    pub fn is_left_out(&self) -> bool {
        matches!(self.how, How::Server)
    }
}

impl Filler {
    fn value(&mut self, i: usize, row: &[Value], picks: &[usize], n: usize) -> Value {
        let c = &self.columns[i];
        let random = &mut self.random;
        // Some rows without a value, as in a real table.
        if c.nullable && !c.unique && !matches!(c.how, How::Key(..) | How::Null) && random.below(12) == 0 {
            return Value::Null;
        }
        let word = |r: &mut Random| WORDS[r.below(WORDS.len())];
        match &c.how {
            How::Server | How::Null => Value::Null,
            How::Of(list) => list[random.below(list.len())].clone(),
            How::Key(k, at) => self.keys[*k].get(picks[*k]).map_or(Value::Null, |r| r[*at].clone()),
            How::Next(from) => Value::Int(from.saturating_add(n as i64)),
            How::Int(a, b) => Value::Int(random.int(*a, *b)),
            How::Number(a, b, digits) => Value::Text(format!("{:.*}", *digits, a + (b - a) * random.part())),
            How::Person(m) => {
                let seed = random.next();
                // Only its shape is taken.
                let like = match m {
                    Mask::Phone => format!("+{seed:012}").chars().take(13).collect(),
                    Mask::Number => format!("4{seed:020}").chars().take(16).collect(),
                    Mask::PostCode => format!("{}", 10_000 + seed % 89_999),
                    _ => seed.to_string(),
                };
                self.masker.mask(*m, &Value::Text(like), &c.generic, c.unique)
            }
            How::Words(a, b, max) => {
                let n = random.int(*a as i64, *b as i64);
                let mut text = (0..n).map(|_| word(random)).collect::<Vec<_>>().join(" ");
                if c.unique {
                    text = format!("{text} {:x}", random.next() >> 24);
                }
                text[..1].make_ascii_uppercase();
                match text.chars().count() {
                    // The end tells unique ones apart.
                    k if k > *max && c.unique => Value::Text(text.chars().skip(k - max).collect::<String>().trim().into()),
                    _ => Value::Text(text.chars().take(*max).collect::<String>().trim_end().into()),
                }
            }
            How::Moment { from, to, shape } => {
                // Something is changed or ends after it was made.
                let later = words(&c.name).iter().any(|w| matches!(w.as_str(), "updated" | "modified" | "changed" | "end" | "ended" | "finished" | "closed" | "shipped" | "delivered" | "paid" | "completed"));
                let before = self.columns[..i].iter().zip(row).rev().find(|(o, v)| later && !v.is_null() && matches!(o.how, How::Moment { shape: s, .. } if s == *shape)).and_then(|(_, v)| match shape {
                    Shape::Unix => number(v).and_then(|n| chrono::DateTime::from_timestamp(n as i64, 0)).map(|d| d.naive_utc()),
                    _ => moment(&v.display()),
                });
                let at = match before {
                    Some(b) => b + Duration::seconds(random.int(60, 20 * 86_400)),
                    None => *from + Duration::seconds(random.int(0, (*to - *from).num_seconds().max(1))),
                };
                match shape {
                    Shape::Date => Value::Text(at.format("%Y-%m-%d").to_string()),
                    Shape::Time => Value::Text(at.format("%H:%M:%S").to_string()),
                    Shape::Moment => Value::Text(at.format("%Y-%m-%d %H:%M:%S").to_string()),
                    Shape::Unix => Value::Int(at.and_utc().timestamp()),
                }
            }
            How::Uuid => Value::Text(uuid::Uuid::new_v4().to_string()),
            How::Json => Value::Text(format!("{{\"{}\": \"{}\", \"n\": {}}}", word(random), word(random), random.below(100))),
            How::Url => Value::Text(format!("https://example.com/{}/{:x}", word(random), random.next() >> 32)),
        }
    }

    /// New rows, none of which breaks a unique index.
    pub fn rows(&mut self, count: usize) -> Result<Sheet> {
        let count = count.min(MOST);
        let written: Vec<usize> = (0..self.columns.len()).filter(|i| !self.columns[*i].is_left_out()).collect();
        if written.is_empty() {
            bail!("the server fills every column of {} by itself", self.table.name);
        }
        let mut rows = Vec::with_capacity(count);
        for n in 0..count {
            let mut tries = 0;
            let row = loop {
                let picks: Vec<usize> = self.keys.iter().map(|k| k.len()).collect::<Vec<_>>().into_iter().map(|len| self.random.below(len)).collect();
                let mut row = Vec::with_capacity(self.columns.len());
                for i in 0..self.columns.len() {
                    let v = self.value(i, &row, &picks, n);
                    row.push(v);
                }
                let marks: Vec<Option<String>> = self.unique.iter().map(|(cols, _)| mark(cols.iter().map(|c| &row[*c]))).collect();
                if marks.iter().zip(&self.unique).all(|(m, (_, there))| m.as_ref().is_none_or(|m| !there.contains(m))) {
                    for (m, (_, there)) in marks.into_iter().zip(&mut self.unique) {
                        there.extend(m);
                    }
                    break row;
                }
                tries += 1;
                if tries > 200 {
                    let of: Vec<&str> = self.unique.iter().flat_map(|(c, _)| c).map(|c| self.columns[*c].name.as_str()).collect();
                    bail!("only {n} more rows fit: {} must be unique, and there are no other values for it. Ask for {n} rows or fewer.", of.join(", "));
                }
            };
            rows.push(written.iter().map(|i| row[*i].clone()).collect());
        }
        Ok(Sheet { name: self.table.name.clone(), columns: written.iter().map(|i| self.columns[*i].name.clone()).collect(), rows })
    }

    /// Rows to look at. Drawing them takes nothing from [`Filler::rows`].
    pub fn sample(&mut self) -> Vec<Value> {
        let picks: Vec<usize> = self.keys.iter().map(|k| k.len()).collect::<Vec<_>>().into_iter().map(|len| self.random.below(len)).collect();
        let mut row = vec![];
        for i in 0..self.columns.len() {
            // An example says more than a NULL.
            let v = (0..20).map(|_| self.value(i, &row, &picks, 0)).find(|v| !v.is_null()).unwrap_or(Value::Null);
            row.push(v);
        }
        row
    }
}

/// A row's values in a unique index; `None` when one is NULL, as NULLs are
/// not the same as each other.
fn mark<'a>(values: impl Iterator<Item = &'a Value>) -> Option<String> {
    let parts: Option<Vec<String>> = values.map(|v| (!v.is_null()).then(|| v.display().to_lowercase())).collect();
    parts.map(|p| p.join("\u{1}"))
}

impl Session {
    async fn check_texts(&self, table: &TableRef) -> Vec<String> {
        let d = self.dialect();
        let name = d.string_literal(&table.name);
        let full = d.string_literal(&d.table(table));
        let sql = match self.kind().base() {
            DriverKind::Postgres => format!("SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE contype = 'c' AND conrelid = {full}::regclass"),
            DriverKind::MySql => format!(
                "SELECT CONCAT('CHECK (', c.CHECK_CLAUSE, ')') FROM information_schema.CHECK_CONSTRAINTS c JOIN information_schema.TABLE_CONSTRAINTS t USING (CONSTRAINT_SCHEMA, CONSTRAINT_NAME) \
                 WHERE t.TABLE_SCHEMA = DATABASE() AND t.TABLE_NAME = {name}"
            ),
            DriverKind::MariaDb => format!("SELECT CONCAT('CHECK (', CHECK_CLAUSE, ')') FROM information_schema.CHECK_CONSTRAINTS WHERE CONSTRAINT_SCHEMA = DATABASE() AND TABLE_NAME = {name}"),
            DriverKind::SqlServer => format!("SELECT CONCAT('CHECK ', definition) FROM sys.check_constraints WHERE parent_object_id = OBJECT_ID({full})"),
            DriverKind::Sqlite => format!("SELECT sql FROM sqlite_master WHERE type = 'table' AND name = {name}"),
            _ => return vec![],
        };
        // Older servers have none to ask about.
        let rows = self.driver().execute(&sql).await.map(|r| r.rows).unwrap_or_default();
        rows.iter().filter_map(|r| r.first()?.as_edit_text()).flat_map(|t| checks(&t)).collect()
    }

    async fn some(&self, table: &TableRef, columns: Vec<String>, limit: u32, newest: &[String]) -> Result<Vec<Vec<Value>>> {
        let sort = newest.iter().map(|c| Sort { column: c.clone(), descending: true }).collect();
        Ok(self.browse(&BrowseRequest { table: table.clone(), filters: vec![], sort, limit, offset: 0, columns }).await?.rows)
    }

    /// Looks at a table and says what each column would get.
    pub async fn filler(&self, table: &TableRef) -> Result<Filler> {
        let kind = self.kind();
        let s = self.structure(table).await?;
        let names: Vec<String> = s.columns.iter().map(|c| c.name.clone()).collect();
        let at = |n: &String| names.iter().position(|x| x == n);
        let there = self.some(table, names.clone(), SAMPLE, &s.primary_key()).await?;
        let checks = self.check_texts(table).await;

        let mut keys = vec![];
        for fk in &s.foreign_keys {
            let to = TableRef::new(fk.ref_schema.as_deref().or(table.schema.as_deref()), &fk.ref_table);
            keys.push(self.some(&to, fk.ref_columns.clone(), 10_000, &[]).await?);
        }

        let mut sets: Vec<Vec<usize>> = s.indexes.iter().filter(|i| i.unique || i.primary).filter_map(|i| i.columns.iter().map(at).collect()).collect();
        sets.extend(s.primary_key().iter().map(at).collect::<Option<Vec<_>>>());
        sets.iter_mut().for_each(|x| x.sort());
        sets.retain(|x| !x.is_empty());
        sets.sort();
        sets.dedup();

        let mut columns = vec![];
        for (i, c) in s.columns.iter().enumerate() {
            let generic = match parse(kind, &c.data_type) {
                Generic::Other(_) if kind.is_postgres() && crate::choices::may_have(kind, c) => {
                    let labels = self.enum_labels(table, &c.name).await?;
                    if labels.is_empty() { parse(kind, &c.data_type) } else { Generic::Enum(labels) }
                }
                g => g,
            };
            let unique = sets.iter().any(|x| x == &[i]);
            let all = checks.iter().filter_map(|t| allowed(t, &c.name, &names)).fold(Allowed::default(), |a, b| Allowed {
                list: if a.list.is_empty() { b.list } else { a.list },
                least: a.least.or(b.least),
                most: a.most.or(b.most),
            });
            let key = s.foreign_keys.iter().enumerate().find_map(|(k, f)| f.columns.iter().position(|x| x == &c.name).map(|p| (k, p)));
            let (how, about) = if c.is_generated() || crate::copy::is_auto(kind, c, &s) {
                (How::Server, "filled by the server".to_string())
            } else if let Some((k, p)) = key {
                let to = &s.foreign_keys[k].ref_table;
                match keys[k].is_empty() {
                    false => (How::Key(k, p), format!("a row of {to}")),
                    true if c.nullable => (How::Null, format!("NULL, as {to} has no rows")),
                    true => bail!("{} points to {to}, which has no rows yet. Fill {to} first.", c.name),
                }
            } else {
                let look = Look { table: &table.name, info: c, generic: &generic, unique, there: there.iter().map(|r| r[i].clone()).filter(|v| !v.is_null()).collect(), allowed: all, now: chrono::Local::now().naive_local() };
                match choose(&look) {
                    Some(x) => x,
                    None if c.default.is_some() => (How::Server, "its default".into()),
                    None if c.nullable => (How::Null, "NULL".into()),
                    None if matches!(&generic, Generic::Other(t) if t.ends_with("[]")) => (How::Of(vec![Value::Text("{}".into())]), "an empty list".into()),
                    None if matches!(generic, Generic::Bytes(_)) => (How::Of(vec![Value::Bytes(vec![0])]), "one zero byte".into()),
                    None => bail!("{} is of the type {}, which there is nothing to make up for", c.name, c.data_type),
                }
            };
            // As in the rows there are: no NULL where none has it.
            let nullable = c.nullable && !c.primary_key && (there.is_empty() || there.iter().any(|r| r[i].is_null()));
            columns.push(Column { name: c.name.clone(), about, how, nullable, generic, unique });
        }

        // The highest of all, not only of the rows looked at.
        for c in &mut columns {
            if let How::Next(from) = &mut c.how {
                let d = self.dialect();
                let r = self.driver().execute(&format!("SELECT MAX({}) FROM {}", d.quote_ident(&c.name), d.table(table))).await?;
                if let Some(n) = r.rows.first().and_then(|r| number(r.first()?)) {
                    *from = (n as i64).saturating_add(1).max(*from);
                    c.about = format!("counts up from {from}");
                }
            }
        }
        let mut unique = vec![];
        for x in sets {
            // Those count up or are filled by the server, so none comes twice.
            if x.iter().any(|i| matches!(columns[*i].how, How::Next(_) | How::Server | How::Uuid)) {
                continue;
            }
            let rows = self.some(table, x.iter().map(|i| names[*i].clone()).collect(), KNOWN as u32, &[]).await?;
            unique.push((x, rows.iter().filter_map(|r| mark(r.iter())).collect()));
        }
        let seed = uuid::Uuid::new_v4().as_u128() as u64;
        Ok(Filler { table: table.clone(), columns, keys, unique, random: Random(seed), masker: Masker::default() })
    }

    /// Adds `count` made-up rows in one transaction.
    pub async fn fill(&self, filler: &mut Filler, count: usize) -> Result<usize> {
        self.ensure_writable()?;
        let sheet = filler.rows(count)?;
        self.import_sheet(&filler.table, &sheet).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_checks() {
        let all: Vec<String> = ["status", "rating", "amount", "end_at"].map(String::from).into();
        let of = |t: &str, c: &str| allowed(&checks(t).concat(), c, &all);
        let list = Some(Allowed { list: vec!["new".into(), "paid".into()], ..Default::default() });
        assert_eq!(of("status text CHECK (status IN ('new', 'paid')), b int", "status"), list);
        assert_eq!(of("CHECK ((status = ANY (ARRAY['new'::text, 'paid'::text])))", "status"), list);
        assert_eq!(of("CHECK (((status)::text = ANY ((ARRAY['new'::character varying, 'paid'::character varying])::text[])))", "status"), list);
        assert_eq!(of("CHECK ((`status` in (_utf8mb4\\'new\\',_utf8mb4\\'paid\\')))", "status"), list);
        assert_eq!(of("CHECK ([status]='new' OR [status]='paid')", "status"), list);
        let range = |a, b| Some(Allowed { least: a, most: b, ..Default::default() });
        assert_eq!(of("CHECK (rating BETWEEN 1 AND 5)", "rating"), range(Some(1.), Some(5.)));
        assert_eq!(of("CHECK (((rating >= 1) AND (rating <= 5)))", "rating"), range(Some(1.), Some(5.)));
        assert_eq!(of("CHECK ([amount]>(0))", "amount"), range(Some(1.), None));
        assert_eq!(of("CHECK ((amount > (0)::numeric))", "amount"), range(Some(1.), None));
        for other in ["CHECK (length(status) > 3)", "CHECK (status <> 'x')", "CHECK (amount > rating)", "CHECK (status LIKE 'a%')"] {
            assert_eq!(of(other, "status").or(of(other, "amount")), None, "{other}");
        }
    }
}
