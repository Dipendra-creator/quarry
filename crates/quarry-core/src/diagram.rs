//! A drawing of a schema: its tables as boxes, and a line for every foreign
//! key. Tables stand to the right of the ones they refer to.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

use anyhow::Result;

use crate::schema::{ItemKind, TableStructure};
use crate::session::Session;

pub const WIDTH: f32 = 230.;
pub const HEAD: f32 = 26.;
pub const ROW: f32 = 18.;
/// Below the last row of a box.
pub const FOOT: f32 = 6.;
const MAX_ROWS: usize = 14;
const GAP_X: f32 = 90.;
const GAP_Y: f32 = 26.;
const EDGE: f32 = 24.;

#[derive(Clone, Debug)]
pub struct Row {
    pub name: String,
    pub data_type: String,
    pub primary: bool,
    pub linked: bool,
}

#[derive(Clone, Debug)]
pub struct Node {
    pub name: String,
    pub rows: Vec<Row>,
    /// Columns without a row, in a table that has too many.
    pub more: usize,
    pub x: f32,
    pub y: f32,
}

impl Node {
    pub fn height(&self) -> f32 {
        HEAD + (self.rows.len() + usize::from(self.more > 0)) as f32 * ROW + FOOT
    }
}

/// A foreign key: which row of which table points to which.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub from: usize,
    pub from_row: usize,
    pub to: usize,
    pub to_row: usize,
    /// Several rows can point to the same one.
    pub many: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Diagram {
    pub tables: Vec<Node>,
    pub links: Vec<Link>,
    /// Foreign keys to tables that are not in this drawing.
    pub outside: usize,
    pub width: f32,
    pub height: f32,
}

/// Reads every table of a schema and draws them.
pub async fn load(session: &Session, schema: Option<&str>) -> Result<Diagram> {
    let mut tables = vec![];
    for item in session.list_items(schema).await? {
        if item.kind == ItemKind::Table && !crate::versions::is_own(&item.table) {
            tables.push(session.structure(&item.table).await?);
        }
    }
    Ok(draw(&tables))
}

pub fn draw(tables: &[TableStructure]) -> Diagram {
    let mut d = Diagram::default();
    let find = |name: &str, schema: Option<&str>| {
        let near = |t: &TableStructure| schema.is_none() || t.table.schema.is_none() || t.table.schema.as_deref() == schema;
        tables.iter().position(|t| t.table.name == name && near(t)).or_else(|| tables.iter().position(|t| t.table.name.eq_ignore_ascii_case(name) && near(t)))
    };
    // Which columns must have a row: keys, and both ends of every link.
    let mut ends: Vec<(usize, String, usize, String, bool)> = vec![];
    for (from, t) in tables.iter().enumerate() {
        for fk in &t.foreign_keys {
            let Some(to) = find(&fk.ref_table, fk.ref_schema.as_deref()) else {
                d.outside += 1;
                continue;
            };
            let target = fk.ref_columns.first().filter(|c| !c.is_empty()).cloned().or_else(|| tables[to].primary_key().first().cloned());
            let (Some(column), Some(target)) = (fk.columns.first().cloned(), target) else { continue };
            let same = |other: &[String]| other.len() == fk.columns.len() && fk.columns.iter().all(|c| other.contains(c));
            let one = same(&t.primary_key()) || t.indexes.iter().any(|i| i.unique && same(&i.columns));
            ends.push((from, column, to, target, !one));
        }
    }
    for (i, t) in tables.iter().enumerate() {
        let linked = |c: &str| ends.iter().any(|e| e.0 == i && e.1.eq_ignore_ascii_case(c));
        let needed = |c: &str| linked(c) || ends.iter().any(|e| e.2 == i && e.3.eq_ignore_ascii_case(c));
        let mut spare = if t.columns.len() <= MAX_ROWS { usize::MAX } else { MAX_ROWS.saturating_sub(1 + t.columns.iter().filter(|c| c.primary_key || needed(&c.name)).count()) };
        let mut rows = vec![];
        for c in &t.columns {
            if !(c.primary_key || needed(&c.name)) {
                if spare == 0 {
                    continue;
                }
                spare -= 1;
            }
            rows.push(Row { name: c.name.clone(), data_type: short_type(&c.data_type), primary: c.primary_key, linked: linked(&c.name) });
        }
        d.tables.push(Node { name: t.table.name.clone(), more: t.columns.len() - rows.len(), rows, x: 0., y: 0. });
    }
    for (from, column, to, target, many) in ends {
        let row = |t: usize, name: &str| d.tables[t].rows.iter().position(|r| r.name.eq_ignore_ascii_case(name));
        if let (Some(from_row), Some(to_row)) = (row(from, &column), row(to, &target)) {
            d.links.push(Link { from, from_row, to, to_row, many });
        }
    }
    d.arrange();
    d
}

