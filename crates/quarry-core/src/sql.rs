//! SQL text utilities: per-dialect quoting, filter → WHERE translation,
//! statement splitting, read-only detection, auto LIMIT and formatting.

use std::ops::Range;

use crate::model::DriverKind;
use crate::query::{ANY_COLUMN, BrowseRequest, Filter, FilterOp, RAW_SQL};
use crate::schema::TableRef;
use crate::value::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dialect(pub DriverKind);

impl Dialect {
    fn is_mysql(self) -> bool {
        self.0.is_mysql()
    }

    fn is_mssql(self) -> bool {
        self.0 == DriverKind::SqlServer
    }

    /// The engine whose SQL this is (CockroachDB writes PostgreSQL's).
    pub fn base(self) -> DriverKind {
        self.0.base()
    }

    fn is_clickhouse(self) -> bool {
        self.0 == DriverKind::ClickHouse
    }

    pub fn quote_ident(self, ident: &str) -> String {
        if self.is_clickhouse() {
            format!("`{}`", ident.replace('\\', "\\\\").replace('`', "\\`"))
        } else if self.is_mysql() {
            format!("`{}`", ident.replace('`', "``"))
        } else if self.is_mssql() {
            format!("[{}]", ident.replace(']', "]]"))
        } else {
            format!("\"{}\"", ident.replace('"', "\"\""))
        }
    }

    pub fn table(self, t: &TableRef) -> String {
        match &t.schema {
            Some(s) => format!("{}.{}", self.quote_ident(s), self.quote_ident(&t.name)),
            None => self.quote_ident(&t.name),
        }
    }

    pub fn string_literal(self, s: &str) -> String {
        let mut escaped = s.replace('\'', "''");
        if self.is_mysql() || self.is_clickhouse() {
            escaped = escaped.replace('\\', "\\\\");
        }
        // N'…' keeps non-Latin text intact in NVARCHAR columns.
        if self.is_mssql() { format!("N'{escaped}'") } else { format!("'{escaped}'") }
    }

    pub fn literal(self, v: &Value) -> String {
        match v {
            Value::Null => "NULL".into(),
            // SQL Server has no boolean literals; BIT takes 1 and 0.
            Value::Bool(b) if self.is_mssql() => if *b { "1" } else { "0" }.into(),
            Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
            Value::Int(i) => i.to_string(),
            // Very large or small: 1e200, not 200 digits, which MySQL reads as a DECIMAL out of range.
            Value::Float(f) if f.is_finite() && *f != 0.0 && !(1e-5..1e15).contains(&f.abs()) => format!("{f:e}"),
            Value::Float(f) if f.is_finite() => f.to_string(),
            Value::Float(f) => self.string_literal(&f.to_string()),
            Value::Text(t) => self.string_literal(t),
            Value::Bytes(b) => {
                let hex = crate::value::hex(b);
                match self.base() {
                    DriverKind::Postgres => format!("'\\x{}'", &hex[2..]),
                    DriverKind::SqlServer => hex,
                    DriverKind::ClickHouse => format!("unhex('{}')", &hex[2..]),
                    _ => format!("X'{}'", &hex[2..]),
                }
            }
        }
    }

    /// What someone typed for a parameter, as SQL: a number, `NULL`, or text.
    /// Quotes around it make it text whatever it looks like.
    pub fn typed(self, input: &str) -> String {
        let t = input.trim();
        if t.eq_ignore_ascii_case("null") {
            return "NULL".into();
        }
        if t.len() >= 2 && t.starts_with('\'') && t.ends_with('\'') {
            return self.string_literal(&t[1..t.len() - 1].replace("''", "'"));
        }
        // 007 is a code, not a number.
        let plain = t.strip_prefix('-').unwrap_or(t);
        let (whole, part) = plain.split_once('.').unwrap_or((plain, "0"));
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        if digits(whole) && digits(part) && (whole == "0" || !whole.starts_with('0')) {
            return if t.starts_with('-') { format!("({t})") } else { t.into() };
        }
        self.string_literal(input)
    }

    /// `expr` cast to text where the server needs it for LIKE on any type.
    fn as_text(self, column: &str) -> String {
        match self.base() {
            DriverKind::Postgres => format!("{}::TEXT", self.quote_ident(column)),
            DriverKind::SqlServer => format!("CAST({} AS NVARCHAR(MAX))", self.quote_ident(column)),
            DriverKind::ClickHouse => format!("toString({})", self.quote_ident(column)),
            _ => self.quote_ident(column),
        }
    }

