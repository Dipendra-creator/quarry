//! Limits on what AI tools may see: hidden connections, a client restricted
//! to some connections ([`Scope`]), and private columns.
//!
//! Private columns are easy to keep out of the row tools, which name their
//! columns. `run_sql` takes any text, so on a connection with private columns
//! [`check_sql`] works the other way round: a script runs only when every
//! part of it is recognized as safe. It is parsed; only SELECTs over base
//! tables pass, no name of a private column may appear anywhere (not even in
//! a string or a comment), tables that have one cannot be read with `*`, as a
//! whole row or with renamed columns, and only known built-in functions may be
//! called. What then runs is the parsed query printed back, not the original
//! text, so the server cannot read it differently than the check did.

use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;

use anyhow::{Result, bail};
use quarry_core::{AiAccess, ConnectionConfig, DriverKind, ItemKind, Session, TableRef, TableStructure};
use sqlparser::ast::{
    Expr, Function, FunctionArg, FunctionArgExpr, FunctionArguments, Ident, ObjectName, Query, Select, SelectFlavor, SelectItem, SetExpr,
    Statement, TableFactor, Value as SqlValue, ValueWithSpan, Visit as _, Visitor,
};
use sqlparser::dialect::{Dialect, MsSqlDialect, MySqlDialect, PostgreSqlDialect, SQLiteDialect};
use sqlparser::parser::Parser;

/// The connections one client may use. `quarry-mcp --only dev` makes one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scope(Option<Vec<String>>);

impl Scope {
    /// Every connection that is not hidden from AI tools.
    pub fn all() -> Self {
        Self(None)
    }

    /// Only the connections with these ids or names.
    pub fn only(names: Vec<String>) -> Self {
        Self(Some(names))
    }

    pub fn is_limited(&self) -> bool {
        self.0.is_some()
    }

    pub fn names(&self) -> Option<&[String]> {
        self.0.as_deref()
    }

    pub fn includes(&self, c: &ConnectionConfig) -> bool {
        match &self.0 {
            None => true,
            Some(names) => names.iter().any(|n| *n == c.id || n.eq_ignore_ascii_case(&c.display_name())),
        }
    }
}

/// Schemas whose tables describe the database itself. Statistics there can
/// hold sample values of any column.
const SYSTEM_SCHEMAS: &[&str] = &[
    "pg_catalog", "information_schema", "pg_toast", "sys", "mysql", "performance_schema", "metrics_schema", "crdb_internal", "pg_extension",
    "system",
];

/// The structure of `table`, if AI tools may read it on a connection with
/// private columns: a base table (a view can rename or combine columns, so
/// what it shows cannot be told from its name) outside the system schemas.
pub async fn readable_table(s: &Session, table: &TableRef) -> Result<TableStructure> {
    if let Some(schema) = &table.schema {
        if SYSTEM_SCHEMAS.contains(&schema.to_lowercase().as_str()) {
            bail!("this connection has private columns, so tools cannot read the system schema {schema}");
        }
    }
    // It holds old values of every column, private ones too.
    if quarry_core::versions::is_own(table) {
        bail!("this connection has private columns, so tools cannot read the change history kept in {}", table.qualified());
    }
    let items = s.list_items(table.schema.as_deref()).await?;
    let found: Vec<_> = items.iter().filter(|i| i.kind.has_rows() && i.table.name.eq_ignore_ascii_case(&table.name)).collect();
    match found.as_slice() {
        [] => bail!("no table {} on this connection", table.qualified()),
        [one] if matches!(one.kind, ItemKind::Table | ItemKind::Collection) => {
            // MySQL lists items without their database; keep the one asked for.
            let schema = one.table.schema.clone().or_else(|| table.schema.clone());
            s.structure(&TableRef::new(schema.as_deref(), &one.table.name)).await
        }
        [_] => bail!(
            "{} is a view. This connection has private columns, and a view can show them under another name, so tools read base tables only",
            table.qualified()
        ),
        _ => bail!("{} names more than one table when case is ignored, so tools cannot read it here", table.qualified()),
    }
}