impl Diagram {
    fn arrange(&mut self) {
        let n = self.tables.len();
        let edges: Vec<(usize, usize)> = self.links.iter().filter(|l| l.from != l.to).map(|l| (l.from, l.to)).collect();
        let layer = layers(n, &edges);
        let linked: Vec<bool> = (0..n).map(|t| self.links.iter().any(|l| l.from == t || l.to == t)).collect();

        // Tables with links, by layer, each near its neighbours.
        let mut columns: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for t in (0..n).filter(|t| linked[*t]) {
            columns.entry(layer[t]).or_default().push(t);
        }
        let mut columns: Vec<Vec<usize>> = columns.into_values().collect();
        let mut near: HashMap<usize, Vec<usize>> = HashMap::new();
        for (a, b) in &edges {
            near.entry(*a).or_default().push(*b);
            near.entry(*b).or_default().push(*a);
        }
        for c in &mut columns {
            c.sort_by(|a, b| self.tables[*a].name.cmp(&self.tables[*b].name));
        }
        self.stack(&columns);
        let middle = |d: &Self, t: usize| d.tables[t].y + d.tables[t].height() / 2.;
        let wish = |d: &Self, t: usize| near.get(&t).map_or(middle(d, t), |l| l.iter().map(|o| middle(d, *o)).sum::<f32>() / l.len() as f32);
        for sweep in 0..12 {
            for i in 0..columns.len() {
                let i = if sweep % 2 == 0 { i } else { columns.len() - 1 - i };
                let mut wishes: Vec<(f32, usize)> = columns[i].iter().map(|t| (wish(self, *t), *t)).collect();
                wishes.sort_by(|a, b| a.0.total_cmp(&b.0));
                columns[i] = wishes.iter().map(|w| w.1).collect();
                self.settle(&wishes);
            }
        }
        // A very tall layer becomes several columns beside each other.
        let area: f32 = self.tables.iter().map(|t| (t.height() + GAP_Y) * (WIDTH + GAP_X)).sum();
        let limit = area.sqrt().max(900.);
        let mut split: Vec<Vec<usize>> = vec![];
        let mut cut = false;
        for c in &columns {
            let mut height = f32::MAX;
            for t in c {
                let h = self.tables[*t].height() + GAP_Y;
                if height + h > limit {
                    cut |= height != f32::MAX;
                    split.push(vec![]);
                    height = 0.;
                }
                height += h;
                split.last_mut().unwrap().push(*t);
            }
        }
        if cut {
            self.stack(&split);
        }
        for (i, c) in split.iter().enumerate() {
            for t in c {
                self.tables[*t].x = EDGE + i as f32 * (WIDTH + GAP_X);
            }
        }
        let used = split.concat();
        let top = used.iter().map(|t| self.tables[*t].y).fold(f32::MAX, f32::min);
        for t in &used {
            self.tables[*t].y += EDGE - top;
        }

        // The others in even columns below.
        let bottom = used.iter().map(|t| self.tables[*t].y + self.tables[*t].height()).fold(EDGE - GAP_Y, f32::max);
        let alone: Vec<usize> = (0..n).filter(|t| !linked[*t]).collect();
        let across = split.len().max((alone.len() as f32).sqrt().ceil() as usize).max(1);
        let mut ends = vec![bottom + GAP_Y; across];
        for t in alone {
            let c = (0..across).min_by(|a, b| ends[*a].total_cmp(&ends[*b])).unwrap_or(0);
            (self.tables[t].x, self.tables[t].y) = (EDGE + c as f32 * (WIDTH + GAP_X), ends[c]);
            ends[c] += self.tables[t].height() + GAP_Y;
        }
        self.width = self.tables.iter().map(|t| t.x + WIDTH).fold(0., f32::max) + EDGE + GAP_X / 2.;
        self.height = self.tables.iter().map(|t| t.y + t.height()).fold(0., f32::max) + EDGE;
    }

