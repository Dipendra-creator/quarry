//! Column types across engines: what a type means, how another engine spells
//! it, and how a value read from one is written to the other.

use chrono::{DateTime, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, Utc};

use crate::model::DriverKind;
use crate::value::Value;

/// What a column holds, whatever its engine calls it.
#[derive(Clone, Debug, PartialEq)]
pub enum Generic {
    Bool,
    Int { bits: u8, unsigned: bool },
    /// Precision and scale; `None` when the engine sets no limit.
    Decimal(Option<(u32, u32)>),
    Float32,
    Float64,
    Char(u32),
    VarChar(u32),
    Text,
    Bytes(Option<u32>),
    Date,
    /// Digits after the seconds.
    Time(u32),
    DateTime(u32),
    /// With a time zone (or, on MySQL, a moment kept in UTC).
    DateTimeTz(u32),
    Uuid,
    Json,
    Enum(Vec<String>),
    /// Kept as text elsewhere: arrays, geometry, ranges, …
    Other(String),
}

/// `decimal(10,2) unsigned` → ("decimal", [10, 2], "unsigned").
fn split_type(t: &str) -> (String, Vec<u32>, String) {
    let t = t.trim().to_lowercase();
    match (t.find('('), t.rfind(')')) {
        (Some(a), Some(b)) if b > a => {
            let args = t[a + 1..b].split(',').filter_map(|x| x.trim().parse().ok()).collect();
            (t[..a].trim().to_string(), args, t[b + 1..].trim().to_string())
        }
        _ => match t.split_once(' ') {
            Some((name, rest)) if matches!(rest.split(' ').next(), Some("unsigned" | "zerofill")) => (name.to_string(), vec![], rest.to_string()),
            _ => (t, vec![], String::new()),
        },
    }
}

/// The labels of `enum('a','b')`, in the type's own case.
fn enum_labels(t: &str) -> Vec<String> {
    let Some((a, b)) = t.find('(').zip(t.rfind(')')) else { return vec![] };
    let (mut out, mut cur, mut inside) = (Vec::new(), String::new(), false);
    let mut chars = t[a + 1..b].chars().peekable();
    while let Some(c) = chars.next() {
        match (inside, c) {
            (false, '\'') => inside = true,
            (true, '\'') if chars.peek() == Some(&'\'') => {
                chars.next();
                cur.push('\'');
            }
            (true, '\'') => {
                inside = false;
                out.push(std::mem::take(&mut cur));
            }
            (true, c) => cur.push(c),
            _ => {}
        }
    }
    out
}