    fn like(self, case_insensitive: bool) -> &'static str {
        if case_insensitive && (self.0.is_postgres() || self.is_clickhouse()) {
            "ILIKE"
        } else {
            "LIKE"
        }
    }

    /// `expr [NOT] LIKE pattern`, ignoring case when asked. MySQL's usual
    /// collations ignore case already; TiDB's default one is binary, so it
    /// compares lower-cased text.
    fn like_expr(self, expr: String, case_insensitive: bool, negate: bool, pattern: String) -> String {
        let not = if negate { "NOT " } else { "" };
        if case_insensitive && self.0 == DriverKind::TiDb {
            format!("LOWER({expr}) {not}LIKE LOWER({pattern})")
        } else {
            format!("{expr} {not}{} {pattern}", self.like(case_insensitive))
        }
    }

    /// One filter row as a SQL condition. `columns` is used for "Any column".
    pub fn filter_condition(self, f: &Filter, columns: &[String]) -> Option<String> {
        if !f.enabled {
            return None;
        }
        if f.column == RAW_SQL {
            let raw = f.value.trim();
            return (!raw.is_empty()).then(|| format!("({raw})"));
        }
        if f.column == ANY_COLUMN {
            let parts: Vec<String> = columns
                .iter()
                .filter_map(|c| self.column_condition(c, f.op, &f.value, true))
                .collect();
            return (!parts.is_empty()).then(|| format!("({})", parts.join(" OR ")));
        }
        if f.column.is_empty() {
            return None;
        }
        self.column_condition(&f.column, f.op, &f.value, false)
    }

    fn column_condition(self, column: &str, op: FilterOp, value: &str, any: bool) -> Option<String> {
        let col = if any { self.as_text(column) } else { self.quote_ident(column) };
        let lit = |s: &str| self.string_literal(s.trim());
        let pattern = |pre: &str, post: &str| self.string_literal(&format!("{pre}{value}{post}"));
        Some(match op {
            FilterOp::Eq | FilterOp::NotEq | FilterOp::Lt | FilterOp::Gt | FilterOp::LtEq | FilterOp::GtEq => {
                format!("{col} {} {}", op.label(), lit(value))
            }
            FilterOp::In | FilterOp::NotIn => {
                let items: Vec<String> = value
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(lit)
                    .collect();
                if items.is_empty() {
                    return None;
                }
                format!("{col} {} ({})", op.label(), items.join(", "))
            }
            FilterOp::IsNull | FilterOp::IsNotNull => format!("{} {}", self.quote_ident(column), op.label()),
            FilterOp::Between | FilterOp::NotBetween => {
                let upper = value.to_ascii_uppercase();
                let at = upper.find(" AND ")?;
                format!(
                    "{col} {} {} AND {}",
                    op.label(),
                    lit(&value[..at]),
                    lit(&value[at + 5..])
                )
            }
            FilterOp::Like => format!("{col} LIKE {}", lit(value)),
            FilterOp::ILike => self.like_expr(col, true, false, lit(value)),
            FilterOp::Contains | FilterOp::ContainsCi => {
                self.like_expr(self.as_text(column), op == FilterOp::ContainsCi, false, pattern("%", "%"))
            }
            FilterOp::NotContains | FilterOp::NotContainsCi => {
                self.like_expr(self.as_text(column), op == FilterOp::NotContainsCi, true, pattern("%", "%"))
            }
            FilterOp::HasPrefix | FilterOp::HasPrefixCi => {
                self.like_expr(self.as_text(column), op == FilterOp::HasPrefixCi, false, pattern("", "%"))
            }
            FilterOp::HasSuffix | FilterOp::HasSuffixCi => {
                self.like_expr(self.as_text(column), op == FilterOp::HasSuffixCi, false, pattern("%", ""))
            }
        })
    }

    pub fn where_clause(self, filters: &[Filter], columns: &[String]) -> String {
        let conds: Vec<String> = filters
            .iter()
            .filter_map(|f| self.filter_condition(f, columns))
            .collect();
        if conds.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", conds.join(" AND "))
        }
    }

    /// The data view's SELECT for one page.
    pub fn select_query(self, req: &BrowseRequest, all_columns: &[String]) -> String {
        let cols = if req.columns.is_empty() {
            "*".to_string()
        } else {
            req.columns
                .iter()
                .map(|c| self.quote_ident(c))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let mut sql = format!(
            "SELECT {cols} FROM {}{}",
            self.table(&req.table),
            self.where_clause(&req.filters, all_columns)
        );
        if !req.sort.is_empty() {
            let order: Vec<String> = req
                .sort
                .iter()
                .map(|s| format!("{} {}", self.quote_ident(&s.column), if s.descending { "DESC" } else { "ASC" }))
                .collect();
            sql.push_str(&format!(" ORDER BY {}", order.join(", ")));
        }
        if self.is_mssql() {
            // OFFSET … FETCH needs an ORDER BY; without a key, keep the server's order.
            if req.sort.is_empty() {
                sql.push_str(" ORDER BY (SELECT NULL)");
            }
            sql.push_str(&format!(" OFFSET {} ROWS FETCH NEXT {} ROWS ONLY", req.offset, req.limit));
        } else {
            sql.push_str(&format!(" LIMIT {} OFFSET {}", req.limit, req.offset));
        }
        sql
    }

    pub fn count_query(self, table: &TableRef, filters: &[Filter], columns: &[String]) -> String {
        format!(
            "SELECT COUNT(*) FROM {}{}",
            self.table(table),
            self.where_clause(filters, columns)
        )
    }
}

/// A statement inside a script, with its byte range in the script.
#[derive(Clone, Debug, PartialEq)]
pub struct Statement {
    pub range: Range<usize>,
    pub text: String,
}

/// What an engine reads as quotes and comments. A script must be cut, and
/// judged, the way its server reads it: what one engine takes for a string
/// can hold a second statement for another.
#[derive(Clone, Copy, Debug, Default)]
struct Lex {
    /// `\'` stays inside a string.
    backslash: bool,
    /// PostgreSQL's `E'\''`.
    e_strings: bool,
    backtick: bool,
    bracket: bool,
    dollar: bool,
    /// ClickHouse: `# ` and `#!` start comments, and quotes take `\\`.
    clickhouse: bool,
    /// MySQL: `#` and `-- ` (only with a space) start comments, and
    /// `/*! … */` is run, not skipped.
    mysql: bool,
}

impl Lex {
    fn of(kind: DriverKind) -> Self {
        match kind.base() {
            DriverKind::Postgres => Self { e_strings: true, dollar: true, ..Self::default() },
            DriverKind::SqlServer => Self { bracket: true, ..Self::default() },
            DriverKind::Sqlite => Self { backtick: true, bracket: true, ..Self::default() },
            DriverKind::MySql | DriverKind::MariaDb => Self { backslash: true, backtick: true, mysql: true, ..Self::default() },
            DriverKind::ClickHouse => Self { backslash: true, backtick: true, dollar: true, clickhouse: true, ..Self::default() },
            _ => Self::ANY,
        }
    }

    /// For text whose engine is not known, as when it is only laid out.
    const ANY: Self = Self { backslash: true, e_strings: true, backtick: true, bracket: false, dollar: true, clickhouse: false, mysql: false };

    /// The end of the quoted text or comment that starts at `i`, if one does.
    fn skip(self, script: &str, i: usize) -> Option<usize> {
        self.comment(script.as_bytes(), i).or_else(|| self.quoted(script, i))
    }

    fn comment(self, b: &[u8], i: usize) -> Option<usize> {
        match b[i] {
            b'-' if b.get(i + 1) == Some(&b'-') && (!self.mysql || b.get(i + 2).is_none_or(|c| c.is_ascii_whitespace() || c.is_ascii_control())) => Some(skip_line(b, i)),
            b'#' if self.mysql || self.clickhouse && matches!(b.get(i + 1), Some(b' ' | b'!')) => Some(skip_line(b, i)),
            b'/' if b.get(i + 1) == Some(&b'*') && !(self.mysql && (b.get(i + 2) == Some(&b'!') || b[i + 2..].starts_with(b"M!"))) => Some(skip_block_comment(b, i)),
            _ => None,
        }
    }

    fn quoted(self, script: &str, i: usize) -> Option<usize> {
        let b = script.as_bytes();
        let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80;
        match b[i] {
            b'\'' => {
                let e = self.e_strings && i > 0 && matches!(b[i - 1], b'e' | b'E') && (i < 2 || !word(b[i - 2]));
                Some(skip_quoted(b, i, self.backslash || e))
            }
            b'"' => Some(skip_quoted(b, i, self.mysql || self.clickhouse)),
            b'`' if self.backtick => Some(skip_quoted(b, i, self.clickhouse)),
            b'[' if self.bracket => Some(b[i..].iter().position(|c| *c == b']').map_or(b.len(), |p| i + p + 1)),
            // `a$$` is a name.
            b'$' if self.dollar && (i == 0 || !word(b[i - 1])) => Some(skip_dollar(script, i)),
            _ => None,
        }
    }

    fn without_comments(self, mut s: &str) -> &str {
        loop {
            s = s.trim_start();
            match (!s.is_empty()).then(|| self.comment(s.as_bytes(), 0)).flatten() {
                Some(end) => s = &s[end..],
                None => return s,
            }
        }
    }
}