    fn stack(&mut self, columns: &[Vec<usize>]) {
        for c in columns {
            let mut y = 0.;
            for t in c {
                self.tables[*t].y = y;
                y += self.tables[*t].height() + GAP_Y;
            }
        }
    }

    /// Puts a column's tables where they want to be, one below the other,
    /// then moves all of them so that they are off by as little as possible.
    fn settle(&mut self, wishes: &[(f32, usize)]) {
        let mut next = f32::MIN;
        let mut off = 0.;
        for (middle, t) in wishes {
            let h = self.tables[*t].height();
            let y = (middle - h / 2.).max(next);
            off += y - (middle - h / 2.);
            self.tables[*t].y = y;
            next = y + h + GAP_Y;
        }
        for (_, t) in wishes {
            self.tables[*t].y -= off / wishes.len() as f32;
        }
    }

    /// A link's curve: start, two control points, end. It starts at the
    /// column that refers and ends at the one it refers to. The last value
    /// says on which side of its box each end is: -1 left, 1 right.
    pub fn curve(&self, l: &Link) -> ([(f32, f32); 4], (f32, f32)) {
        let (a, b) = (&self.tables[l.from], &self.tables[l.to]);
        let y = |t: &Node, row: usize| t.y + HEAD + row as f32 * ROW + ROW / 2.;
        let (ay, by) = (y(a, l.from_row), y(b, l.to_row));
        let (sa, sb) = if a.x > b.x + WIDTH { (-1., 1.) } else if b.x > a.x + WIDTH { (1., -1.) } else { (1., 1.) };
        let edge = |t: &Node, side: f32| if side < 0. { t.x } else { t.x + WIDTH };
        let (ax, bx) = (edge(a, sa), edge(b, sb));
        let pull = if sa == sb { 50. } else { ((ax - bx).abs() / 2.).clamp(30., 160.) };
        ([(ax, ay), (ax + sa * pull, ay), (bx + sb * pull, by), (bx, by)], (sa, sb))
    }

    /// The small strokes at a link's ends: a fork where many rows can be, a
    /// bar where there is one.
    pub fn end_marks(&self, l: &Link) -> Vec<[(f32, f32); 2]> {
        let (p, (sa, sb)) = self.curve(l);
        let bar = |(x, y): (f32, f32), side: f32| [(x + side * 7., y - 4.5), (x + side * 7., y + 4.5)];
        let mut out = vec![bar(p[3], sb)];
        let (x, y) = p[0];
        if l.many {
            out.push([(x + sa * 9., y), (x, y - 4.5)]);
            out.push([(x + sa * 9., y), (x, y + 4.5)]);
        } else {
            out.push(bar(p[0], sa));
        }
        out
    }

    /// The drawing as a picture that any browser or editor opens.
    pub fn svg(&self) -> String {
        let text = |s: &str, room: usize| {
            let short: String = if s.chars().count() > room { s.chars().take(room - 1).chain(['…']).collect() } else { s.into() };
            short.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
        };
        let mut o = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {w} {h}\" width=\"{w}\" height=\"{h}\" font-family=\"system-ui, sans-serif\" font-size=\"11\">\n<rect width=\"100%\" height=\"100%\" fill=\"#FFFFFF\"/>\n<g fill=\"none\" stroke=\"#78716C\" stroke-width=\"1.2\">\n",
            w = self.width.ceil(),
            h = self.height.ceil()
        );
        for l in &self.links {
            let (p, _) = self.curve(l);
            let _ = writeln!(o, "<path d=\"M{} {}C{} {} {} {} {} {}\"/>", p[0].0, p[0].1, p[1].0, p[1].1, p[2].0, p[2].1, p[3].0, p[3].1);
            for m in self.end_marks(l) {
                let _ = writeln!(o, "<path d=\"M{} {}L{} {}\"/>", m[0].0, m[0].1, m[1].0, m[1].1);
            }
        }
        o.push_str("</g>\n");
        for t in &self.tables {
            let (x, y) = (t.x, t.y);
            let _ = writeln!(o, "<rect x=\"{x}\" y=\"{y}\" width=\"{WIDTH}\" height=\"{}\" rx=\"5\" fill=\"#FFFFFF\" stroke=\"#D6D3D1\"/>", t.height());
            let _ = writeln!(o, "<path d=\"M{x} {}V{}a5 5 0 0 1 5 -5h{}a5 5 0 0 1 5 5v{}z\" fill=\"#0B7A6E\"/>", y + HEAD - 3., y + 5., WIDTH - 10., HEAD - 8.);
            let _ = writeln!(o, "<text x=\"{}\" y=\"{}\" fill=\"#FFFFFF\" font-weight=\"600\" font-size=\"12\">{}</text>", x + 9., y + 16., text(&t.name, 30));
            for (i, r) in t.rows.iter().enumerate() {
                let base = y + HEAD + i as f32 * ROW + 13.;
                let weight = if r.primary { " font-weight=\"600\"" } else { "" };
                let _ = writeln!(o, "<text x=\"{}\" y=\"{base}\" fill=\"#1C1917\"{weight}>{}</text>", x + 9., text(&r.name, 21));
                let _ = writeln!(o, "<text x=\"{}\" y=\"{base}\" fill=\"#78716C\" text-anchor=\"end\">{}</text>", x + WIDTH - 9., text(&r.data_type, 14));
            }
            if t.more > 0 {
                let _ = writeln!(o, "<text x=\"{}\" y=\"{}\" fill=\"#78716C\">and {} more</text>", x + 9., y + HEAD + t.rows.len() as f32 * ROW + 13., t.more);
            }
        }
        o + "</svg>\n"
    }
}