/// What `data_type`, as `kind`'s structure view spells it, holds.
pub fn parse(kind: DriverKind, data_type: &str) -> Generic {
    use Generic::*;
    let (name, args, rest) = split_type(data_type);
    let arg = |i: usize| args.get(i).copied();
    let int = |bits| Int { bits, unsigned: rest.contains("unsigned") };
    match kind.base() {
        DriverKind::Postgres => match name.as_str() {
            _ if data_type.trim().ends_with(']') => Other(data_type.into()),
            "boolean" | "bool" => Bool,
            "smallint" | "int2" | "smallserial" => int(16),
            "integer" | "int4" | "int" | "serial" => int(32),
            "bigint" | "int8" | "bigserial" => int(64),
            "oid" => Int { bits: 32, unsigned: true },
            "numeric" | "decimal" => Decimal(arg(0).map(|p| (p, arg(1).unwrap_or(0)))),
            "money" => Other("money".into()),
            "real" | "float4" => Float32,
            "double precision" | "float8" => Float64,
            "character" | "char" | "bpchar" => arg(0).map_or(Text, Char),
            "character varying" | "varchar" => arg(0).map_or(Text, VarChar),
            "text" | "citext" | "name" => Text,
            "bytea" => Bytes(None),
            "date" => Date,
            "time" | "time without time zone" => Time(arg(0).unwrap_or(6)),
            "timestamp" | "timestamp without time zone" => DateTime(arg(0).unwrap_or(6)),
            "timestamp with time zone" | "timestamptz" => DateTimeTz(arg(0).unwrap_or(6)),
            "uuid" => Uuid,
            "json" | "jsonb" => Json,
            // "timestamp(3) with time zone" keeps its tail apart.
            _ => Other(data_type.into()),
        }
        .with_pg_tail(&name, &rest, arg(0)),
        DriverKind::MySql | DriverKind::MariaDb => match name.as_str() {
            "tinyint" if arg(0) == Some(1) && !rest.contains("unsigned") => Bool,
            "boolean" | "bool" => Bool,
            "tinyint" => int(8),
            "smallint" => int(16),
            "mediumint" => int(32),
            "int" | "integer" => int(32),
            "bigint" => int(64),
            "year" => int(16),
            "decimal" | "numeric" => Decimal(Some((arg(0).unwrap_or(10), arg(1).unwrap_or(0)))),
            "float" => Float32,
            "double" | "real" => Float64,
            "char" => arg(0).map_or(Text, Char),
            "varchar" => arg(0).map_or(Text, VarChar),
            "tinytext" | "text" | "mediumtext" | "longtext" => Text,
            "binary" | "varbinary" => Bytes(arg(0)),
            "tinyblob" | "blob" | "mediumblob" | "longblob" | "bit" => Bytes(None),
            "date" => Date,
            "time" => Time(arg(0).unwrap_or(0)),
            "datetime" => DateTime(arg(0).unwrap_or(0)),
            "timestamp" => DateTimeTz(arg(0).unwrap_or(0)),
            "json" => Json,
            "uuid" => Uuid,
            "enum" => Enum(enum_labels(data_type)),
            "geometry" | "point" | "linestring" | "polygon" | "multipoint" | "multilinestring" | "multipolygon" | "geomcollection" | "geometrycollection" => Bytes(None),
            _ => Other(data_type.into()),
        },
        DriverKind::SqlServer => match name.as_str() {
            "bit" => Bool,
            "tinyint" => Int { bits: 8, unsigned: true },
            "smallint" => int(16),
            "int" => int(32),
            "bigint" => int(64),
            "decimal" | "numeric" => Decimal(Some((arg(0).unwrap_or(18), arg(1).unwrap_or(0)))),
            "money" => Decimal(Some((19, 4))),
            "smallmoney" => Decimal(Some((10, 4))),
            "real" => Float32,
            "float" => Float64,
            "char" | "nchar" => arg(0).map_or(Text, Char),
            "varchar" | "nvarchar" => arg(0).map_or(Text, VarChar),
            "text" | "ntext" | "xml" | "sysname" => Text,
            "binary" | "varbinary" => Bytes(arg(0)),
            "image" | "timestamp" | "rowversion" => Bytes(None),
            "date" => Date,
            "time" => Time(arg(0).unwrap_or(7)),
            "datetime" => DateTime(3),
            "smalldatetime" => DateTime(0),
            "datetime2" => DateTime(arg(0).unwrap_or(7)),
            "datetimeoffset" => DateTimeTz(arg(0).unwrap_or(7)),
            "uniqueidentifier" => Uuid,
            _ => Other(data_type.into()),
        },
        DriverKind::ClickHouse => {
            let t = data_type.trim();
            let inner = ["Nullable(", "LowCardinality("].iter().find_map(|w| t.strip_prefix(w)?.strip_suffix(')'));
            if let Some(inner) = inner {
                return parse(kind, inner);
            }
            match name.as_str() {
                "bool" => Bool,
                "string" => Text,
                "uuid" => Uuid,
                "date" | "date32" => Date,
                // The zone is the last argument, in quotes.
                "datetime" | "datetime64" => {
                    let digits = if name == "datetime" { 0 } else { arg(0).unwrap_or(3) };
                    if t.contains('\'') { DateTimeTz(digits) } else { DateTime(digits) }
                }
                "float32" => Float32,
                "float64" => Float64,
                "decimal" => Decimal(Some((arg(0).unwrap_or(10), arg(1).unwrap_or(0)))),
                n => match n.strip_prefix("uint").map(|b| (b, true)).or(n.strip_prefix("int").map(|b| (b, false))).and_then(|(b, unsigned)| Some((b.parse().ok()?, unsigned))) {
                    Some((bits @ (8 | 16 | 32 | 64), unsigned)) => Int { bits, unsigned },
                    _ => Other(data_type.into()),
                },
            }
        }
        // SQLite's declared types are only hints; its own affinity rules,
        // with the common names of other engines first.
        _ => match name.as_str() {
            "boolean" | "bool" => Bool,
            "date" => Date,
            "datetime" | "timestamp" => DateTime(6),
            "time" => Time(6),
            "json" => Json,
            "uuid" => Uuid,
            n if n.contains("int") => int(64),
            n if n.contains("char") || n.contains("clob") || n.contains("text") => Text,
            n if n.contains("blob") => Bytes(None),
            n if n.contains("real") || n.contains("floa") || n.contains("doub") => Float64,
            "" => Text,
            _ => Decimal(arg(0).map(|p| (p, arg(1).unwrap_or(0)))),
        },
    }
}

