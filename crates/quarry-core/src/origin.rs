//! Where the columns of a query's result come from, so that its cells can be
//! edited like those of a table.
//!
//! Only what is certain counts: a value that was computed, a grouped query or
//! a row whose key is not in the result cannot be edited.

use sqlparser::ast::{Distinct, Expr, GroupByExpr, Ident, JoinConstraint, JoinOperator, Select, SelectItem, SelectItemQualifiedWildcardKind, SetExpr, Statement, TableFactor, WildcardAdditionalOptions};
use sqlparser::parser::Parser;

use crate::changes::RowChange;
use crate::model::DriverKind;
use crate::query::ResultColumn;
use crate::risk::{grammar, table_ref};
use crate::schema::{TableRef, TableStructure};
use crate::session::Session;
use crate::value::Value;

/// A table that a query reads.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub table: TableRef,
    /// The primary key, and where the result has each of its columns.
    pub key: Vec<(String, usize)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Origins {
    /// Every table the query reads.
    pub reads: Vec<TableRef>,
    /// The ones whose rows can be told apart.
    pub sources: Vec<Source>,
    /// Per column of the result, its table in `sources` and its name there.
    /// `None` cannot be edited.
    pub columns: Vec<Option<(usize, String)>>,
    /// Why some columns cannot be edited.
    pub why: Vec<Option<String>>,
}

impl Origins {
    /// The only table there is, whose rows can then be deleted too.
    pub fn only(&self) -> Option<&Source> {
        match self.sources.as_slice() {
            [one] => Some(one),
            _ => None,
        }
    }

    /// Whether the query reads `table`. Goes by the name alone, as the same
    /// table can be written with its schema or without.
    pub fn shows(&self, table: &TableRef) -> bool {
        self.reads.iter().any(|t| t.name.eq_ignore_ascii_case(&table.name))
    }

    pub fn can_edit(&self, column: usize) -> bool {
        matches!(self.columns.get(column), Some(Some(_)))
    }

    /// The changes to a row, table by table. `edits` are its new values.
    pub fn changes(&self, row: &[Value], edits: &[(usize, Value)]) -> Result<Vec<(TableRef, RowChange)>, String> {
        let mut out = vec![];
        for (i, s) in self.sources.iter().enumerate() {
            let values: Vec<(String, Value)> =
                edits.iter().filter_map(|(c, v)| self.columns.get(*c)?.as_ref().filter(|o| o.0 == i).map(|o| (o.1.clone(), v.clone()))).collect();
            if values.is_empty() {
                continue;
            }
            out.push((s.table.clone(), RowChange::Update { key: s.key_of(row)?, values }));
        }
        Ok(out)
    }

    pub fn delete(&self, row: &[Value]) -> Result<(TableRef, RowChange), String> {
        let s = self.only().ok_or("Rows of joined tables cannot be deleted here.")?;
        Ok((s.table.clone(), RowChange::Delete { key: s.key_of(row)? }))
    }
}

impl Source {
    fn key_of(&self, row: &[Value]) -> Result<Vec<(String, Value)>, String> {
        let key: Vec<(String, Value)> = self.key.iter().map(|(n, i)| (n.clone(), row[*i].clone())).collect();
        // An outer join that found nothing.
        if key.iter().any(|(_, v)| v.is_null()) {
            return Err(format!("There is no row of {} here to change.", self.table.qualified()));
        }
        Ok(key)
    }
}

/// A name as the engine reads it: PostgreSQL makes unquoted ones lower case.
fn name(kind: DriverKind, i: &Ident) -> String {
    if kind.is_postgres() && i.quote_style.is_none() { i.value.to_lowercase() } else { i.value.clone() }
}