/// Splits a script on top-level `;`, skipping quotes and comments. Empty
/// statements are dropped. MySQL's own client takes `DELIMITER` lines, and
/// dump files use them.
fn split(lex: Lex, script: &str) -> Vec<Statement> {
    let bytes = script.as_bytes();
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    let mut end = ";".to_string();
    let push = |out: &mut Vec<Statement>, from: usize, to: usize| {
        let raw = &script[from..to];
        let trimmed = raw.trim();
        if !trimmed.is_empty() && !lex.without_comments(trimmed).is_empty() {
            let lead = raw.len() - raw.trim_start().len();
            out.push(Statement {
                range: from + lead..from + lead + trimmed.len(),
                text: trimmed.to_string(),
            });
        }
    };
    while i < bytes.len() {
        if lex.mysql && matches!(bytes[i], b'd' | b'D') && lex.without_comments(&script[start..i]).is_empty() {
            let line = skip_line(bytes, i);
            let mut words = script[i..line].split_whitespace();
            if words.next().is_some_and(|w| w.eq_ignore_ascii_case("delimiter")) {
                end = words.next().unwrap_or(";").to_string();
                (i, start) = (line, line);
                continue;
            }
        }
        if bytes[i..].starts_with(end.as_bytes()) {
            push(&mut out, start, i);
            i += end.len();
            start = i;
            continue;
        }
        i = lex.skip(script, i).unwrap_or(i + 1);
    }
    push(&mut out, start, bytes.len());
    out
}

/// [`split_for`] when the engine is not known.
pub fn split_statements(script: &str) -> Vec<Statement> {
    split(Lex::ANY, script)
}

/// The `:name` parameters of a script, in order, each as often as it is
/// used. Quotes, comments, casts (`::int`), `:=` and array slices are not.
pub fn parameters(kind: DriverKind, script: &str) -> Vec<(Range<usize>, String)> {
    let bytes = script.as_bytes();
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80;
    let mut out = vec![];
    let lex = Lex { bracket: kind == DriverKind::SqlServer, ..Lex::of(kind) };
    let (mut i, mut brackets) = (0, 0);
    while i < bytes.len() {
        match bytes[i] {
            _ if lex.skip(script, i).is_some() => i = lex.skip(script, i).unwrap_or(i + 1),
            b'[' => (brackets, i) = (brackets + 1, i + 1),
            b']' => (brackets, i) = ((brackets - 1).max(0), i + 1),
            b':' => {
                let start = i;
                i += 1;
                if bytes.get(i) == Some(&b':') {
                    i += 1;
                    continue;
                }
                let end = i + bytes[i..].iter().take_while(|b| word(**b)).count();
                let name = &script[i..end];
                let joined = start > 0 && (word(bytes[start - 1]) || matches!(bytes[start - 1], b')' | b']'));
                if brackets == 0 && !joined && name.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_') {
                    out.push((start..end, name.to_string()));
                }
                i = end.max(i);
            }
            _ => i += 1,
        }
    }
    out
}

/// The script with each `:name` replaced by what `value` gives for it.
pub fn fill_parameters(kind: DriverKind, script: &str, value: impl Fn(&str) -> String) -> String {
    let mut out = String::new();
    let mut at = 0;
    for (range, name) in parameters(kind, script) {
        out.push_str(&script[at..range.start]);
        out.push_str(&Dialect(kind).typed(&value(&name)));
        at = range.end;
    }
    out + &script[at..]
}

fn skip_quoted(bytes: &[u8], at: usize, backslash: bool) -> usize {
    let q = bytes[at];
    let mut i = at + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' && backslash {
            i += 2;
            continue;
        }
        if bytes[i] == q {
            if bytes.get(i + 1) == Some(&q) {
                i += 2;
                continue;
            }
            return i + 1;
        }
        i += 1;
    }
    bytes.len()
}

fn skip_line(bytes: &[u8], at: usize) -> usize {
    bytes[at..]
        .iter()
        .position(|&b| b == b'\n')
        .map_or(bytes.len(), |p| at + p + 1)
}

fn skip_block_comment(bytes: &[u8], at: usize) -> usize {
    let mut i = at + 2;
    while i + 1 < bytes.len() {
        if bytes[i] == b'*' && bytes[i + 1] == b'/' {
            return i + 2;
        }
        i += 1;
    }
    bytes.len()
}

fn skip_dollar(script: &str, at: usize) -> usize {
    let rest = &script[at + 1..];
    let tag_len = rest
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
        .count();
    if !rest[tag_len..].starts_with('$') || rest.as_bytes().first().is_some_and(u8::is_ascii_digit) {
        return at + 1;
    }
    let tag = &script[at..at + tag_len + 2];
    let body = at + tag.len();
    match script[body..].find(tag) {
        Some(p) => body + p + tag.len(),
        None => script.len(),
    }
}

pub(crate) fn strip_leading_comments(s: &str) -> &str {
    Lex::ANY.without_comments(s)
}

/// The start of a statement on one line, without comments before it.
pub fn short(statement: &str, letters: usize) -> String {
    let mut out: String = strip_leading_comments(statement).split_whitespace().collect::<Vec<_>>().join(" ").chars().take(letters + 1).collect();
    if out.chars().count() > letters {
        out.pop();
        out.push('…');
    }
    out
}

/// Splits a script the way `kind`'s own clients do. SQL Server scripts are
/// cut into batches at `GO` lines first. Inside a batch, semicolons within
/// `BEGIN … END` and `CASE … END` do not split, an `ELSE` stays with its
/// `IF`, and a CREATE/ALTER of a procedure, function or trigger runs to the
/// end of its batch, as SQL Server requires. So does what follows a DECLARE:
/// a variable lives until the end of its batch. In MySQL and SQLite the body
/// of a trigger or procedure stays whole, also without a `DELIMITER`.
pub fn split_for(kind: DriverKind, script: &str) -> Vec<Statement> {
    if kind == DriverKind::Redis {
        return crate::commands::redis_statements(script);
    }
    if kind == DriverKind::MongoDb {
        return crate::mongo_shell::statements(script);
    }
    let lex = Lex::of(kind);
    if kind != DriverKind::SqlServer {
        let mut out = split(lex, script);
        if kind.is_mysql() || kind == DriverKind::Sqlite {
            join_bodies(lex, script, &mut out);
        }
        return out;
    }
    let mut out = Vec::new();
    for batch in go_batches(script) {
        let text = &script[batch.clone()];
        let mut ranges: Vec<Range<usize>> = Vec::new();
        let mut depth = 0i32;
        let mut module = false;
        let mut declared = false;
        for s in split(lex, text) {
            let joins = module || declared || depth > 0 || keyword(lex, &s.text) == "ELSE";
            declared |= keyword(lex, &s.text) == "DECLARE";
            match ranges.last_mut() {
                Some(last) if joins => last.end = s.range.end,
                _ => {
                    module = is_module_definition(lex, &s.text);
                    ranges.push(s.range.clone());
                }
            }
            depth = (depth + block_depth_change(lex, &s.text)).max(0);
        }
        if module {
            if let Some(last) = ranges.last_mut() {
                last.end = last.start + text[last.start..].trim_end().trim_end_matches(';').trim_end().len();
            }
        }
        out.extend(ranges.into_iter().map(|r| {
            let range = batch.start + r.start..batch.start + r.end;
            Statement { text: script[range.clone()].to_string(), range }
        }));
    }
    out
}