impl Generic {
    /// PostgreSQL writes the precision in the middle: `timestamp(3) with time zone`.
    fn with_pg_tail(self, name: &str, rest: &str, precision: Option<u32>) -> Self {
        match (name, rest) {
            ("timestamp", "with time zone") => Generic::DateTimeTz(precision.unwrap_or(6)),
            ("timestamp", "without time zone") => Generic::DateTime(precision.unwrap_or(6)),
            ("time", "without time zone") => Generic::Time(precision.unwrap_or(6)),
            ("time", "with time zone") => Generic::Other("time with time zone".into()),
            _ => self,
        }
    }

    /// How `kind` spells it, and what is lost, if anything. `key`: the column
    /// is part of a key or an index, which long text cannot be everywhere.
    pub fn render(&self, kind: DriverKind, key: bool) -> (String, Option<String>) {
        use Generic::*;
        let plain = |s: &str| (s.to_string(), None);
        let noted = |s: String, n: &str| (s, Some(n.to_string()));
        match kind.base() {
            DriverKind::Postgres => match self {
                Bool => plain("boolean"),
                Int { bits: 8 | 16, unsigned: false } | Int { bits: 8, unsigned: true } => plain("smallint"),
                Int { bits: 32, unsigned: false } | Int { bits: 16, unsigned: true } => plain("integer"),
                Int { bits: 64, unsigned: true } => plain("numeric(20,0)"),
                Int { .. } => plain("bigint"),
                Decimal(Some((p, s))) => plain(&format!("numeric({p},{s})")),
                Decimal(None) => plain("numeric"),
                Float32 => plain("real"),
                Float64 => plain("double precision"),
                Char(n) => plain(&format!("character({n})")),
                VarChar(n) => plain(&format!("character varying({n})")),
                Text => plain("text"),
                Bytes(_) => plain("bytea"),
                Date => plain("date"),
                Time(p) => plain(&format!("time({})", p.min(&6))),
                DateTime(p) => plain(&format!("timestamp({}) without time zone", p.min(&6))),
                DateTimeTz(p) => plain(&format!("timestamp({}) with time zone", p.min(&6))),
                Uuid => plain("uuid"),
                Json => plain("jsonb"),
                Enum(_) => noted("text".into(), "the list of allowed values is not carried over"),
                Other(t) => noted("text".into(), &format!("{t} becomes text")),
            },
            DriverKind::MySql | DriverKind::MariaDb => match self {
                Bool => plain("tinyint(1)"),
                Int { bits, unsigned } => {
                    let name = match bits {
                        8 => "tinyint",
                        16 => "smallint",
                        32 => "int",
                        _ => "bigint",
                    };
                    plain(&format!("{name}{}", if *unsigned { " unsigned" } else { "" }))
                }
                Decimal(Some((p, s))) if *p <= 65 && *s <= 30 => plain(&format!("decimal({p},{s})")),
                Decimal(_) => noted("decimal(65,20)".into(), "more than 20 digits after the point are rounded"),
                Float32 => plain("float"),
                Float64 => plain("double"),
                Char(n) if *n <= 255 => plain(&format!("char({n})")),
                VarChar(n) if *n <= if key { 768 } else { 8000 } => plain(&format!("varchar({n})")),
                Char(_) | VarChar(_) | Text | Other(_) if key => noted("varchar(255)".into(), "in a key, text can be at most 255 characters here"),
                Char(_) | VarChar(_) | Text => plain("longtext"),
                Bytes(Some(n)) if *n <= 8000 => plain(&format!("varbinary({n})")),
                Bytes(_) if key => noted("varbinary(255)".into(), "in a key, binary data can be at most 255 bytes here"),
                Bytes(_) => plain("longblob"),
                Date => plain("date"),
                Time(p) => plain(&format!("time({})", p.min(&6))),
                DateTime(p) => plain(&format!("datetime({})", p.min(&6))),
                DateTimeTz(p) => noted(format!("datetime({})", p.min(&6)), "times are stored in UTC, without their zone"),
                Uuid => plain("char(36)"),
                Json => plain("json"),
                Enum(labels) if !labels.is_empty() => {
                    let d = crate::sql::Dialect(DriverKind::MySql);
                    plain(&format!("enum({})", labels.iter().map(|l| d.string_literal(l)).collect::<Vec<_>>().join(",")))
                }
                Enum(_) => plain("varchar(255)"),
                Other(t) => noted("longtext".into(), &format!("{t} becomes text")),
            },
            DriverKind::SqlServer => match self {
                Bool => plain("bit"),
                Int { bits: 8, unsigned: true } => plain("tinyint"),
                Int { bits: 8 | 16, unsigned: false } => plain("smallint"),
                Int { bits: 32, unsigned: false } | Int { bits: 16, unsigned: true } => plain("int"),
                Int { bits: 64, unsigned: true } => plain("decimal(20,0)"),
                Int { .. } => plain("bigint"),
                Decimal(Some((p, s))) if *p <= 38 => plain(&format!("decimal({p},{s})")),
                Decimal(_) => noted("decimal(38,10)".into(), "more than 10 digits after the point are rounded"),
                Float32 => plain("real"),
                Float64 => plain("float"),
                Char(n) if *n <= if key { 450 } else { 4000 } => plain(&format!("nchar({n})")),
                VarChar(n) if *n <= if key { 450 } else { 4000 } => plain(&format!("nvarchar({n})")),
                Char(_) | VarChar(_) | Text | Other(_) | Json if key => noted("nvarchar(450)".into(), "in a key, text can be at most 450 characters here"),
                Char(_) | VarChar(_) | Text | Json => plain("nvarchar(max)"),
                Bytes(Some(n)) if *n <= 8000 => plain(&format!("varbinary({n})")),
                Bytes(_) if key => noted("varbinary(900)".into(), "in a key, binary data can be at most 900 bytes here"),
                Bytes(_) => plain("varbinary(max)"),
                Date => plain("date"),
                Time(p) => plain(&format!("time({})", p.min(&7))),
                DateTime(p) => plain(&format!("datetime2({})", p.min(&7))),
                DateTimeTz(p) => plain(&format!("datetimeoffset({})", p.min(&7))),
                Uuid => plain("uniqueidentifier"),
                Enum(_) => noted("nvarchar(255)".into(), "the list of allowed values is not carried over"),
                Other(t) => noted("nvarchar(max)".into(), &format!("{t} becomes text")),
            },
            DriverKind::ClickHouse => match self {
                Bool => plain("Bool"),
                Int { bits, unsigned } => plain(&format!("{}Int{bits}", if *unsigned { "U" } else { "" })),
                Decimal(Some((p, s))) => plain(&format!("Decimal({}, {})", p.min(&76), s.min(p))),
                Decimal(None) => plain("Decimal(38, 10)"),
                Float32 => plain("Float32"),
                Float64 => plain("Float64"),
                Date => plain("Date32"),
                DateTime(p) => plain(&format!("DateTime64({})", p.min(&9))),
                DateTimeTz(p) => plain(&format!("DateTime64({}, 'UTC')", p.min(&9))),
                Uuid => plain("UUID"),
                Other(t) => noted("String".into(), &format!("{t} becomes text")),
                Char(_) | VarChar(_) | Text | Bytes(_) | Time(_) | Json | Enum(_) => plain("String"),
            },
            _ => match self {
                Bool => plain("BOOLEAN"),
                Int { bits: 64, unsigned: true } => plain("NUMERIC"),
                Int { .. } => plain("INTEGER"),
                // SQLite would turn long decimals into floating point.
                Decimal(Some((p, _))) if *p <= 15 => plain("NUMERIC"),
                Decimal(_) => noted("TEXT".into(), "exact decimals are kept as text, because SQLite would round them"),
                Float32 | Float64 => plain("REAL"),
                Bytes(_) => plain("BLOB"),
                // DATE and the like would be read back as those types.
                Date => plain("DATE"),
                Time(_) => plain("TIME"),
                DateTime(_) => plain("DATETIME"),
                DateTimeTz(_) => plain("TEXT"),
                Other(t) => noted("TEXT".into(), &format!("{t} becomes text")),
                Char(_) | VarChar(_) | Text | Uuid | Json | Enum(_) => plain("TEXT"),
            },
        }
    }
}