/// `select` and the tables it reads, when each row of the result is a row of each.
fn plain(kind: DriverKind, statement: &str) -> Option<(Box<Select>, Vec<(TableRef, String)>)> {
    let mut parsed = Parser::parse_sql(grammar(kind).as_ref(), statement).ok()?;
    let (Statement::Query(q), true) = (parsed.pop()?, parsed.is_empty()) else { return None };
    if q.with.is_some() {
        return None;
    }
    let SetExpr::Select(s) = *q.body else { return None };
    let grouped = !matches!(&s.group_by, GroupByExpr::Expressions(by, with) if by.is_empty() && with.is_empty());
    if grouped || s.having.is_some() || matches!(s.distinct, Some(Distinct::Distinct | Distinct::On(_))) || s.into.is_some() || !s.lateral_views.is_empty() {
        return None;
    }
    let mut tables = vec![];
    let mut add = |t: &TableFactor| {
        let TableFactor::Table { name: table, alias, args: None, .. } = t else { return None };
        let mut r = table_ref(table)?;
        let parts: Vec<String> = table.0.iter().filter_map(|p| p.as_ident()).map(|i| name(kind, i)).collect();
        if parts.len() > 2 {
            return None;
        }
        r.name = parts.last()?.clone();
        r.schema = r.schema.and(parts.len().checked_sub(2).map(|i| parts[i].clone()));
        let alias = alias.as_ref().map_or_else(|| r.name.clone(), |a| name(kind, &a.name));
        tables.push((r, alias));
        Some(())
    };
    for t in &s.from {
        add(&t.relation)?;
        for j in &t.joins {
            let on = match &j.join_operator {
                JoinOperator::Join(c) | JoinOperator::Inner(c) | JoinOperator::Left(c) | JoinOperator::LeftOuter(c) | JoinOperator::Right(c) | JoinOperator::RightOuter(c) | JoinOperator::FullOuter(c) | JoinOperator::CrossJoin(c) => c,
                _ => return None,
            };
            // USING and NATURAL merge columns.
            if !matches!(on, JoinConstraint::On(_) | JoinConstraint::None) {
                return None;
            }
            add(&j.relation)?;
        }
    }
    (!tables.is_empty()).then_some((s, tables))
}

fn everything(o: &WildcardAdditionalOptions) -> bool {
    o.opt_ilike.is_none() && o.opt_exclude.is_none() && o.opt_except.is_none() && o.opt_replace.is_none() && o.opt_rename.is_none() && o.opt_alias.is_none()
}

/// Per column of the result, its table and its name there.
fn trace(kind: DriverKind, select: &Select, tables: &[(TableRef, String)], known: &[TableStructure]) -> Option<Vec<Option<(usize, String)>>> {
    let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    let table = |alias: &str| {
        let mut found = tables.iter().enumerate().filter(|(_, t)| same(&t.1, alias)).map(|(i, _)| i);
        found.next().filter(|_| found.next().is_none())
    };
    let all = |i: usize| known[i].columns.iter().map(move |c| Some((i, c.name.clone())));
    let column = |i: usize, id: &Ident| {
        let n = name(kind, id);
        let exact = known[i].columns.iter().find(|c| c.name == n);
        let by_case = || known[i].columns.iter().find(|c| !kind.is_postgres() && same(&c.name, &n));
        exact.or_else(by_case).map(|c| (i, c.name.clone()))
    };
    let mut out = vec![];
    for item in &select.projection {
        match item {
            SelectItem::Wildcard(o) if everything(o) => (0..tables.len()).for_each(|i| out.extend(all(i))),
            SelectItem::QualifiedWildcard(SelectItemQualifiedWildcardKind::ObjectName(n), o) if everything(o) => {
                out.extend(all(table(&name(kind, n.0.last()?.as_ident()?))?));
            }
            SelectItem::UnnamedExpr(e) | SelectItem::ExprWithAlias { expr: e, .. } => out.push(match e {
                Expr::Identifier(id) => {
                    let mut found = (0..tables.len()).filter_map(|i| column(i, id));
                    found.next().filter(|_| found.next().is_none())
                }
                Expr::CompoundIdentifier(parts) if parts.len() >= 2 => {
                    let [.., t, c] = parts.as_slice() else { return None };
                    column(table(&name(kind, t))?, c)
                }
                _ => None,
            }),
            _ => return None,
        }
    }
    Some(out)
}