/// Puts the statements back together that are one `CREATE TRIGGER`,
/// `PROCEDURE`, `FUNCTION` or `EVENT` with a `BEGIN … END` body.
fn join_bodies(lex: Lex, script: &str, list: &mut Vec<Statement>) {
    let mut out: Vec<Statement> = Vec::with_capacity(list.len());
    let mut depth = 0i32;
    for s in list.drain(..) {
        let joins = depth > 0;
        if joins || makes_body(lex, &s.text) {
            depth = (depth + block_depth_change(lex, &s.text)).max(0);
        }
        match out.last_mut() {
            Some(last) if joins => {
                last.range.end = s.range.end;
                last.text = script[last.range.clone()].to_string();
            }
            _ => out.push(s),
        }
    }
    *list = out;
}

fn makes_body(lex: Lex, sql: &str) -> bool {
    let w = words(lex, sql, false);
    w.first().is_some_and(|w| w == "CREATE")
        && w.iter()
            .take(12)
            .find(|w| matches!(w.as_str(), "TRIGGER" | "PROCEDURE" | "FUNCTION" | "EVENT" | "TABLE" | "VIEW" | "INDEX" | "DATABASE" | "SCHEMA" | "USER"))
            .is_some_and(|w| matches!(w.as_str(), "TRIGGER" | "PROCEDURE" | "FUNCTION" | "EVENT"))
}

/// Net `BEGIN`/`CASE` … `END` nesting a fragment opens.
fn block_depth_change(lex: Lex, sql: &str) -> i32 {
    let w = words(lex, sql, false);
    let mut depth = 0;
    for (i, word) in w.iter().enumerate() {
        let before = i.checked_sub(1).map(|i| w[i].as_str());
        match word.as_str() {
            "BEGIN" => {
                let next = w.get(i + 1).map(String::as_str);
                if !matches!(next, Some("TRAN" | "TRANSACTION" | "DISTRIBUTED" | "DIALOG" | "CONVERSATION")) {
                    depth += 1;
                }
            }
            // MySQL closes these by name: END IF, END CASE.
            "CASE" if before != Some("END") => depth += 1,
            "END" if !matches!(w.get(i + 1).map(String::as_str), Some("IF" | "LOOP" | "WHILE" | "REPEAT")) || !lex.mysql => depth -= 1,
            _ => {}
        }
    }
    depth
}

/// Byte ranges of the batches between `GO` separator lines.
fn go_batches(script: &str) -> Vec<Range<usize>> {
    let mut batches = Vec::new();
    let mut start = 0;
    let mut offset = 0;
    for line in script.split_inclusive('\n') {
        let word = line.trim();
        let is_go = word.len() >= 2
            && word[..2].eq_ignore_ascii_case("go")
            && word[2..].trim().trim_end_matches(';').trim().chars().all(|c| c.is_ascii_digit());
        if is_go && !inside_quote_or_comment(&script[start..offset]) {
            batches.push(start..offset);
            start = offset + line.len();
        }
        offset += line.len();
    }
    batches.push(start..script.len());
    batches
}

/// Whether `text` ends inside a quoted string or block comment.
fn inside_quote_or_comment(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        i = match bytes[i] {
            b'\'' | b'"' | b'[' => {
                let close = if bytes[i] == b'[' { b']' } else { bytes[i] };
                match bytes[i + 1..].iter().position(|&b| b == close) {
                    Some(p) => i + p + 2,
                    None => return true,
                }
            }
            b'-' if bytes.get(i + 1) == Some(&b'-') => skip_line(bytes, i),
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let end = skip_block_comment(bytes, i);
                if end >= bytes.len() && !text.ends_with("*/") {
                    return true;
                }
                end
            }
            _ => i + 1,
        };
    }
    false
}

/// CREATE [OR ALTER] / ALTER of a procedure, function or trigger.
fn is_module_definition(lex: Lex, sql: &str) -> bool {
    let words: Vec<String> = lex
        .without_comments(sql)
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
        .take(4)
        .map(|w| w.to_ascii_uppercase())
        .collect();
    let w: Vec<&str> = words.iter().map(String::as_str).collect();
    let object = match w.as_slice() {
        ["CREATE", "OR", "ALTER", o, ..] => *o,
        ["CREATE" | "ALTER", o, ..] => *o,
        _ => return false,
    };
    matches!(object, "PROC" | "PROCEDURE" | "FUNCTION" | "TRIGGER")
}

/// [`statement_at`] for `kind`'s splitting rules.
pub fn statement_at_for(kind: DriverKind, script: &str, cursor: usize) -> Option<Statement> {
    closest(split_for(kind, script), cursor)
}

/// Statement under the cursor ("Run current"). Falls back to the closest
/// statement before the cursor.
pub fn statement_at(script: &str, cursor: usize) -> Option<Statement> {
    closest(split_statements(script), cursor)
}

fn closest(stmts: Vec<Statement>, cursor: usize) -> Option<Statement> {
    stmts
        .iter()
        .find(|s| cursor >= s.range.start && cursor <= s.range.end + 1)
        .or_else(|| stmts.iter().rev().find(|s| s.range.end <= cursor))
        .or(stmts.first())
        .cloned()
}

/// First keyword of a statement, upper-cased (`SELECT`, `INSERT`, …).
pub fn first_keyword(sql: &str) -> String {
    keyword(Lex::ANY, sql)
}

fn keyword(lex: Lex, sql: &str) -> String {
    lex.without_comments(sql)
        .trim_start_matches('(')
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .find(|w| !w.is_empty())
        .unwrap_or("")
        .to_ascii_uppercase()
}

/// [`is_read_only`] in `kind`'s language: every Redis command line of the
/// script only reads, or every SQL statement does.
pub fn is_read_only_for(kind: DriverKind, script: &str) -> bool {
    match kind {
        DriverKind::Redis => crate::commands::redis_statements(script).iter().all(|s| crate::commands::redis_is_read(&s.text)),
        DriverKind::MongoDb => {
            let statements = crate::mongo_shell::statements(script);
            !statements.is_empty() && statements.iter().all(|s| crate::mongo_shell::is_read(&s.text))
        }
        _ => {
            let lex = Lex::of(kind);
            // Servers can be set up to read `\'` the other way, so both must do.
            only_reads(kind, lex, script) && only_reads(kind, Lex { backslash: !lex.backslash, ..lex }, script)
        }
    }
}

/// [`is_read_only_for`] when the engine is not known.
pub fn is_read_only(sql: &str) -> bool {
    only_reads(DriverKind::Postgres, Lex::ANY, sql)
}

/// Whether `script` is one statement, however the server is set up to read
/// `\'`. Text put into a query (a condition, a query to explain) could
/// otherwise end it and start another, which would run unchecked.
pub fn is_one_statement(kind: DriverKind, script: &str) -> bool {
    let lex = Lex::of(kind);
    split(lex, script).len() == 1 && split(Lex { backslash: !lex.backslash, ..lex }, script).len() == 1
}

/// Whether EXPLAIN can be put before `statement` without running it: one
/// statement that starts as a statement does, not with an option of EXPLAIN
/// itself, such as ANALYZE.
pub fn can_explain(kind: DriverKind, statement: &str) -> bool {
    is_one_statement(kind, statement)
        && matches!(
            keyword(Lex::of(kind), statement).as_str(),
            "SELECT" | "WITH" | "VALUES" | "TABLE" | "INSERT" | "UPDATE" | "DELETE" | "MERGE" | "REPLACE" | "UPSERT" | "CREATE" | "REFRESH" | "FROM"
        )
}

