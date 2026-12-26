//! SQL autocomplete for the query editor: keywords, tables, functions and
//! columns, with `alias.` resolved through the statement's FROM/JOIN.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use anyhow::Result;
use gpui_kit::component::input::{CompletionProvider, Rope, RopeExt as _};
use gpui_kit::{App, Task, Window};
use lsp_types::{CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, CompletionTextEdit, TextEdit};

const KEYWORDS: &[&str] = &[
    "SELECT", "FROM", "WHERE", "AND", "OR", "NOT", "NULL", "IS", "IN", "AS", "ON", "JOIN", "LEFT JOIN", "RIGHT JOIN",
    "INNER JOIN", "FULL JOIN", "CROSS JOIN", "GROUP BY", "ORDER BY", "HAVING", "LIMIT", "OFFSET", "UNION", "UNION ALL",
    "DISTINCT", "INSERT INTO", "VALUES", "UPDATE", "SET", "DELETE FROM", "CREATE TABLE", "CREATE VIEW", "CREATE INDEX",
    "ALTER TABLE", "DROP TABLE", "TRUNCATE", "ASC", "DESC", "CASE", "WHEN", "THEN", "ELSE", "END", "BETWEEN", "LIKE",
    "ILIKE", "EXISTS", "WITH", "RETURNING", "DEFAULT", "PRIMARY KEY", "FOREIGN KEY", "REFERENCES", "INDEX", "UNIQUE",
    "COUNT", "SUM", "AVG", "MIN", "MAX", "COALESCE", "CAST", "NOW()", "CURRENT_TIMESTAMP", "EXPLAIN", "BEGIN", "COMMIT",
    "ROLLBACK", "TRUE", "FALSE",
];

#[derive(Default)]
pub struct Catalog {
    pub tables: Vec<String>,
    /// Schema to prefix completed table names with, when unqualified names
    /// would resolve elsewhere (SQL Server outside the login's default schema).
    pub qualifier: Option<String>,
    pub functions: Vec<String>,
    /// Lower-cased table name → (column, type).
    pub columns: HashMap<String, Vec<(String, String)>>,
    /// Which tables point to which, for joins.
    pub links: Vec<quarry_core::links::Link>,
}

impl Catalog {
    pub fn set(&mut self, items: &[quarry_core::Item], columns: Vec<(String, String, String)>) {
        self.tables = items.iter().filter(|i| i.kind.has_rows()).map(|i| i.name().to_string()).collect();
        self.functions = items
            .iter()
            .filter(|i| matches!(i.kind, quarry_core::ItemKind::Function | quarry_core::ItemKind::Procedure))
            .map(|i| i.name().to_string())
            .collect();
        self.columns.clear();
        for (t, c, ty) in columns {
            self.columns.entry(t.to_lowercase()).or_default().push((c, ty));
        }
    }
}