/// A date and time as any engine prints it, with its zone if it has one.
pub(crate) fn parse_datetime(s: &str) -> Option<(NaiveDateTime, Option<FixedOffset>)> {
    let s = s.trim();
    let mut body = s.replace('T', " ");
    let mut offset = None;
    if let Some(z) = body.strip_suffix('Z') {
        body = z.to_string();
        offset = FixedOffset::east_opt(0);
    } else if let Some(at) = body.rfind(['+', '-']).filter(|at| *at > 10) {
        let zone = body[at..].to_string();
        let digits: String = zone[1..].chars().filter(char::is_ascii_digit).collect();
        let hours: i32 = digits.get(..2)?.parse().ok()?;
        let minutes: i32 = digits.get(2..4).map_or(Some(0), |m| m.parse().ok())?;
        let secs = (hours * 60 + minutes) * 60;
        offset = FixedOffset::east_opt(if zone.starts_with('-') { -secs } else { secs });
        body = body[..at].trim_end().to_string();
    }
    let body = body.trim();
    let date = body.get(..10).and_then(|d| NaiveDate::parse_from_str(d, "%Y-%m-%d").ok())?;
    let time = match body.get(10..).map(str::trim).unwrap_or_default() {
        "" => NaiveTime::MIN,
        t => ["%H:%M:%S%.f", "%H:%M"].iter().find_map(|f| NaiveTime::parse_from_str(t, f).ok())?,
    };
    Some((date.and_time(time), offset))
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.strip_prefix("\\x").or_else(|| s.strip_prefix("0x"))?;
    if !s.is_ascii() || s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

/// `v`, read from a column that holds `g`, as `to` should be given it.
/// `Err` says why it cannot be kept.
pub fn convert(v: Value, g: &Generic, to: DriverKind) -> Result<Value, &'static str> {
    let to = to.base();
    let sqlite = to == DriverKind::Sqlite;
    // SQL Server counts in 100 ns; the others round that to a microsecond.
    let v = match (g, v) {
        (Generic::DateTime(7) | Generic::DateTimeTz(7) | Generic::Time(7), Value::Text(t)) if to != DriverKind::SqlServer => Value::Text(to_micros(&t)),
        (_, v) => v,
    };
    Ok(match (g, v) {
        (_, Value::Null) => Value::Null,
        (Generic::Bool, v) => {
            let on = match &v {
                Value::Bool(b) => Some(*b),
                Value::Int(0) => Some(false),
                Value::Int(1) => Some(true),
                Value::Text(t) => match t.to_ascii_lowercase().as_str() {
                    "t" | "true" | "1" => Some(true),
                    "f" | "false" | "0" => Some(false),
                    _ => None,
                },
                _ => None,
            };
            match on {
                Some(b) if sqlite || to.is_mysql() => Value::Int(b.into()),
                Some(b) => Value::Bool(b),
                None => v,
            }
        }
        (Generic::Bytes(_), Value::Text(t)) => unhex(&t).map_or_else(|| Value::Bytes(t.into_bytes()), Value::Bytes),
        (Generic::Date | Generic::DateTime(_) | Generic::DateTimeTz(_), Value::Text(t)) if t.starts_with("0000-00-00") => {
            return Err("the date 0000-00-00 exists only in MySQL");
        }
        (Generic::Date | Generic::DateTime(_) | Generic::DateTimeTz(_), Value::Text(t)) if t.ends_with("infinity") && to != DriverKind::Postgres => {
            return Err("only PostgreSQL has infinite dates");
        }
        (Generic::DateTimeTz(_), Value::Text(t)) => match parse_datetime(&t) {
            Some((at, Some(zone))) if to.is_mysql() => Value::Text((at - zone).format("%Y-%m-%d %H:%M:%S%.f").to_string()),
            // MySQL's TIMESTAMP comes without a zone; its session speaks UTC here.
            Some((_, None)) if !to.is_mysql() && !sqlite => Value::Text(format!("{t}+00:00")),
            Some((at, Some(zone))) if to == DriverKind::SqlServer => {
                Value::Text(DateTime::<Utc>::from_naive_utc_and_offset(at - zone, Utc).with_timezone(&zone).format("%Y-%m-%d %H:%M:%S%.f %:z").to_string())
            }
            _ => Value::Text(t),
        },
        (Generic::Float32 | Generic::Float64, Value::Float(f)) if !f.is_finite() && !matches!(to, DriverKind::Postgres) => {
            return Err("only PostgreSQL stores NaN and infinity");
        }
        (Generic::Decimal(_), Value::Text(t)) if t.eq_ignore_ascii_case("nan") && to != DriverKind::Postgres => {
            return Err("only PostgreSQL stores NaN and infinity");
        }
        (Generic::Uuid, Value::Text(t)) if to != DriverKind::SqlServer => Value::Text(t.to_lowercase()),
        // SQLite puts numbers in text columns too.
        (Generic::Text | Generic::VarChar(_) | Generic::Char(_) | Generic::Other(_) | Generic::Enum(_), v @ (Value::Int(_) | Value::Float(_) | Value::Bool(_))) if !sqlite => {
            Value::Text(v.display())
        }
        (_, Value::Text(t)) if to == DriverKind::Postgres && t.contains('\0') => return Err("PostgreSQL text cannot hold the character NUL"),
        (_, v) => v,
    })
}