/// PostgreSQL's long names of types, as people write them.
fn short_type(t: &str) -> String {
    let mut t = t.replace("character varying", "varchar");
    for (kind, zoned) in [("timestamp", "timestamptz"), ("time", "timetz")] {
        if t.starts_with(kind) && t.contains(" with time zone") {
            t = t.replacen(kind, zoned, 1).replace(" with time zone", "");
        }
    }
    t.replace(" without time zone", "")
}

/// How far right each table goes: one further than the furthest table it
/// refers to. Links that close a circle do not count.
fn layers(n: usize, edges: &[(usize, usize)]) -> Vec<usize> {
    let mut to: Vec<Vec<usize>> = vec![vec![]; n];
    for (a, b) in edges {
        to[*a].push(*b);
    }
    // Depth first without recursion: long chains must not end the stack.
    let mut layer = vec![0; n];
    let mut state = vec![0u8; n];
    let mut kept: Vec<Vec<usize>> = vec![vec![]; n];
    let mut order = vec![];
    for start in 0..n {
        if state[start] != 0 {
            continue;
        }
        state[start] = 1;
        let mut stack = vec![(start, 0)];
        while let Some((t, at)) = stack.pop() {
            let Some(next) = to[t].get(at).copied() else {
                layer[t] = kept[t].iter().map(|b| layer[*b] + 1).max().unwrap_or(0);
                state[t] = 2;
                order.push(t);
                continue;
            };
            stack.push((t, at + 1));
            if state[next] != 1 {
                kept[t].push(next);
            }
            if state[next] == 0 {
                state[next] = 1;
                stack.push((next, 0));
            }
        }
    }
    // A table that only a far one refers to moves next to it.
    let mut limit = vec![usize::MAX; n];
    for t in order.into_iter().rev() {
        if limit[t] != usize::MAX {
            layer[t] = layer[t].max(limit[t]);
        }
        for b in &kept[t] {
            limit[*b] = limit[*b].min(layer[t].saturating_sub(1));
        }
    }
    layer
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::{ColumnInfo, ForeignKeyInfo, IndexInfo, TableRef};

    /// `"b: id, a_id>a"` is a table with a link.
    fn schema(tables: &[&str]) -> Vec<TableStructure> {
        tables
            .iter()
            .map(|t| {
                let (name, columns) = t.split_once(": ").unwrap();
                let columns: Vec<(&str, Option<&str>)> = columns.split(", ").map(|c| c.split_once('>').map_or((c, None), |(c, to)| (c, Some(to)))).collect();
                TableStructure {
                    table: TableRef::new(Some("s"), name),
                    columns: columns.iter().enumerate().map(|(i, c)| ColumnInfo { name: c.0.into(), data_type: "int".into(), primary_key: i == 0, ..Default::default() }).collect(),
                    indexes: vec![],
                    foreign_keys: columns
                        .iter()
                        .filter_map(|c| {
                            let (schema, table) = c.1?.split_once('.').map_or((Some("s"), c.1?), |(s, t)| (Some(s), t));
                            Some(ForeignKeyInfo { name: String::new(), columns: vec![c.0.into()], ref_schema: schema.map(Into::into), ref_table: table.into(), ref_columns: vec!["id".into()], on_update: String::new(), on_delete: String::new() })
                        })
                        .collect(),
                }
            })
            .collect()
    }

    fn check(d: &Diagram) {
        for (i, a) in d.tables.iter().enumerate() {
            assert!(a.x >= 0. && a.y >= 0. && a.x + WIDTH <= d.width && a.y + a.height() <= d.height, "{} is outside", a.name);
            for b in &d.tables[i + 1..] {
                let apart = a.x + WIDTH <= b.x || b.x + WIDTH <= a.x || a.y + a.height() <= b.y || b.y + b.height() <= a.y;
                assert!(apart, "{} covers {}", a.name, b.name);
            }
        }
    }

    #[test]
    fn tables_stand_right_of_what_they_refer_to() {
        let d = draw(&schema(&["items: id, order_id>orders, product_id>products", "orders: id, customer_id>customers", "customers: id", "products: id", "notes: id, body", "far: id, x>other.t"]));
        check(&d);
        let x = |n: &str| d.tables.iter().find(|t| t.name == n).unwrap().x;
        assert!(x("customers") < x("orders") && x("orders") < x("items"));
        assert_eq!(x("products"), x("orders"), "beside its only user, not at the far left");
        assert_eq!((d.links.len(), d.outside), (3, 1));
        assert!(d.links.iter().all(|l| l.many));
        let (p, sides) = d.curve(&d.links[0]);
        assert!(p[0].0 > p[3].0 && sides == (-1., 1.));
    }

    #[test]
    fn circles_selves_and_one_to_one() {
        let mut s = schema(&["a: id, b_id>b, parent>a", "b: id, a_id>a", "profile: id>a, x"]);
        s[1].indexes.push(IndexInfo { unique: true, columns: vec!["a_id".into()], ..Default::default() });
        let d = draw(&s);
        check(&d);
        assert_eq!(d.links.len(), 4);
        let many: Vec<bool> = d.links.iter().map(|l| l.many).collect();
        assert_eq!(many, [true, true, false, false]);
    }

    #[test]
    fn wide_tables_keep_their_keys_and_large_schemas_fit() {
        let wide = format!("wide: id, {}, last>t0", (0..40).map(|i| format!("c{i}")).collect::<Vec<_>>().join(", "));
        let mut names: Vec<String> = vec![wide, "t0: id".into()];
        names.extend((1..300).map(|i| format!("t{i}: id, a, up>t{}", if i % 7 == 0 { i - 1 } else { i / 9 })));
        names.extend((0..60).map(|i| format!("alone{i}: id")));
        let d = draw(&schema(&names.iter().map(String::as_str).collect::<Vec<_>>()));
        check(&d);
        assert_eq!(d.tables[0].rows.len(), 13);
        assert!(d.tables[0].rows.iter().any(|r| r.name == "last") && d.tables[0].more == 29);
        assert!(d.width / d.height < 6. && d.height / d.width < 6., "{} x {}", d.width, d.height);
        let chain: Vec<String> = (0..20000).map(|i| format!("t{i}: id, up>t{}", (i + 1) % 20000)).collect();
        let edges: Vec<(usize, usize)> = (0..chain.len()).map(|i| (i, (i + 1) % chain.len())).collect();
        assert_eq!(layers(chain.len(), &edges).into_iter().max(), Some(19999));
    }

    #[test]
    fn long_types_are_short() {
        let cases = [("timestamp with time zone", "timestamptz"), ("timestamp(3) without time zone", "timestamp(3)"), ("time with time zone", "timetz"), ("character varying(20)", "varchar(20)"), ("int", "int")];
        for (long, short) in cases {
            assert_eq!(short_type(long), short);
        }
    }

    #[test]
    fn the_picture_is_whole() {
        let svg = draw(&schema(&["a<b: id", "c: id, x>a<b"])).svg();
        assert!(svg.starts_with("<svg") && svg.ends_with("</svg>\n") && svg.contains("a&lt;b") && !svg.contains("a<b"));
        assert_eq!(draw(&[]).tables.len(), 0);
    }
}