pub struct SqlCompletion {
    pub catalog: Rc<RefCell<Catalog>>,
    /// Statement boundaries follow the engine (GO batches on SQL Server).
    pub kind: quarry_core::DriverKind,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// The tables a statement names after FROM, JOIN, UPDATE and INTO, in order,
/// each with its alias or else its own name.
fn sources(sql: &str) -> Vec<(String, String)> {
    let words: Vec<&str> = sql
        .split(|c: char| !(is_word(c) || c == '.' || c == '"' || c == '`'))
        .filter(|w| !w.is_empty())
        .collect();
    let mut out = Vec::new();
    for (i, w) in words.iter().enumerate() {
        if !(w.eq_ignore_ascii_case("from") || w.eq_ignore_ascii_case("join") || w.eq_ignore_ascii_case("update") || w.eq_ignore_ascii_case("into")) {
            continue;
        }
        let Some(table) = words.get(i + 1) else { continue };
        let table = table.rsplit('.').next().unwrap_or(table).trim_matches(['"', '`']).to_string();
        let mut j = i + 2;
        if words.get(j).is_some_and(|w| w.eq_ignore_ascii_case("as")) {
            j += 1;
        }
        let alias = words.get(j).filter(|alias| {
            let upper = alias.to_ascii_uppercase();
            !KEYWORDS.iter().any(|k| k.split(' ').next() == Some(upper.as_str())) && !matches!(upper.as_str(), "LEFT" | "RIGHT" | "INNER" | "FULL" | "CROSS" | "USING")
        });
        out.push((table.clone(), alias.map_or(table, |a| a.trim_matches(['"', '`']).to_string())));
    }
    out
}

/// alias (or table name) → table.
fn aliases(sql: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for (table, alias) in sources(sql) {
        map.insert(table.to_lowercase(), table.clone());
        map.insert(alias.to_lowercase(), table);
    }
    map
}

/// A name as it has to be written: quoted only where the engine needs it.
fn written(kind: quarry_core::DriverKind, name: &str) -> String {
    let plain = name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !name.starts_with(|c: char| c.is_ascii_digit());
    // PostgreSQL reads an unquoted name in lower case.
    let as_is = plain && !(kind.is_postgres() && name.chars().any(|c| c.is_ascii_uppercase()));
    if as_is && !KEYWORDS.iter().any(|k| k.eq_ignore_ascii_case(name)) { name.to_string() } else { quarry_core::sql::Dialect(kind).quote_ident(name) }
}

/// A short name for a table that the statement does not use yet: `oi` for
/// `order_items`.
fn alias_for(table: &str, taken: &[(String, String)]) -> String {
    let mut out = String::new();
    let mut before = '_';
    for c in table.chars() {
        if c.is_alphabetic() && (!before.is_alphanumeric() || (c.is_uppercase() && before.is_lowercase())) {
            out.extend(c.to_lowercase());
        }
        before = c;
    }
    if out.is_empty() || KEYWORDS.iter().any(|k| k.eq_ignore_ascii_case(&out)) {
        out = "t".into();
    }
    let free = |a: &str| !taken.iter().any(|(_, x)| x.eq_ignore_ascii_case(a));
    if free(&out) { out } else { (2..).map(|n| format!("{out}{n}")).find(|a| free(a)).unwrap_or_default() }
}

/// After JOIN, the tables that a foreign key links to what is there, with the
/// condition; after ON, the condition. `(shown, inserted, detail)`.
pub fn joins(catalog: &Catalog, kind: quarry_core::DriverKind, before: &str, prefix: &str) -> Vec<(String, String, String)> {
    let last = before.trim_end().rsplit(|c: char| !is_word(c)).next().unwrap_or_default().to_ascii_uppercase();
    if !matches!(last.as_str(), "JOIN" | "ON") {
        return vec![];
    }
    let mut there = sources(before);
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    let on = |a: &str, x: &[String], b: &str, y: &[String]| {
        x.iter().zip(y).map(|(x, y)| format!("{}.{} = {}.{}", written(kind, a), written(kind, x), written(kind, b), written(kind, y))).collect::<Vec<_>>().join(" AND ")
    };
    let mut out: Vec<(String, String, String)> = vec![];
    let mut add = |text: String, detail: &str| {
        if text.to_lowercase().starts_with(&prefix.to_lowercase()) && !out.iter().any(|o| o.0 == text) {
            out.push((text.clone(), text, detail.to_string()));
        }
    };
    if last == "ON" {
        let Some((table, alias)) = there.pop() else { return vec![] };
        for (t, a) in there.iter().rev() {
            for l in &catalog.links {
                if same(&l.table.name, &table) && same(&l.ref_table.name, t) {
                    add(on(&alias, &l.columns, a, &l.ref_columns), "foreign key");
                } else if same(&l.ref_table.name, &table) && same(&l.table.name, t) {
                    add(on(&alias, &l.ref_columns, a, &l.columns), "foreign key");
                }
            }
        }
        return out;
    }
    let table = |name: &str| match &catalog.qualifier {
        Some(q) => format!("{}.{}", written(kind, q), written(kind, name)),
        None => written(kind, name),
    };
    // What was named last is what the next join is mostly about.
    for (t, a) in there.iter().rev() {
        for l in &catalog.links {
            if same(&l.table.name, t) {
                let new = alias_for(&l.ref_table.name, &there);
                add(format!("{} {new} ON {}", table(&l.ref_table.name), on(&new, &l.ref_columns, a, &l.columns)), "foreign key");
            }
            if same(&l.ref_table.name, t) {
                let new = alias_for(&l.table.name, &there);
                add(format!("{} {new} ON {}", table(&l.table.name), on(&new, &l.columns, a, &l.ref_columns)), "foreign key");
            }
        }
    }
    out
}

const MONGO_METHODS: &[&str] = &[
    "find", "findOne", "aggregate", "countDocuments", "estimatedDocumentCount", "distinct", "insertOne", "insertMany", "updateOne",
    "updateMany", "replaceOne", "deleteOne", "deleteMany", "createIndex", "dropIndex", "getIndexes", "drop", "renameCollection",
    "stats", "sort", "limit", "skip", "projection", "explain",
];
const MONGO_DB_METHODS: &[&str] = &["getCollection", "getCollectionNames", "createCollection", "createView", "runCommand", "adminCommand", "stats", "currentOp", "dropDatabase"];

/// MongoDB: collections after `db.`, methods after `db.<collection>.`.
/// Labels are the part after the last dot, which is what gets replaced.
pub fn suggest_mongo(catalog: &Catalog, prefix: &str) -> Vec<(String, CompletionItemKind, String)> {
    let parts: Vec<&str> = prefix.split('.').collect();
    let partial = parts.last().copied().unwrap_or_default().to_lowercase();
    let starts = |s: &str| s.to_lowercase().starts_with(&partial);
    let mut out: Vec<(String, CompletionItemKind, String)> = match parts.as_slice() {
        ["db", _] => catalog
            .tables
            .iter()
            .filter(|t| starts(t))
            .map(|t| (t.clone(), CompletionItemKind::CLASS, "collection".into()))
            .chain(MONGO_DB_METHODS.iter().filter(|m| starts(m)).map(|m| (m.to_string(), CompletionItemKind::METHOD, "database method".into())))
            .collect(),
        [_, .., _] if parts.len() >= 3 || parts.first() != Some(&"db") => {
            MONGO_METHODS.iter().filter(|m| starts(m)).map(|m| (m.to_string(), CompletionItemKind::METHOD, "method".into())).collect()
        }
        [word] if !word.is_empty() && "db".starts_with(&word.to_lowercase()) => vec![("db".into(), CompletionItemKind::KEYWORD, "the current database".into())],
        _ => vec![],
    };
    out.truncate(200);
    out
}

/// Redis: command names at the start of a line, key names after it.
pub fn suggest_command(catalog: &Catalog, first_word: bool, prefix: &str) -> Vec<(String, CompletionItemKind, String)> {
    if prefix.is_empty() {
        return vec![];
    }
    let p = prefix.to_lowercase();
    let mut out: Vec<(String, CompletionItemKind, String)> = if first_word {
        quarry_core::commands::COMMON_COMMANDS
            .iter()
            .filter(|c| c.to_lowercase().starts_with(&p))
            .map(|c| (c.to_string(), CompletionItemKind::KEYWORD, "command".into()))
            .collect()
    } else {
        catalog.tables.iter().filter(|k| k.to_lowercase().starts_with(&p)).map(|k| (k.clone(), CompletionItemKind::CLASS, "key".into())).collect()
    };
    out.truncate(200);
    out
}

/// Suggestions for the text before the cursor: `(label, kind, detail)`.
pub fn suggest(catalog: &Catalog, statement: &str, prefix: &str) -> Vec<(String, CompletionItemKind, String)> {
    let mut out = Vec::new();
    let starts = |s: &str, p: &str| s.to_lowercase().starts_with(&p.to_lowercase());
    if let Some((qualifier, partial)) = prefix.rsplit_once('.') {
        let qualifier = qualifier.trim_matches(['"', '`']).to_lowercase();
        let partial = partial.trim_start_matches(['"', '`']);
        let table = aliases(statement).get(&qualifier).cloned().unwrap_or(qualifier);
        if let Some(cols) = catalog.columns.get(&table.to_lowercase()) {
            for (c, ty) in cols.iter().filter(|(c, _)| starts(c, partial)) {
                out.push((c.clone(), CompletionItemKind::FIELD, ty.clone()));
            }
        }
        return out;
    }
    if prefix.is_empty() {
        return out;
    }
    let prefix = prefix.trim_start_matches(['"', '`']);
    let mut seen = std::collections::HashSet::new();
    for (table, alias) in sources(statement) {
        if alias != table && starts(&alias, prefix) && seen.insert(alias.clone()) {
            out.push((alias, CompletionItemKind::VARIABLE, table));
        }
    }
    for table in aliases(statement).values() {
        if let Some(cols) = catalog.columns.get(&table.to_lowercase()) {
            for (c, ty) in cols.iter().filter(|(c, _)| starts(c, prefix)) {
                if seen.insert(c.clone()) {
                    out.push((c.clone(), CompletionItemKind::FIELD, format!("{ty} — {table}")));
                }
            }
        }
    }
    for t in catalog.tables.iter().filter(|t| starts(t, prefix)) {
        match &catalog.qualifier {
            Some(q) => out.push((format!("{q}.{t}"), CompletionItemKind::CLASS, "table".into())),
            None => out.push((t.clone(), CompletionItemKind::CLASS, "table".into())),
        }
    }
    for f in catalog.functions.iter().filter(|f| starts(f, prefix)) {
        out.push((f.clone(), CompletionItemKind::FUNCTION, "function".into()));
    }
    for k in KEYWORDS.iter().filter(|k| starts(k, prefix)) {
        out.push((k.to_string(), CompletionItemKind::KEYWORD, "keyword".into()));
    }
    out.truncate(200);
    out
}

impl SqlCompletion {
    /// `(label, kind, detail, text)` of each item, as what replaces the word
    /// at the cursor from its last dot on.
    fn answer(&self, rope: &Rope, prefix: &str, word_start: usize, offset: usize, items: Vec<(String, CompletionItemKind, String, String)>) -> Task<Result<CompletionResponse>> {
        let partial_start = prefix.rfind('.').map_or(word_start, |p| word_start + p + 1);
        let range = lsp_types::Range { start: rope.offset_to_position(partial_start), end: rope.offset_to_position(offset) };
        let item = |(label, kind, detail, new_text)| CompletionItem {
            label,
            kind: Some(kind),
            detail: Some(detail),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit { range, new_text })),
            ..Default::default()
        };
        Task::ready(Ok(CompletionResponse::Array(items.into_iter().map(item).collect())))
    }
}