/// A value in a form that is equal for the same content on any engine, to
/// compare copies. `None` is NULL.
pub fn canonical(v: &Value, g: &Generic) -> Option<String> {
    if v.is_null() {
        return None;
    }
    let text = v.display();
    let zeros = |s: &str| if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s.to_string() };
    Some(match g {
        Generic::Bool => match text.to_ascii_lowercase().as_str() {
            "t" | "true" | "1" | "0x01" => "1".into(),
            "f" | "false" | "0" | "0x00" => "0".into(),
            _ => text,
        },
        Generic::Int { .. } => zeros(&text),
        Generic::Decimal(_) => {
            let t = zeros(text.trim());
            if let Value::Float(f) = v { zeros(&format!("{f}")) } else { t.strip_prefix('+').unwrap_or(&t).to_string() }
        }
        Generic::Float32 => text.parse::<f64>().map_or(text, |f| format!("{:.5e}", f)),
        Generic::Float64 => text.parse::<f64>().map_or(text, |f| format!("{:.13e}", f)),
        Generic::Char(_) => text.trim_end_matches(' ').to_string(),
        Generic::Bytes(_) => match v {
            Value::Bytes(b) => crate::value::hex(b),
            Value::Text(t) => unhex(t).map_or(text, |b| crate::value::hex(&b)),
            _ => text,
        },
        Generic::Date => text.get(..10).unwrap_or(&text).to_string(),
        Generic::Time(p) => {
            let t = if text.contains('.') { zeros(&text) } else { text };
            cut_fraction(t, *p)
        }
        Generic::DateTime(p) | Generic::DateTimeTz(p) => match parse_datetime(&text) {
            Some((at, zone)) => {
                let at = zone.map_or(at, |z| at - z);
                cut_fraction(zeros_after_point(at.format("%Y-%m-%d %H:%M:%S%.9f").to_string()), *p)
            }
            None => text,
        },
        Generic::Uuid => text.to_lowercase(),
        Generic::Json => serde_json::from_str::<serde_json::Value>(&text).map_or(text, |j| sorted(j).to_string()),
        Generic::Text | Generic::VarChar(_) | Generic::Enum(_) | Generic::Other(_) => text,
    })
}