/// True when every statement only reads (SELECT/SHOW/EXPLAIN/…).
fn only_reads(kind: DriverKind, lex: Lex, sql: &str) -> bool {
    let changes = |w: &String| {
        matches!(
            w.as_str(),
            "INSERT" | "UPDATE" | "DELETE" | "MERGE" | "INTO" | "CREATE" | "DROP" | "ALTER" | "TRUNCATE" | "EXEC" | "EXECUTE" | "CALL"
        )
    };
    let stmts = split(lex, sql);
    !stmts.is_empty()
        && stmts.iter().all(|s| {
            // SQL Server needs no `;` between two statements.
            if kind == DriverKind::SqlServer {
                let w = words(lex, &s.text, true);
                let more = |w: &String| changes(w) || matches!(w.as_str(), "GRANT" | "REVOKE" | "DENY" | "BACKUP" | "RESTORE" | "KILL" | "SHUTDOWN" | "DBCC" | "BULK" | "RECONFIGURE" | "ENABLE" | "DISABLE" | "WRITETEXT" | "UPDATETEXT");
                if w.iter().any(more) {
                    return false;
                }
            }
            let kw = keyword(lex, &s.text);
            match kw.as_str() {
                // EXPLAIN ANALYZE runs the statement it explains, and MySQL
                // takes DESCRIBE for EXPLAIN.
                "EXPLAIN" | "DESCRIBE" | "DESC" if words(lex, &s.text, false).iter().any(|w| w == "ANALYZE" || w == "ANALYSE") => {
                    let w = words(lex, &s.text, false);
                    // REPLACE is also a function that only reads.
                    !w.iter().any(changes) && !w.windows(2).any(|p| p[0].starts_with("ANALY") && p[1] == "REPLACE")
                }
                "EXISTS" if kind == DriverKind::ClickHouse => true,
                "SELECT" | "SHOW" | "EXPLAIN" | "DESCRIBE" | "DESC" | "VALUES" | "TABLE" => !words(lex, &s.text, true).iter().any(|w| w == "INTO"),
                "WITH" => !words(lex, &s.text, false)
                    .iter()
                    .any(|w| matches!(w.as_str(), "INSERT" | "UPDATE" | "DELETE" | "MERGE" | "INTO")),
                "PRAGMA" => pragma_reads(&words(lex, &s.text, true), &s.text),
                _ => false,
            }
        })
}

/// `PRAGMA name(value)` sets a value just as `=` does, but for the few that
/// take a table's name.
fn pragma_reads(words: &[String], text: &str) -> bool {
    let name = words.iter().skip(1).last().map(String::as_str).unwrap_or_default();
    if text.contains('=') || matches!(name, "OPTIMIZE" | "WAL_CHECKPOINT" | "INCREMENTAL_VACUUM") {
        return false;
    }
    !text.contains('(')
        || matches!(
            name,
            "TABLE_INFO" | "TABLE_XINFO" | "TABLE_LIST" | "INDEX_LIST" | "INDEX_INFO" | "INDEX_XINFO" | "FOREIGN_KEY_LIST" | "FOREIGN_KEY_CHECK" | "INTEGRITY_CHECK" | "QUICK_CHECK"
        )
}

/// Upper-cased words outside quotes, comments and parentheses.
pub fn top_level_words(sql: &str) -> Vec<String> {
    words(Lex::ANY, sql, true)
}

/// Upper-cased words outside quotes and comments; with `top_only`, also
/// outside parentheses.
fn words(lex: Lex, sql: &str, top_only: bool) -> Vec<String> {
    let bytes = sql.as_bytes();
    let mut words = Vec::new();
    let mut depth = 0i32;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            _ if lex.skip(sql, i).is_some() => i = lex.skip(sql, i).unwrap_or(i + 1),
            b'(' => {
                depth += 1;
                i += 1;
            }
            b')' => {
                depth -= 1;
                i += 1;
            }
            b if b.is_ascii_alphabetic() || b == b'_' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                if depth == 0 || !top_only {
                    words.push(sql[start..i].to_ascii_uppercase());
                }
            }
            _ => i += 1,
        }
    }
    words
}