impl CompletionProvider for SqlCompletion {
    fn completions(&self, rope: &Rope, offset: usize, _: CompletionContext, _: &mut Window, _: &mut App) -> Task<Result<CompletionResponse>> {
        let text = rope.to_string();
        let offset = offset.min(text.len());
        let before = &text[..offset];
        let word_start = before
            .char_indices()
            .rev()
            .take_while(|(_, c)| is_word(*c) || *c == '.' || *c == '"' || *c == '`')
            .last()
            .map_or(offset, |(i, _)| i);
        let prefix = &text[word_start..offset];
        let items = if self.kind == quarry_core::DriverKind::MongoDb {
            suggest_mongo(&self.catalog.borrow(), prefix)
        } else if self.kind.is_sql() {
            let stmt = quarry_core::sql::statement_at_for(self.kind, &text, offset).map(|s| s.text).unwrap_or_default();
            let from = quarry_core::sql::split_for(self.kind, before).last().map_or(0, |s| before.rfind(s.text.as_str()).unwrap_or(0));
            let catalog = self.catalog.borrow();
            let joins = joins(&catalog, self.kind, &before[from.min(word_start)..word_start], prefix);
            let named = suggest(&catalog, &stmt, prefix).into_iter().map(|(label, kind, detail)| {
                let name = matches!(kind, CompletionItemKind::FIELD | CompletionItemKind::VARIABLE) || (kind == CompletionItemKind::CLASS && catalog.qualifier.is_none());
                let text = if name { written(self.kind, &label) } else { label.clone() };
                (label, kind, detail, text)
            });
            let all: Vec<_> = joins.into_iter().map(|(label, text, detail)| (label, CompletionItemKind::REFERENCE, detail, text)).chain(named).collect();
            return self.answer(rope, prefix, word_start, offset, all);
        } else {
            let line_start = before.rfind('\n').map_or(0, |i| i + 1);
            let first_word = before[line_start..word_start].trim().is_empty();
            suggest_command(&self.catalog.borrow(), first_word, prefix)
        };
        let items = items.into_iter().map(|(label, kind, detail)| (label.clone(), kind, detail, label)).collect();
        self.answer(rope, prefix, word_start, offset, items)
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        // A space can follow JOIN or ON.
        !new_text.is_empty() && (new_text == " " || new_text.chars().all(|c| is_word(c) || c == '.'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> Catalog {
        let mut c = Catalog::default();
        c.tables = vec!["users".into(), "orders".into()];
        c.columns.insert("users".into(), vec![("id".into(), "int".into()), ("email".into(), "text".into())]);
        c.columns.insert("orders".into(), vec![("id".into(), "int".into()), ("user_id".into(), "int".into())]);
        c
    }

    #[::core::prelude::v1::test]
    fn completes_columns_through_aliases() {
        let c = catalog();
        let labels = |v: Vec<(String, CompletionItemKind, String)>| v.into_iter().map(|x| x.0).collect::<Vec<_>>();
        assert_eq!(labels(suggest(&c, "select u. from users u", "u.")), vec!["id", "email"]);
        assert_eq!(labels(suggest(&c, "select o.us from orders as o join users u on 1=1", "o.us")), vec!["user_id"]);
        assert_eq!(labels(suggest(&c, "select * from public.orders o where o.", "o.")), vec!["id", "user_id"]);
        assert_eq!(labels(suggest(&c, "select em from users", "em")), vec!["email"]);
        let top = labels(suggest(&c, "select * from u", "u"));
        assert!(top.contains(&"users".to_string()) && top.contains(&"UPDATE".to_string()) && top.contains(&"UNION".to_string()));
        assert!(suggest(&c, "select", "").is_empty());
        let mut q = catalog();
        q.qualifier = Some("sales".into());
        assert!(labels(suggest(&q, "select * from or", "or")).contains(&"sales.orders".to_string()));
    }

    #[::core::prelude::v1::test]
    fn writes_joins_from_foreign_keys() {
        use quarry_core::{DriverKind, TableRef, links::Link};
        let link = |t: &str, c: &[&str], rt: &str, rc: &[&str]| Link {
            name: "fk".into(),
            table: TableRef::new(None, t),
            columns: c.iter().map(|c| c.to_string()).collect(),
            ref_table: TableRef::new(None, rt),
            ref_columns: rc.iter().map(|c| c.to_string()).collect(),
        };
        let mut c = catalog();
        c.links = vec![link("orders", &["user_id"], "users", &["id"]), link("order_items", &["order_id"], "orders", &["id"]), link("staff", &["bossId"], "staff", &["id"])];
        let of = |c: &Catalog, k: DriverKind, before: &str, prefix: &str| joins(c, k, before, prefix).into_iter().map(|j| j.1).collect::<Vec<_>>();
        let pg = |before: &str, prefix: &str| of(&c, DriverKind::Postgres, before, prefix);
        assert_eq!(pg("select * from orders o join ", ""), ["users u ON u.id = o.user_id", "order_items oi ON oi.order_id = o.id"]);
        assert_eq!(pg("select * from orders o\nleft join ", "or"), ["order_items oi ON oi.order_id = o.id"]);
        assert_eq!(pg("select * from orders o join users u on ", ""), ["u.id = o.user_id"]);
        // A table that points to itself, and a name that has to be quoted.
        assert_eq!(pg("select * from staff s join ", ""), ["staff s2 ON s2.id = s.\"bossId\"", "staff s2 ON s2.\"bossId\" = s.id"]);
        assert!(pg("select * from orders o where ", "").is_empty() && pg("select * from orders o ", "").is_empty());
        c.qualifier = Some("sales".into());
        assert_eq!(of(&c, DriverKind::SqlServer, "select * from users join ", ""), ["sales.orders o ON o.user_id = users.id"]);
    }
}