/// Refuses a filter, a sort, a value or any other mention of a private column.
pub fn ensure_not_private(access: &AiAccess, table: &TableRef, column: &str) -> Result<()> {
    // A MongoDB path into a private field is private too.
    let top = column.split('.').next().unwrap_or(column);
    if access.is_private(table, column) || access.is_private(table, top) {
        bail!("{column} is a private column: AI tools can neither read nor use it");
    }
    Ok(())
}

/// Checks a script for a connection with private columns and returns the
/// statements to run in its place.
pub async fn check_sql(s: &Session, access: &AiAccess, script: &str) -> Result<Vec<String>> {
    let private = access.column_names();
    let statements = parse(s.kind(), &private, script)?;
    let mut out = Vec::new();
    for (statement, text) in statements {
        check_statement(s, access, &statement).await?;
        out.push(text);
    }
    Ok(out)
}

/// The statements of a script, each with the text to run for it.
fn parse(kind: DriverKind, private: &[String], script: &str) -> Result<Vec<(Statement, String)>> {
    lexical(private, script)?;
    let dialect: Box<dyn Dialect> = match kind.base() {
        DriverKind::Postgres => Box::new(PostgreSqlDialect {}),
        DriverKind::MySql | DriverKind::MariaDb => Box::new(MySqlDialect {}),
        DriverKind::Sqlite => Box::new(SQLiteDialect {}),
        DriverKind::SqlServer => Box::new(MsSqlDialect {}),
        _ => bail!("this connection has private columns, so tools cannot run commands here; use select_rows, count_rows and describe_table"),
    };
    let statements = Parser::parse_sql(&*dialect, script)
        .map_err(|e| anyhow::anyhow!("this connection has private columns, so a query must be understood before it runs, and this one was not: {e}"))?;
    if statements.is_empty() {
        bail!("no statement to run");
    }
    let mut out = Vec::new();
    for statement in statements {
        let text = statement.to_string();
        // Printed back differently than it was read: what was checked must be what runs.
        match Parser::parse_sql(&*dialect, &text) {
            Ok(again) if again.len() == 1 && again[0].to_string() == text => {}
            _ => bail!("this query cannot be checked for private columns; write it in a simpler form"),
        }
        lexical(private, &text)?;
        out.push((statement, text));
    }
    Ok(out)
}

/// Checks on the raw text: no private name anywhere, and none of the
/// spellings that servers read differently than a parser does.
fn lexical(private: &[String], text: &str) -> Result<()> {
    let lower = text.to_lowercase();
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let words: HashSet<&str> = lower.split(|c| !word(c)).collect();
    for name in private {
        if words.contains(name.as_str()) || (!name.chars().all(word) && lower.contains(name.as_str())) {
            bail!("{name} is a private column: AI tools can neither read nor use it, so a query may not mention it");
        }
    }
    let squeezed: String = lower.split_whitespace().collect::<Vec<_>>().join(" ");
    for (found, what) in [
        (text.contains('\\'), "backslashes"),
        (text.contains("/*!") || lower.contains("/*m!"), "executable comments"),
        (squeezed.contains("u&\"") || squeezed.contains("u&'"), "Unicode escapes"),
        (text.contains('\0'), "NUL characters"),
        (words.contains("natural"), "NATURAL joins (join with ON)"),
    ] {
        if found {
            bail!("this connection has private columns, so queries may not use {what}");
        }
    }
    Ok(())
}

fn ident_of(name: &ObjectName) -> Option<Vec<String>> {
    name.0.iter().map(|p| p.as_ident().map(|i| i.value.clone())).collect()
}

/// First pass: what the statement refers to, and shapes that are never allowed.
#[derive(Default)]
struct Collect {
    relations: Vec<Vec<String>>,
    /// Alias → the relation it stands for, for base tables.
    aliases: Vec<(String, Vec<String>, bool)>,
    ctes: HashSet<String>,
    /// Column names the statement itself introduces.
    declared: HashSet<String>,
    statements: usize,
}

type Refusal = ControlFlow<String>;

fn refuse(why: impl Into<String>) -> Refusal {
    ControlFlow::Break(why.into())
}

impl Visitor for Collect {
    type Break = String;