impl Session {
    /// Where statements look for their tables right now, as the server says.
    /// A change must not go to a table of the same name somewhere else.
    pub async fn standing(&self) -> Result<String, String> {
        let sql = match self.kind().base() {
            DriverKind::Postgres => "SELECT current_database()::text || ' ' || current_schemas(false)::text",
            DriverKind::MySql | DriverKind::MariaDb => "SELECT DATABASE()",
            DriverKind::SqlServer => "SELECT CONCAT(DB_NAME(), ' ', SCHEMA_NAME())",
            _ => return Ok(self.database()),
        };
        let r = self.driver().execute(sql).await.map_err(|e| format!("{e:#}"))?;
        r.rows.first().and_then(|r| r.first()).map(Value::display).ok_or_else(|| "The server does not say which database is open.".into())
    }
}

/// Where the cells of `statement`'s result come from, or why they cannot be
/// edited. Asks the server for the tables' keys.
pub async fn origins(session: &Session, statement: &str, columns: &[ResultColumn]) -> Result<Origins, String> {
    let kind = session.kind();
    if !kind.is_relational() {
        return Err("Results are read only here.".into());
    }
    let (select, mut tables) = plain(kind, statement).ok_or("Only the rows of a plain SELECT can be edited: no groups, DISTINCT, UNION, WITH or subqueries in FROM.")?;
    let mut known = vec![];
    for (t, _) in &mut tables {
        // Where the server looks for a name without a schema. On SQL Server that
        // is not the schema chosen in the sidebar.
        let full = session.table_ref(t.schema.clone().or_else(|| session.unqualified_schema()).as_deref(), &t.name);
        if kind.is_postgres() && t.schema.is_none() {
            // A temporary table, or one of another schema, can have this name.
            let d = session.dialect();
            let ask = format!("SELECT to_regclass({}) = to_regclass({})", d.literal(&d.quote_ident(&t.name).into()), d.literal(&d.table(&full).into()));
            let r = session.driver().execute(&ask).await.map_err(|e| format!("{e:#}"))?;
            if r.rows.first().and_then(|r| r.first()) != Some(&Value::Bool(true)) {
                return Err(format!("{} is not a table of the current schema.", t.name));
            }
        }
        *t = full;
        known.push(session.structure(t).await.map_err(|e| format!("{e:#}"))?);
    }
    let traced = trace(kind, &select, &tables, &known).filter(|c| c.len() == columns.len()).ok_or("The columns of this result cannot be traced back to a table.")?;
    // A result names what it shows: another number or order of columns would not match.
    let bare = |i: usize| matches!(select.projection.get(i), Some(SelectItem::ExprWithAlias { .. })) && select.projection.len() == columns.len();
    if traced.iter().enumerate().any(|(i, o)| o.as_ref().is_some_and(|(_, n)| !bare(i) && !n.eq_ignore_ascii_case(&columns[i].name))) {
        return Err("The columns of this result cannot be traced back to a table.".into());
    }
    let computed = |o: &Option<_>| o.is_none().then(|| "This value is computed by the query, so there is nothing to change.".to_string());
    let mut out = Origins { reads: tables.iter().map(|t| t.0.clone()).collect(), sources: vec![], columns: vec![None; columns.len()], why: traced.iter().map(computed).collect() };
    let mut last = String::new();
    for (i, (table, _)) in tables.into_iter().enumerate() {
        let key = known[i].primary_key();
        let at = |n: &String| traced.iter().position(|o| o.as_ref().is_some_and(|(t, c)| *t == i && c == n)).map(|p| (n.clone(), p));
        let found: Option<Vec<_>> = key.iter().map(at).collect();
        let why = match &found {
            Some(f) if f.is_empty() => format!("{} has no primary key, so Quarry cannot tell which of its rows this is.", table.qualified()),
            Some(_) => String::new(),
            None => format!("To edit {}, the query has to return its primary key too: {}.", table.qualified(), key.join(", ")),
        };
        for (c, o) in traced.iter().enumerate() {
            let Some((_, n)) = o.as_ref().filter(|o| o.0 == i) else { continue };
            if !why.is_empty() {
                out.why[c] = Some(why.clone());
            } else if known[i].column(n).is_some_and(|c| c.is_generated()) {
                out.why[c] = Some("The database computes this column by itself.".into());
            } else {
                out.columns[c] = Some((out.sources.len(), n.clone()));
            }
        }
        if why.is_empty() {
            out.sources.push(Source { table, key: found.unwrap_or_default() });
        } else {
            last = why;
        }
    }
    if out.sources.is_empty() { Err(last) } else { Ok(out) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::ColumnInfo;

    fn traced(kind: DriverKind, sql: &str) -> Option<String> {
        let (s, tables) = plain(kind, sql)?;
        let known: Vec<TableStructure> = tables
            .iter()
            .map(|(t, _)| {
                let names: &[&str] = if t.name.eq_ignore_ascii_case("orders") { &["id", "customer_id", "Total"] } else { &["id", "name"] };
                let columns = names.iter().map(|n| ColumnInfo { name: n.to_string(), ..Default::default() }).collect();
                TableStructure { table: t.clone(), columns, indexes: vec![], foreign_keys: vec![] }
            })
            .collect();
        let all = trace(kind, &s, &tables, &known)?;
        Some(all.into_iter().map(|c| c.map_or("-".into(), |(t, n)| format!("{}.{n}", tables[t].1))).collect::<Vec<_>>().join(" "))
    }

    #[test]
    fn traces_columns() {
        let pg = |s: &str| traced(DriverKind::Postgres, s);
        assert_eq!(pg("select * from orders where id > 3 order by id limit 5").unwrap(), "orders.id orders.customer_id orders.Total");
        assert_eq!(pg("select o.id, upper(name) as name, c.name, \"Total\" t from Orders O join customers c on c.id = o.customer_id").unwrap(), "o.id - c.name o.Total");
        assert_eq!(pg("select c.*, 1 from orders o left join customers c on true").unwrap(), "c.id c.name -");
        // Which id is not said, and unquoted names are lower case.
        assert_eq!(pg("select id, total from orders, customers").unwrap(), "- -");
        assert_eq!(traced(DriverKind::MySql, "select ID, total from orders").unwrap(), "orders.id orders.Total");
        // The same table twice.
        assert_eq!(pg("select a.id, b.name from customers a join customers b on b.id = a.id").unwrap(), "a.id b.name");
        for not in [
            "select customer_id, count(*) from orders group by customer_id",
            "select distinct name from customers",
            "select id from orders union select id from customers",
            "with orders as (select 1 id) select * from orders",
            "select * from (select * from orders) x",
            "select * from orders join customers using (id)",
            "select * from generate_series(1, 3)",
            "delete from orders",
            "select 1; select 2",
        ] {
            assert_eq!(pg(not), None, "{not}");
        }
    }

    #[test]
    fn changes_go_to_their_tables() {
        let t = |n: &str| TableRef::new(None, n);
        let o = Origins {
            reads: vec![t("orders"), t("customers"), t("regions")],
            sources: vec![Source { table: t("orders"), key: vec![("id".into(), 0)] }, Source { table: t("customers"), key: vec![("id".into(), 2)] }],
            columns: vec![Some((0, "id".into())), Some((0, "total".into())), Some((1, "id".into())), Some((1, "name".into())), None],
            why: vec![],
        };
        let row = |c: Value| vec![Value::Int(7), Value::Int(100), c, "Ann".into(), Value::Null];
        let changes = o.changes(&row(Value::Int(3)), &[(1, Value::Int(5)), (3, "Bea".into())]).unwrap();
        assert_eq!(changes[0], (t("orders"), RowChange::Update { key: vec![("id".into(), Value::Int(7))], values: vec![("total".into(), Value::Int(5))] }));
        assert_eq!(changes[1], (t("customers"), RowChange::Update { key: vec![("id".into(), Value::Int(3))], values: vec![("name".into(), "Bea".into())] }));
        // An undo names the table as it was saved, with its schema or without.
        assert!(o.shows(&TableRef::new(Some("public".into()), "Orders")) && o.shows(&t("regions")) && !o.shows(&t("items")));
        // The order had no customer.
        assert!(o.changes(&row(Value::Null), &[(3, "Bea".into())]).is_err());
        assert_eq!(o.changes(&row(Value::Null), &[(1, Value::Int(5))]).unwrap().len(), 1);
        assert!(o.delete(&row(Value::Null)).is_err() && !o.can_edit(4) && o.can_edit(3));
    }
}