/// Drops digits after the sixth behind the seconds, keeping a zone.
fn to_micros(s: &str) -> String {
    let Some(at) = s.find('.') else { return s.to_string() };
    let digits = s[at + 1..].chars().take_while(char::is_ascii_digit).count();
    format!("{}{}", &s[..at + 1 + digits.min(6)], &s[at + 1 + digits..])
}

fn zeros_after_point(s: String) -> String {
    if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s }
}

/// At most `p` digits after the seconds (six: what every engine keeps).
fn cut_fraction(s: String, p: u32) -> String {
    match s.find('.') {
        Some(at) => zeros_after_point(s.chars().take(at + 1 + p.min(6) as usize).collect()),
        None => s,
    }
}

/// JSON with its objects' keys in order: engines store them in their own.
fn sorted(v: serde_json::Value) -> serde_json::Value {
    match v {
        serde_json::Value::Object(m) => {
            let mut keys: Vec<_> = m.into_iter().collect();
            keys.sort_by(|a, b| a.0.cmp(&b.0));
            serde_json::Value::Object(keys.into_iter().map(|(k, v)| (k, sorted(v))).collect())
        }
        serde_json::Value::Array(a) => serde_json::Value::Array(a.into_iter().map(sorted).collect()),
        v => v,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use DriverKind::*;

    #[test]
    fn types_translate() {
        let t = |from, name: &str, to| parse(from, name).render(to, false).0;
        for (from, name, to, want) in [
            (MySql, "int unsigned", Postgres, "bigint"),
            (MySql, "int(10) unsigned", Postgres, "bigint"),
            (MySql, "bigint unsigned", Postgres, "numeric(20,0)"),
            (MySql, "tinyint(1)", Postgres, "boolean"),
            (MySql, "tinyint", SqlServer, "smallint"),
            (MySql, "decimal(10,2) unsigned", Postgres, "numeric(10,2)"),
            (MySql, "varchar(200)", Postgres, "character varying(200)"),
            (MySql, "datetime(3)", Postgres, "timestamp(3) without time zone"),
            (MySql, "timestamp", Postgres, "timestamp(0) with time zone"),
            (MySql, "enum('a','it''s')", MariaDb, "enum('a','it''s')"),
            (Postgres, "timestamp(3) with time zone", SqlServer, "datetimeoffset(3)"),
            (Postgres, "timestamp without time zone", MySql, "datetime(6)"),
            (Postgres, "jsonb", MySql, "json"),
            (Postgres, "text", MySql, "longtext"),
            (Postgres, "text[]", MySql, "longtext"),
            (Postgres, "numeric", SqlServer, "decimal(38,10)"),
            (Postgres, "uuid", Sqlite, "TEXT"),
            (Postgres, "numeric(12,2)", Sqlite, "NUMERIC"),
            (SqlServer, "nvarchar(max)", Postgres, "text"),
            (SqlServer, "datetime2(7)", MySql, "datetime(6)"),
            (SqlServer, "tinyint", MySql, "tinyint unsigned"),
            (Sqlite, "INTEGER", Postgres, "bigint"),
            (Sqlite, "VARCHAR(20)", Postgres, "text"),
            (Sqlite, "DOUBLE", SqlServer, "float"),
        ] {
            assert_eq!(t(from, name, to), want, "{name}");
        }
        assert_eq!(parse(Postgres, "text").render(MySql, true).0, "varchar(255)");
        assert!(parse(Postgres, "text[]").render(MySql, false).1.is_some());
    }

    #[test]
    fn values_translate() {
        let tz = Generic::DateTimeTz(6);
        let c = |v: &str, g: &Generic, to| convert(v.into(), g, to);
        assert_eq!(c("2024-02-03 04:05:06.5+05:30", &tz, MySql), Ok("2024-02-02 22:35:06.500".into()));
        assert_eq!(c("2024-02-03 04:05:06", &tz, Postgres), Ok("2024-02-03 04:05:06+00:00".into()));
        assert_eq!(c("2024-02-03 04:05:06+00", &tz, SqlServer), Ok("2024-02-03 04:05:06 +00:00".into()));
        assert_eq!(c("\\x00ff", &Generic::Bytes(None), MySql), Ok(Value::Bytes(vec![0, 255])));
        assert_eq!(convert(Value::Bool(true), &Generic::Bool, MySql), Ok(Value::Int(1)));
        assert_eq!(convert(Value::Int(1), &Generic::Bool, Postgres), Ok(Value::Bool(true)));
        assert!(c("0000-00-00", &Generic::Date, Postgres).is_err());
        assert!(convert(Value::Float(f64::NAN), &Generic::Float64, MySql).is_err());
    }

    #[test]
    fn copies_compare_equal() {
        let same = |g: Generic, a: Value, b: Value| assert_eq!(canonical(&a, &g), canonical(&b, &g), "{a:?} {b:?}");
        same(Generic::DateTimeTz(6), "2024-02-03 04:05:06.5+05:30".into(), "2024-02-02 22:35:06.500000".into());
        same(Generic::Decimal(None), "1.5000".into(), Value::Float(1.5));
        same(Generic::Bool, Value::Bool(true), Value::Int(1));
        same(Generic::Json, r#"{"b":1,"a":[1, null]}"#.into(), r#"{"a": [1,null], "b": 1}"#.into());
        same(Generic::Bytes(None), "\\x00ff".into(), Value::Bytes(vec![0, 255]));
        same(Generic::Float32, Value::Float(0.1), Value::Float(0.1f32 as f64));
        same(Generic::Uuid, "6F9619FF".into(), "6f9619ff".into());
        assert_ne!(canonical(&Value::Null, &Generic::Text), canonical(&"".into(), &Generic::Text));
        assert_ne!(canonical(&"100".into(), &Generic::Decimal(None)), canonical(&"1".into(), &Generic::Decimal(None)));
    }
}