/// [`apply_auto_limit`] in `kind`'s syntax: SQL Server has no LIMIT, so it
/// gets `SELECT TOP (n)` instead.
pub fn apply_auto_limit_for(kind: DriverKind, stmt: &str, limit: Option<u32>) -> String {
    if kind == DriverKind::MongoDb {
        return crate::mongo_shell::with_limit(stmt, limit);
    }
    if !kind.is_sql() {
        return stmt.to_string();
    }
    if kind != DriverKind::SqlServer {
        return apply_auto_limit(stmt, limit);
    }
    let Some(limit) = limit else {
        return stmt.to_string();
    };
    if first_keyword(stmt) != "SELECT" {
        return stmt.to_string();
    }
    let words = top_level_words(stmt);
    // TOP would bind to the first SELECT of a UNION only, so those are left alone.
    if words.iter().any(|w| matches!(w.as_str(), "TOP" | "OFFSET" | "FETCH" | "INTO" | "FOR" | "UNION" | "EXCEPT" | "INTERSECT")) {
        return stmt.to_string();
    }
    let lead = stmt.len() - strip_leading_comments(stmt).len();
    let body = &stmt[lead..];
    let mut at = lead + "SELECT".len();
    let rest = body["SELECT".len()..].trim_start();
    for modifier in ["DISTINCT", "ALL"] {
        if rest.len() >= modifier.len()
            && rest[..modifier.len()].eq_ignore_ascii_case(modifier)
            && !rest[modifier.len()..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
        {
            at = stmt.len() - rest.len() + modifier.len();
        }
    }
    let stmt = stmt.trim_end().trim_end_matches(';');
    format!("{} TOP ({limit}){}", &stmt[..at], &stmt[at..])
}

/// Appends `LIMIT n` to a top-level SELECT that has no LIMIT/FETCH of its
/// own: the editor's row-limit setting.
pub fn apply_auto_limit(stmt: &str, limit: Option<u32>) -> String {
    let Some(limit) = limit else {
        return stmt.to_string();
    };
    if first_keyword(stmt) != "SELECT" {
        return stmt.to_string();
    }
    let words = top_level_words(stmt);
    if words.iter().any(|w| matches!(w.as_str(), "LIMIT" | "FETCH" | "INTO" | "FOR")) {
        return stmt.to_string();
    }
    format!("{} LIMIT {limit}", stmt.trim_end().trim_end_matches(';'))
}

const CLAUSES: [&str; 22] = [
    "SELECT", "FROM", "WHERE", "GROUP BY", "ORDER BY", "HAVING", "LIMIT", "OFFSET", "UNION ALL", "UNION",
    "LEFT JOIN", "RIGHT JOIN", "INNER JOIN", "FULL JOIN", "CROSS JOIN", "JOIN", "VALUES", "SET", "INSERT INTO",
    "UPDATE", "DELETE FROM", "RETURNING",
];

const KEYWORDS: [&str; 40] = [
    "select", "from", "where", "and", "or", "not", "null", "is", "in", "as", "on", "join", "left", "right",
    "inner", "outer", "full", "cross", "group", "by", "order", "having", "limit", "offset", "union", "all",
    "distinct", "insert", "into", "values", "update", "set", "delete", "asc", "desc", "case", "when", "then",
    "else", "end",
];

/// "Beautify": upper-cases keywords and starts each major clause on its own line.
pub fn format_sql(sql: &str) -> String {
    split_statements(sql)
        .iter()
        .map(|s| format!("{};", format_statement(&s.text)))
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn format_statement(sql: &str) -> String {
    let tokens = tokenize(&minify_statement(sql));
    let mut out = String::new();
    let mut depth = 0i32;
    let mut i = 0;
    while i < tokens.len() {
        let tok = &tokens[i];
        let upper = tok.to_ascii_uppercase();
        let two = tokens
            .get(i + 2)
            .map(|t| format!("{upper} {}", t.to_ascii_uppercase()))
            .filter(|_| tokens.get(i + 1).is_some_and(|t| t == " "));
        let clause = two
            .as_deref()
            .filter(|t| CLAUSES.contains(t))
            .map(|t| (t.to_string(), 3))
            .or_else(|| CLAUSES.contains(&upper.as_str()).then(|| (upper.clone(), 1)));
        match clause {
            Some((kw, len)) if depth == 0 => {
                let trimmed = out.trim_end().len();
                out.truncate(trimmed);
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&kw);
                out.push_str("\n  ");
                i += len;
                if tokens.get(i).is_some_and(|t| t == " ") {
                    i += 1;
                }
                continue;
            }
            _ => {}
        }
        match tok.as_str() {
            "(" => depth += 1,
            ")" => depth -= 1,
            "," if depth == 0 => {
                out.push_str(",\n  ");
                i += 1;
                if tokens.get(i).is_some_and(|t| t == " ") {
                    i += 1;
                }
                continue;
            }
            _ => {}
        }
        if KEYWORDS.contains(&tok.to_ascii_lowercase().as_str()) {
            out.push_str(&upper);
        } else {
            out.push_str(tok);
        }
        i += 1;
    }
    out.trim().to_string()
}

/// "Uglify": collapses whitespace and comments onto one line.
pub fn minify_sql(sql: &str) -> String {
    split_statements(sql)
        .iter()
        .map(|s| format!("{};", minify_statement(&s.text)))
        .collect::<Vec<_>>()
        .join(" ")
}

fn minify_statement(sql: &str) -> String {
    let mut out = String::new();
    for tok in tokenize(sql) {
        if tok.starts_with("--") || tok.starts_with("/*") {
            continue;
        }
        if tok.trim().is_empty() {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
        } else {
            out.push_str(&tok);
        }
    }
    out.trim().to_string()
}

/// Words, quoted strings, comments, whitespace runs and single punctuation.
fn tokenize(sql: &str) -> Vec<String> {
    let bytes = sql.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        i = match bytes[i] {
            b'\'' | b'"' | b'`' => skip_quoted(bytes, i, bytes[i] == b'\''),
            b'-' if bytes.get(i + 1) == Some(&b'-') => skip_line(bytes, i),
            b'/' if bytes.get(i + 1) == Some(&b'*') => skip_block_comment(bytes, i),
            b'$' => skip_dollar(sql, i).max(i + 1),
            b if b.is_ascii_whitespace() => {
                let mut j = i;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                j
            }
            b if b.is_ascii_alphanumeric() || b == b'_' || b >= 0x80 => {
                let mut j = i;
                while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_' || bytes[j] >= 0x80 || bytes[j] == b'.') {
                    j += 1;
                }
                j
            }
            _ => i + 1,
        };
        let tok = &sql[start..i];
        out.push(if tok.trim().is_empty() { " ".to_string() } else { tok.to_string() });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::query::Sort;

    #[test]
    fn a_second_statement_does_not_hide() {
        use DriverKind::*;
        // Each server here runs the DROP.
        for (kind, sql) in [
            (Postgres, r"SELECT 'C:\'; DROP TABLE t; --'"),
            (Postgres, "SELECT 5 # 1; DROP TABLE t"),
            (Postgres, "SELECT 1 AS a$$; DROP TABLE t; --$$"),
            (Postgres, "SELECT 1 AS \"a\\\"; DROP TABLE t; --\""),
            (Sqlite, r"SELECT 'C:\'; DROP TABLE t; --'"),
            (Sqlite, "SELECT 1 AS [a'b]; DROP TABLE t; --'"),
            (Sqlite, "SELECT 1 AS $$; DROP TABLE t; --$$"),
            (SqlServer, "SELECT 1 AS [a'b]; DROP TABLE t; --'"),
            (SqlServer, "SELECT 1 DROP TABLE t"),
            (SqlServer, "SELECT 1\nEXEC sp_who"),
            (MySql, "SELECT 5--1; DROP TABLE t"),
            (MySql, "SELECT 1 AS $$; DROP TABLE t; -- $$"),
            (MySql, r#"SELECT "\\"; DROP TABLE t; -- ""#),
            (MySql, r"SELECT '\'; DROP TABLE t; -- '"),
            (MySql, "SELECT 1 /*! INTO OUTFILE '/tmp/x' */"),
            (MySql, "/*!50000 DROP TABLE t */"),
            (Sqlite, "PRAGMA user_version(3)"),
        ] {
            assert!(!is_read_only_for(kind, sql), "{kind:?}: {sql}");
        }
        for (kind, sql) in [
            (Postgres, r"SELECT data #>> '{a}', E'it\'s; fine' FROM t"),
            (Postgres, "SELECT $a$ ; DROP TABLE t $a$"),
            (MySql, r"SELECT 'it''s; fine', `a;b` FROM t # ; drop"),
            (SqlServer, "SELECT [delete], 'drop; it' FROM [a;b] -- drop"),
            (Sqlite, "PRAGMA table_info('t')"),
            (Sqlite, "PRAGMA main.journal_mode"),
        ] {
            assert!(is_read_only_for(kind, sql), "{kind:?}: {sql}");
        }
        assert_eq!(split_for(Postgres, r"SELECT 'C:\'; SELECT a #> b; SELECT 3").len(), 3);
    }

    #[test]
    fn bodies_of_triggers_and_procedures_stay_whole() {
        use DriverKind::*;
        let texts = |kind, sql: &str| split_for(kind, sql).into_iter().map(|s| s.text).collect::<Vec<_>>();
        let trigger = "CREATE TRIGGER a AFTER INSERT ON t BEGIN INSERT INTO l VALUES (CASE WHEN 1 THEN 2 END); DELETE FROM x; END";
        assert_eq!(texts(Sqlite, &format!("BEGIN; {trigger}; SELECT 1; COMMIT")), ["BEGIN", trigger, "SELECT 1", "COMMIT"]);
        let procedure = "CREATE DEFINER=`a;`@`%` PROCEDURE p()\nBEGIN\n  IF x THEN SET a = 1; END IF;\n  CASE a WHEN 1 THEN SELECT 1; END CASE;\n  WHILE a DO SET a = 0; END WHILE;\nEND";
        assert_eq!(texts(MySql, &format!("{procedure};\nSELECT 2")), [procedure, "SELECT 2"]);
        let dump = format!("DELIMITER ;;\n/*!50003 {procedure} */;;\nDELIMITER ;\nSELECT 2; select delimiter from t");
        assert_eq!(texts(MySql, &dump), [format!("/*!50003 {procedure} */"), "SELECT 2".into(), "select delimiter from t".into()]);
        let old = "/*!50003 CREATE*/ /*!50017 DEFINER=`root`@`%`*/ /*!50003 TRIGGER a BEFORE INSERT ON t FOR EACH ROW BEGIN SET NEW.a = 1; END */";
        assert_eq!(texts(MariaDb, &format!("{old}; SELECT 1")), [old, "SELECT 1"]);
        assert_eq!(texts(MySql, "CREATE TABLE a (event int); CREATE EVENT e ON SCHEDULE EVERY 1 DAY DO SELECT 1; SELECT 2").len(), 3);
    }

    #[test]
    fn parameters_are_found_and_filled() {
        let names = |kind, sql: &str| parameters(kind, sql).into_iter().map(|p| p.1).collect::<Vec<_>>();
        let pg = DriverKind::Postgres;
        assert_eq!(names(pg, "select * from t where a = :a and b>=:b_2 or c = :a"), ["a", "b_2", "a"]);
        assert!(names(pg, "select a::int, ':x', \":y\", arr[1:n], arr[:n], arr[i :n] -- :z\n, /* :w */ $$ :v $$").is_empty());
        assert_eq!(names(pg, "select data #>> '{a}', :q::date"), ["q"]);
        assert!(names(DriverKind::MySql, "set @a := 1; # :b\nselect 1").is_empty());
        assert!(names(DriverKind::SqlServer, "select [a :b] from t").is_empty());
        let fill = |kind, sql: &str, v: &str| fill_parameters(kind, sql, |_| v.to_string());
        assert_eq!(fill(pg, "a = :x and b < 5-:x;", "-3"), "a = (-3) and b < 5-(-3);");
        assert_eq!(fill(pg, "a = :x", "O'Hara; drop table t"), "a = 'O''Hara; drop table t'");
        assert_eq!(fill(pg, "a = :x", "007"), "a = '007'");
        assert_eq!(fill(pg, "a = :x", "'12'"), "a = '12'");
        assert_eq!(fill(pg, "a = :x", "12.50"), "a = 12.50");
        assert_eq!(fill(pg, "a is :x", "null"), "a is NULL");
        assert_eq!(fill(DriverKind::MySql, "a = :x", "a\\'b"), "a = 'a\\\\''b'");
        assert_eq!(fill(DriverKind::SqlServer, "é = :naïve, 1", ""), "é = N'', 1");
    }

    #[test]
    fn splits_respecting_quotes_comments_and_dollars() {
        let script = "select ';' as a; -- c;\n/* x; */ select 2;\nCREATE FUNCTION f() RETURNS int AS $$ select 1; $$ LANGUAGE sql;  ";
        let s: Vec<String> = split_statements(script).into_iter().map(|s| s.text).collect();
        assert_eq!(
            s,
            vec![
                "select ';' as a",
                "-- c;\n/* x; */ select 2",
                "CREATE FUNCTION f() RETURNS int AS $$ select 1; $$ LANGUAGE sql"
            ]
        );
        assert!(split_statements("-- only a comment").is_empty());
    }

    #[test]
    fn statement_under_cursor() {
        let script = "select 1;\nselect 2;";
        assert_eq!(statement_at(script, 12).unwrap().text, "select 2");
        assert_eq!(statement_at(script, 3).unwrap().text, "select 1");
        assert_eq!(statement_at(script, 9).unwrap().text, "select 1");
    }

    #[test]
    fn text_put_into_a_query_cannot_add_a_statement() {
        let pg = DriverKind::Postgres;
        for one in ["select * from t where (a = ';') limit 5", "select 1;", "select $$ ; $$"] {
            assert!(is_one_statement(pg, one), "{one}");
        }
        for more in ["select * from t where (1=1); delete from t; --) limit 5", "", r"select '\'; delete from t; -- '"] {
            assert!(!is_one_statement(pg, more), "{more}");
        }
        for fine in ["select 1", "(select 1) union (select 2)", "/* x */ delete from t", "with a as (select 1) select * from a"] {
            assert!(can_explain(pg, fine), "{fine}");
        }
        for not in ["analyze delete from t", "(analyze) delete from t", "(verbose, analyze) delete from t", "verbose delete from t", "select 1; delete from t", "explain select 1"] {
            assert!(!can_explain(pg, not), "{not}");
        }
    }

    #[test]
    fn read_only_detection() {
        assert!(is_read_only("SELECT * FROM t"));
        assert!(is_read_only("/* hi */ show tables; explain select 1"));
        assert!(is_read_only("with a as (select 1) select * from a"));
        assert!(!is_read_only("with a as (delete from t returning *) select * from a"));
        assert!(!is_read_only("select 1; delete from t"));
        assert!(!is_read_only("select * into x from t"));
        assert!(!is_read_only("PRAGMA user_version = 3"));
        assert!(is_read_only("explain analyze select * from t"));
        assert!(!is_read_only("EXPLAIN ANALYZE DELETE FROM t"));
        assert!(!is_read_only("explain (analyze, buffers) update t set a = 1"));
        assert!(!is_read_only("DESC ANALYZE DELETE FROM t"));
        assert!(!is_read_only("explain analyze replace t select * from u"));
        assert!(is_read_only("explain analyze select replace(a, 'x', 'y') from t"));
        assert!(is_read_only("describe t"));
        assert!(!is_read_only(""));
    }

    #[test]
    fn auto_limit() {
        assert_eq!(apply_auto_limit("select * from t;", Some(300)), "select * from t LIMIT 300");
        assert_eq!(apply_auto_limit("select * from t limit 5", Some(300)), "select * from t limit 5");
        assert_eq!(
            apply_auto_limit("select * from (select 1 limit 1) x", Some(10)),
            "select * from (select 1 limit 1) x LIMIT 10"
        );
        assert_eq!(apply_auto_limit("update t set a=1", Some(10)), "update t set a=1");
        assert_eq!(apply_auto_limit("select 1", None), "select 1");
    }

    #[test]
    fn filters_to_sql() {
        let pg = Dialect(DriverKind::Postgres);
        let my = Dialect(DriverKind::MySql);
        let f = |column: &str, op, value: &str| Filter {
            column: column.into(),
            op,
            value: value.into(),
            enabled: true,
        };
        assert_eq!(pg.filter_condition(&f("id", FilterOp::Eq, "5"), &[]).unwrap(), r#""id" = '5'"#);
        assert_eq!(
            pg.filter_condition(&f("id", FilterOp::In, "1, 2,3"), &[]).unwrap(),
            r#""id" IN ('1', '2', '3')"#
        );
        assert_eq!(
            pg.filter_condition(&f("n", FilterOp::Between, "1 and 9"), &[]).unwrap(),
            r#""n" BETWEEN '1' AND '9'"#
        );
        assert_eq!(
            pg.filter_condition(&f("name", FilterOp::ContainsCi, "o'k"), &[]).unwrap(),
            r#""name"::TEXT ILIKE '%o''k%'"#
        );
        assert_eq!(
            my.filter_condition(&f("name", FilterOp::HasPrefix, r"a\b"), &[]).unwrap(),
            r"`name` LIKE 'a\\b%'"
        );
        assert_eq!(
            my.filter_condition(&f(ANY_COLUMN, FilterOp::Contains, "x"), &["a".into(), "b".into()]).unwrap(),
            "(`a` LIKE '%x%' OR `b` LIKE '%x%')"
        );
        assert_eq!(pg.filter_condition(&f(RAW_SQL, FilterOp::Eq, "a > 1"), &[]).unwrap(), "(a > 1)");
        assert_eq!(pg.filter_condition(&f("a", FilterOp::IsNull, ""), &[]).unwrap(), r#""a" IS NULL"#);
        let mut off = f("a", FilterOp::Eq, "1");
        off.enabled = false;
        assert_eq!(pg.filter_condition(&off, &[]), None);
    }

    #[test]
    fn select_page() {
        let req = BrowseRequest {
            table: TableRef::new(Some("public"), "users"),
            filters: vec![Filter { column: "age".into(), op: FilterOp::Gt, value: "3".into(), enabled: true }],
            sort: vec![Sort { column: "id".into(), descending: true }],
            limit: 300,
            offset: 600,
            columns: vec![],
        };
        assert_eq!(
            Dialect(DriverKind::Postgres).select_query(&req, &[]),
            r#"SELECT * FROM "public"."users" WHERE "age" > '3' ORDER BY "id" DESC LIMIT 300 OFFSET 600"#
        );
    }

    #[test]
    fn sql_server() {
        let ms = Dialect(DriverKind::SqlServer);
        assert_eq!(ms.quote_ident("we]ird"), "[we]]ird]");
        assert_eq!(ms.literal(&Value::Text("Zoë's".into())), "N'Zoë''s'");
        assert_eq!(ms.literal(&Value::Bool(true)), "1");
        assert_eq!(ms.literal(&Value::Bytes(vec![1, 255])), "0x01FF");
        let mut req = BrowseRequest {
            table: TableRef::new(Some("dbo"), "users"),
            filters: vec![Filter { column: ANY_COLUMN.into(), op: FilterOp::Contains, value: "x".into(), enabled: true }],
            sort: vec![],
            limit: 50,
            offset: 100,
            columns: vec![],
        };
        assert_eq!(
            ms.select_query(&req, &["name".into()]),
            "SELECT * FROM [dbo].[users] WHERE (CAST([name] AS NVARCHAR(MAX)) LIKE N'%x%') ORDER BY (SELECT NULL) OFFSET 100 ROWS FETCH NEXT 50 ROWS ONLY"
        );
        req.filters.clear();
        req.sort = vec![Sort { column: "id".into(), descending: false }];
        assert_eq!(ms.select_query(&req, &[]), "SELECT * FROM [dbo].[users] ORDER BY [id] ASC OFFSET 100 ROWS FETCH NEXT 50 ROWS ONLY");

        let k = DriverKind::SqlServer;
        assert_eq!(apply_auto_limit_for(k, "select * from t;", Some(300)), "select TOP (300) * from t");
        assert_eq!(apply_auto_limit_for(k, "SELECT DISTINCT a FROM t", Some(5)), "SELECT DISTINCT TOP (5) a FROM t");
        assert_eq!(apply_auto_limit_for(k, "-- hi\nSELECT a FROM t", Some(5)), "-- hi\nSELECT TOP (5) a FROM t");
        assert_eq!(apply_auto_limit_for(k, "select top 3 * from t", Some(5)), "select top 3 * from t");
        assert_eq!(apply_auto_limit_for(k, "select a from t order by a offset 0 rows", Some(5)), "select a from t order by a offset 0 rows");
        assert_eq!(apply_auto_limit_for(k, "select 1 union select 2", Some(5)), "select 1 union select 2");
        assert_eq!(apply_auto_limit_for(k, "select 1", None), "select 1");
    }

    #[test]
    fn sql_server_batches() {
        let k = DriverKind::SqlServer;
        let script = "CREATE TABLE t (id int);\nGO\nCREATE PROCEDURE p AS\nBEGIN\n  SELECT 1;\n  SELECT 2;\nEND;\ngo\nEXEC p; SELECT 'GO';\nGO 2\nselect 3";
        let s: Vec<String> = split_for(k, script).into_iter().map(|s| s.text).collect();
        assert_eq!(s, vec![
            "CREATE TABLE t (id int)",
            "CREATE PROCEDURE p AS\nBEGIN\n  SELECT 1;\n  SELECT 2;\nEND",
            "EXEC p",
            "SELECT 'GO'",
            "select 3",
        ]);
        let blocks = "IF DB_ID('x') IS NOT NULL BEGIN ALTER DATABASE x SET OFFLINE; DROP DATABASE x; END; CREATE DATABASE x;\n\
                      BEGIN TRANSACTION; UPDATE t SET a = CASE WHEN b = 1 THEN 2 END; COMMIT;\n\
                      IF 1 = 1 SELECT 1; ELSE SELECT 2;";
        let s2: Vec<String> = split_for(k, blocks).into_iter().map(|s| s.text).collect();
        assert_eq!(s2, vec![
            "IF DB_ID('x') IS NOT NULL BEGIN ALTER DATABASE x SET OFFLINE; DROP DATABASE x; END",
            "CREATE DATABASE x",
            "BEGIN TRANSACTION",
            "UPDATE t SET a = CASE WHEN b = 1 THEN 2 END",
            "COMMIT",
            "IF 1 = 1 SELECT 1; ELSE SELECT 2",
        ]);
        // Ranges point into the original script.
        for st in split_for(k, script) {
            assert_eq!(&script[st.range.clone()], st.text);
        }
        // GO inside a string or comment is not a separator.
        let quoted = "SELECT 'a\nGO\nb'; /* x\nGO\n*/ SELECT 2";
        assert_eq!(split_for(k, quoted).len(), 2);
        assert_eq!(statement_at_for(k, script, script.find("SELECT 2").unwrap()).unwrap().text, s[1]);
        // Other engines keep plain splitting.
        assert_eq!(split_for(DriverKind::Postgres, "select 1; select 2").len(), 2);
    }

    #[test]
    fn literals() {
        let pg = Dialect(DriverKind::Postgres);
        assert_eq!(pg.literal(&Value::Bytes(vec![1, 255])), r"'\x01FF'");
        assert_eq!(Dialect(DriverKind::Sqlite).literal(&Value::Bytes(vec![1])), "X'01'");
        assert_eq!(pg.quote_ident(r#"we"ird"#), r#""we""ird""#);
    }

    #[test]
    fn beautify_and_uglify() {
        assert_eq!(
            format_sql("select a, b from t where a = 1 order by b"),
            "SELECT\n  a,\n  b\nFROM\n  t\nWHERE\n  a = 1\nORDER BY\n  b;"
        );
        assert_eq!(minify_sql("select  a,\n  b -- c\nfrom t;"), "select a, b from t;");
    }
}