    fn pre_visit_statement(&mut self, st: &Statement) -> Refusal {
        self.statements += 1;
        if self.statements > 1 || !matches!(st, Statement::Query(_)) {
            return refuse("only SELECT queries can run. To change rows use insert_row, update_row or delete_rows; for anything else ask the user");
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_ident(&mut self, ident: &Ident) -> Refusal {
        // Servers may match names ignoring accents: é would reach e.
        if !ident.value.is_ascii() {
            return refuse(format!("names with non-ASCII letters ({}) cannot be used", ident.value));
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_value(&mut self, v: &ValueWithSpan) -> Refusal {
        match &v.value {
            // MySQL reads "x" as a name when ANSI_QUOTES is on.
            SqlValue::DoubleQuotedString(s) if !s.is_ascii() => refuse("double-quoted text with non-ASCII letters cannot be used; quote text with '…'"),
            SqlValue::Placeholder(p) => refuse(format!("parameters ({p}) cannot be used")),
            _ => ControlFlow::Continue(()),
        }
    }

    fn pre_visit_query(&mut self, q: &Query) -> Refusal {
        if !q.pipe_operators.is_empty() || q.settings.is_some() || q.format_clause.is_some() {
            return refuse("this form of query cannot be used");
        }
        for cte in q.with.iter().flat_map(|w| &w.cte_tables) {
            let name = cte.alias.name.value.to_lowercase();
            if ["pg_", "sys", "sqlite_"].iter().any(|p| name.starts_with(p)) {
                return refuse(format!("rename the WITH query {name}: names like it belong to the system"));
            }
            self.ctes.insert(name);
            self.declared.extend(cte.alias.columns.iter().map(|c| c.name.value.to_lowercase()));
        }
        set_expr(&q.body)
    }

    fn pre_visit_select(&mut self, s: &Select) -> Refusal {
        if s.into.is_some() || s.flavor != SelectFlavor::Standard || s.value_table_mode.is_some() || !s.lateral_views.is_empty() || s.exclude.is_some() {
            return refuse("this form of SELECT cannot be used");
        }
        for item in &s.projection {
            match item {
                SelectItem::ExprWithAlias { alias, .. } => {
                    self.declared.insert(alias.value.to_lowercase());
                }
                SelectItem::ExprWithAliases { .. } => return refuse("this form of SELECT cannot be used"),
                _ => {}
            }
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_table_factor(&mut self, t: &TableFactor) -> Refusal {
        match t {
            TableFactor::Table { name, alias, args, json_path, with_ordinality, .. } => {
                if args.is_some() || json_path.is_some() || *with_ordinality {
                    return refuse(format!("{name} is not a table: functions cannot be read as tables"));
                }
                let Some(parts) = ident_of(name) else { return refuse(format!("{name} is not a plain table name")) };
                let shown = alias.as_ref().map_or_else(|| parts.last().cloned().unwrap_or_default(), |a| a.name.value.clone());
                let renames = alias.as_ref().is_some_and(|a| !a.columns.is_empty() || a.at.is_some());
                if let Some(a) = alias {
                    self.declared.extend(a.columns.iter().map(|c| c.name.value.to_lowercase()));
                }
                self.aliases.push((shown.to_lowercase(), parts.clone(), renames));
                self.relations.push(parts);
                ControlFlow::Continue(())
            }
            TableFactor::Derived { alias, .. } => {
                if let Some(a) = alias {
                    self.declared.extend(a.columns.iter().map(|c| c.name.value.to_lowercase()));
                }
                ControlFlow::Continue(())
            }
            TableFactor::NestedJoin { alias: None, .. } => ControlFlow::Continue(()),
            _ => refuse("only tables, joins and subqueries can stand in FROM"),
        }
    }

    fn pre_visit_expr(&mut self, e: &Expr) -> Refusal {
        match e {
            Expr::Function(f) => function(f),
            Expr::Lambda(_) | Expr::Prefixed { .. } | Expr::Struct { .. } | Expr::Dictionary(_) | Expr::Map(_) => {
                refuse(format!("{e} cannot be checked for private columns"))
            }
            Expr::BinaryOp { op: op @ sqlparser::ast::BinaryOperator::PGCustomBinaryOperator(_), .. } => refuse(format!("the operator {op} cannot be used")),
            _ => ControlFlow::Continue(()),
        }
    }
}

/// `TABLE x` reads every column, and a write can hide in a WITH.
fn set_expr(e: &SetExpr) -> Refusal {
    match e {
        SetExpr::Select(_) | SetExpr::Query(_) | SetExpr::Values(_) => ControlFlow::Continue(()),
        SetExpr::SetOperation { left, right, .. } => {
            set_expr(left)?;
            set_expr(right)
        }
        _ => refuse("only SELECT queries can run"),
    }
}

/// Built-in functions that work only on the values they are given. Anything
/// else (a function that takes SQL as text, reads a file or belongs to the
/// user) could read a table on its own.
const FUNCTIONS: &[&str] = &[
    // aggregates and windows
    "count", "count_big", "sum", "avg", "min", "max", "total", "stddev", "stddev_pop", "stddev_samp", "stdev", "stdevp", "variance", "var_pop",
    "var_samp", "var", "varp", "std", "median", "mode", "percentile_cont", "percentile_disc", "approx_count_distinct", "corr", "bool_and", "bool_or",
    "every", "string_agg", "group_concat", "array_agg", "json_agg", "jsonb_agg", "json_object_agg", "jsonb_object_agg", "json_arrayagg",
    "json_objectagg", "json_group_array", "json_group_object", "row_number", "rank", "dense_rank", "percent_rank", "cume_dist", "ntile", "lag",
    "lead", "first_value", "last_value", "nth_value", "grouping", "any_value",
    // conditions and conversions
    "coalesce", "nullif", "ifnull", "isnull", "nvl", "iif", "if", "greatest", "least", "cast", "convert", "try_cast", "try_convert", "typeof",
    "choose",
    // numbers
    "abs", "round", "ceil", "ceiling", "floor", "trunc", "truncate", "mod", "power", "pow", "sqrt", "exp", "ln", "log", "log2", "log10", "sign",
    "pi", "random", "rand", "div", "width_bucket", "degrees", "radians", "sin", "cos", "tan", "asin", "acos", "atan", "atan2",
    // text
    "lower", "upper", "length", "len", "char_length", "character_length", "octet_length", "datalength", "trim", "ltrim", "rtrim", "btrim", "substr",
    "substring", "left", "right", "replace", "concat", "concat_ws", "position", "strpos", "instr", "locate", "charindex", "patindex", "lpad", "rpad",
    "repeat", "replicate", "reverse", "split_part", "substring_index", "initcap", "format", "regexp_replace", "regexp_substr", "regexp_like",
    "regexp_match", "ascii", "chr", "char", "translate", "md5", "space", "stuff", "printf",
    // dates
    "now", "current_date", "current_time", "current_timestamp", "localtime", "localtimestamp", "getdate", "getutcdate", "sysdatetime",
    "sysutcdatetime", "curdate", "curtime", "sysdate", "utc_timestamp", "utc_date", "date", "time", "datetime", "julianday", "unixepoch", "strftime",
    "date_trunc", "date_part", "datepart", "datename", "dateadd", "datediff", "datetrunc", "date_add", "date_sub", "adddate", "subdate",
    "timestampdiff", "timestampadd", "date_format", "str_to_date", "from_unixtime", "unix_timestamp", "to_char", "to_date", "to_timestamp",
    "to_number", "age", "extract", "year", "quarter", "month", "week", "day", "hour", "minute", "second", "dayofweek", "dayofmonth", "dayofyear",
    "weekday", "weekofyear", "yearweek", "dayname", "monthname", "last_day", "eomonth", "make_date", "make_interval", "justify_days", "timediff",
    // JSON and arrays, on given values
    "json_extract", "json_unquote", "json_value", "json_query", "json_array", "json_object", "json_build_object", "jsonb_build_object",
    "json_build_array", "jsonb_build_array", "json_array_length", "jsonb_array_length", "json_length", "json_valid", "json_type", "jsonb_typeof",
    "json_extract_path_text", "jsonb_extract_path_text", "json_contains", "array_length", "cardinality", "array_to_string", "array_position",
];

/// Units some engines take as bare words: `DATEDIFF(day, a, b)`.
const DATE_PARTS: &[&str] = &[
    "year", "yy", "yyyy", "quarter", "qq", "month", "mm", "week", "wk", "isowk", "day", "dd", "dayofyear", "weekday", "dw", "hour", "hh", "minute", "mi",
    "second", "ss", "millisecond", "ms", "microsecond",
];

fn function(f: &Function) -> Refusal {
    let name = match ident_of(&f.name).as_deref() {
        Some([one]) => one.to_lowercase(),
        _ => return refuse(format!("the function {} is not one AI tools may call on this connection", f.name)),
    };
    if !FUNCTIONS.contains(&name.as_str()) {
        return refuse(format!("the function {name} is not one AI tools may call on this connection, because it could read private columns by itself"));
    }
    if !matches!(f.parameters, FunctionArguments::None) {
        return refuse(format!("{name} cannot be used in this form"));
    }
    if let FunctionArguments::List(list) = &f.args {
        for a in &list.args {
            let arg = match a {
                FunctionArg::Named { arg, .. } | FunctionArg::ExprNamed { arg, .. } | FunctionArg::Unnamed(arg) => arg,
            };
            match arg {
                FunctionArgExpr::Expr(Expr::Wildcard(_) | Expr::QualifiedWildcard(..))
                | FunctionArgExpr::QualifiedWildcard(_)
                | FunctionArgExpr::WildcardWithOptions(_) => return refuse(format!("{name} cannot take a row")),
                FunctionArgExpr::Wildcard if !matches!(name.as_str(), "count" | "count_big") => return refuse(format!("{name} cannot take a row")),
                _ => {}
            }
        }
    }
    ControlFlow::Continue(())
}

/// Second pass: every name must be a column that may be read.
struct Names {
    /// Aliases and names standing for a base table → its readable columns.
    tables: HashMap<String, HashSet<String>>,
    /// Those of them with private columns.
    protected: HashSet<String>,
    /// Column names allowed anywhere: those of the tables, and new ones.
    known: HashSet<String>,
    /// The user's own functions: PostgreSQL reads `x.f` as `f(x)`.
    functions: HashSet<String>,
}

impl Visitor for Names {
    type Break = String;

    fn pre_visit_select(&mut self, s: &Select) -> Refusal {
        let star = s.projection.iter().any(|i| matches!(i, SelectItem::Wildcard(_) | SelectItem::QualifiedWildcard(..)));
        if star && !self.protected.is_empty() {
            return refuse("a table in this query has private columns, so name the columns you need instead of *");
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_expr(&mut self, e: &Expr) -> Refusal {
        match e {
            Expr::Wildcard(_) | Expr::QualifiedWildcard(..) => refuse("name the columns you need instead of *"),
            Expr::Identifier(i) => {
                let name = i.value.to_lowercase();
                if self.protected.contains(&name) {
                    return refuse(format!("{name} is a table with private columns and cannot be used as a whole row"));
                }
                if self.known.contains(&name) || DATE_PARTS.contains(&name.as_str()) {
                    return ControlFlow::Continue(());
                }
                refuse(format!("{name} is not a column AI tools can use here; see describe_table"))
            }
            Expr::CompoundIdentifier(parts) if parts.len() >= 2 => {
                let (table, column) = (parts[parts.len() - 2].value.to_lowercase(), parts[parts.len() - 1].value.to_lowercase());
                let allowed = match self.tables.get(&table) {
                    Some(columns) => columns.contains(&column),
                    // A subquery's column: its name, or the function an unnamed one comes from.
                    None => !self.functions.contains(&column) && (self.known.contains(&column) || FUNCTIONS.contains(&column.as_str())),
                };
                if allowed {
                    return ControlFlow::Continue(());
                }
                refuse(format!("{table}.{column} is not a column AI tools can use here; see describe_table"))
            }
            _ => ControlFlow::Continue(()),
        }
    }
}

async fn check_statement(s: &Session, access: &AiAccess, statement: &Statement) -> Result<()> {
    let mut seen = Collect::default();
    if let ControlFlow::Break(why) = statement.visit(&mut seen) {
        bail!("this connection has private columns, so queries are limited: {why}.");
    }
    let mut tables: HashMap<Vec<String>, TableStructure> = HashMap::new();
    for parts in &seen.relations {
        if tables.contains_key(parts) || (parts.len() == 1 && seen.ctes.contains(&parts[0].to_lowercase())) {
            continue;
        }
        let structure = match parts.as_slice() {
            [name] => unqualified(s, name).await?,
            [schema, name] => readable_table(s, &TableRef::new(Some(schema), name)).await?,
            _ => bail!("{} names another database; this connection has private columns, so tools stay in the current one", parts.join(".")),
        };
        tables.insert(parts.clone(), structure);
    }
    // A WITH query may not share a name with a table: which one is meant depends on where it stands.
    for cte in &seen.ctes {
        if exists(s, cte).await? {
            bail!("rename the WITH query {cte}: there is a table or view with that name");
        }
    }

    let columns = |t: &TableStructure| -> HashSet<String> {
        t.columns.iter().filter(|c| !access.is_private(&t.table, &c.name)).map(|c| c.name.to_lowercase()).collect()
    };
    let mut names = Names { tables: HashMap::new(), protected: HashSet::new(), known: seen.declared.clone(), functions: HashSet::new() };
    for (shown, parts, renames) in &seen.aliases {
        let Some(t) = tables.get(parts) else { continue };
        let visible = columns(t);
        let private = visible.len() < t.columns.len();
        if private && *renames {
            bail!("{} has private columns, so its columns cannot be renamed in FROM", t.table.qualified());
        }
        names.known.extend(visible.iter().cloned());
        // Renamed columns of an open table are among the declared names.
        let mut readable = visible;
        if *renames {
            readable.extend(seen.declared.iter().cloned());
        }
        // The table's own name too: some servers accept it beside the alias.
        for name in [shown.clone(), t.table.name.to_lowercase()] {
            if private {
                names.protected.insert(name.clone());
            }
            match names.tables.get_mut(&name) {
                Some(have) => have.retain(|c| readable.contains(c)),
                None => {
                    names.tables.insert(name, readable.clone());
                }
            }
        }
    }
    if s.kind().is_postgres() {
        for schema in lookup_schemas(s) {
            let items = s.list_items(schema.as_deref()).await?;
            names.functions.extend(items.into_iter().filter(|i| i.kind == ItemKind::Function).map(|i| i.table.name.to_lowercase()));
        }
        // With a renamed table, `x.f` could mean either.
        if let Some(f) = seen.declared.iter().find(|d| names.functions.contains(*d)) {
            bail!("rename {f} in this query: there is a function with that name");
        }
    }
    if let ControlFlow::Break(why) = statement.visit(&mut names) {
        bail!("this connection has private columns, so queries are limited: {why}.");
    }
    Ok(())
}

/// Schemas an unqualified name is looked up in, in the server's order.
fn lookup_schemas(s: &Session) -> Vec<Option<String>> {
    let first = s.unqualified_schema();
    let mut out = vec![first.clone()];
    if s.kind().is_postgres() && first.as_deref() != Some("public") {
        out.push(Some("public".into()));
    }
    out
}

async fn exists(s: &Session, name: &str) -> Result<bool> {
    for schema in lookup_schemas(s) {
        if s.list_items(schema.as_deref()).await?.iter().any(|i| i.kind.has_rows() && i.table.name.eq_ignore_ascii_case(name)) {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn unqualified(s: &Session, name: &str) -> Result<TableStructure> {
    // The system catalogs come before every other schema.
    if s.kind().is_postgres() && name.to_lowercase().starts_with("pg_") {
        bail!("this connection has private columns, so tools cannot read the system table {name}");
    }
    for schema in lookup_schemas(s) {
        if s.list_items(schema.as_deref()).await?.iter().any(|i| i.kind.has_rows() && i.table.name.eq_ignore_ascii_case(name)) {
            return readable_table(s, &TableRef::new(schema.as_deref(), name)).await;
        }
    }
    bail!("no table {name} on this connection (tools read base tables only here, because it has private columns)")
}
