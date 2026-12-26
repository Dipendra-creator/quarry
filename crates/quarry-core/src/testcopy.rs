//! A small copy of a database for testing: the newest rows of each table,
//! with the rows they point to, and made-up values in the columns that hold
//! personal data. The source is only read.
//!
//! The same value gets the same stand-in in every table, so rows still match.
//! This hides chosen columns; it does not make data anonymous. What is left
//! can still point to a person, which is why [`suggest`] lists every column
//! it leaves alone and why.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Result, bail};
use sha2::{Digest as _, Sha256};

use crate::copy::{self, Chosen, CopyColumn, IfExists, Options, Plan, Progress, TableResult};
use crate::schema::{TableRef, TableStructure};
use crate::session::Session;
use crate::types::{self, Generic};
use crate::value::Value;

/// What stands in for a column's values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mask {
    Keep,
    FullName,
    FirstName,
    LastName,
    Username,
    Email,
    Phone,
    Address,
    City,
    PostCode,
    IpAddress,
    /// Same length and punctuation, other digits and letters: card, account
    /// and identity numbers.
    Number,
    BirthDate,
    /// Passwords, tokens and keys: a fixed word.
    Secret,
    /// Free text: other words of about the same length.
    Text,
    /// NULL.
    Empty,
}

impl Mask {
    pub const ALL: [Mask; 16] = [
        Mask::Keep,
        Mask::FullName,
        Mask::FirstName,
        Mask::LastName,
        Mask::Username,
        Mask::Email,
        Mask::Phone,
        Mask::Address,
        Mask::City,
        Mask::PostCode,
        Mask::IpAddress,
        Mask::Number,
        Mask::BirthDate,
        Mask::Secret,
        Mask::Text,
        Mask::Empty,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Mask::Keep => "Keep as it is",
            Mask::FullName => "Fake name",
            Mask::FirstName => "Fake first name",
            Mask::LastName => "Fake last name",
            Mask::Username => "Fake user name",
            Mask::Email => "Fake email",
            Mask::Phone => "Fake phone",
            Mask::Address => "Fake address",
            Mask::City => "Fake city",
            Mask::PostCode => "Fake post code",
            Mask::IpAddress => "Fake IP address",
            Mask::Number => "Other digits",
            Mask::BirthDate => "Other day, same year",
            Mask::Secret => "Blank out",
            Mask::Text => "Other words",
            Mask::Empty => "Empty (NULL)",
        }
    }
}

const FIRST: [&str; 48] = [
    "Aarav", "Ada", "Aiko", "Alma", "Amir", "Anya", "Arlo", "Bela", "Bruno", "Chloe", "Dalia", "Dario", "Edith", "Elif", "Emil", "Esme", "Farah", "Felix", "Freya",
    "Gita", "Hana", "Hugo", "Ines", "Ivo", "Jonas", "Kaya", "Kofi", "Lara", "Leo", "Lina", "Maya", "Milo", "Nadia", "Nils", "Nora", "Omar", "Otto", "Priya", "Rafa",
    "Rosa", "Samir", "Selma", "Tariq", "Tessa", "Uma", "Vera", "Yara", "Zeno",
];
const LAST: [&str; 48] = [
    "Abbott", "Akin", "Alves", "Arora", "Bauer", "Becker", "Bloom", "Brooks", "Castro", "Cohen", "Dalal", "Demir", "Duarte", "Eklund", "Farrow", "Fischer", "Gomes",
    "Grant", "Hale", "Haas", "Ivanov", "Iyer", "Jansen", "Kaur", "Keller", "Lind", "Lopez", "Marsh", "Mehta", "Moreau", "Nair", "Novak", "Okoro", "Olsen", "Park",
    "Patel", "Quinn", "Reyes", "Rossi", "Sato", "Shaw", "Silva", "Tanaka", "Torres", "Varga", "Weber", "Yilmaz", "Zhao",
];
const STREETS: [&str; 12] = ["Alder", "Birch", "Cedar", "Copper", "Harbor", "Juniper", "Lantern", "Maple", "Orchard", "Pebble", "Quarry", "Willow"];
const CITIES: [&str; 12] = ["Alderton", "Birchwood", "Cedarfield", "Dunmore", "Eastvale", "Fernley", "Greyford", "Hollowell", "Larkspur", "Millbrook", "Northam", "Stonebridge"];
pub(crate) const WORDS: [&str; 24] = [
    "amber", "basin", "candle", "delta", "ember", "field", "garden", "harbor", "island", "jacket", "kettle", "ladder", "meadow", "needle", "orbit", "pebble", "quiet",
    "river", "saddle", "timber", "umbrella", "velvet", "window", "yellow",
];

/// Makes stand-ins. Every copy draws its own secret, so nobody can work out
/// the real values by running the same list of names through it.
pub struct Masker {
    secret: [u8; 16],
}

impl Default for Masker {
    fn default() -> Self {
        Self { secret: *uuid::Uuid::new_v4().as_bytes() }
    }
}

impl Masker {
    /// Bytes that depend on the value, its kind and this copy's secret.
    fn seed(&self, mask: Mask, value: &str) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(self.secret);
        // First, last and full names of one person need not agree, but an
        // address must be the same wherever it is.
        h.update([mask as u8]);
        h.update(value.trim().to_lowercase().as_bytes());
        h.finalize().into()
    }

    /// The stand-in for `v` in a column that holds `g`.
    pub fn mask(&self, mask: Mask, v: &Value, g: &Generic, unique: bool) -> Value {
        if mask == Mask::Keep || v.is_null() {
            return v.clone();
        }
        if mask == Mask::Empty {
            return Value::Null;
        }
        let real = v.display();
        if real.trim().is_empty() {
            return v.clone();
        }
        let s = self.seed(mask, &real);
        let pick = |list: &[&'static str], at: usize| list[usize::from(u16::from_be_bytes([s[at], s[at + 1]])) % list.len()];
        let hex: String = s[8..14].iter().map(|b| format!("{b:02x}")).collect();
        let number = u64::from_be_bytes(s[16..24].try_into().unwrap());
        let max = match g {
            Generic::Char(n) | Generic::VarChar(n) => *n as usize,
            _ => usize::MAX,
        };
        // Whole when it fits; a unique column keeps the part that tells rows apart.
        let fit = |full: String, short: String| if full.chars().count() <= max { full } else { short.chars().take(max).collect() };
        let numeric = matches!(g, Generic::Int { .. } | Generic::Decimal(_) | Generic::Float32 | Generic::Float64);
        let text = match mask {
            Mask::FullName => {
                let name = format!("{} {}", pick(&FIRST, 0), pick(&LAST, 2));
                if unique { fit(format!("{name} {hex}"), hex) } else { fit(name, pick(&FIRST, 0).into()) }
            }
            Mask::FirstName if !unique => fit(pick(&FIRST, 0).into(), pick(&FIRST, 0).into()),
            Mask::LastName if !unique => fit(pick(&LAST, 0).into(), pick(&LAST, 0).into()),
            Mask::City if !unique => fit(pick(&CITIES, 0).into(), pick(&CITIES, 0).into()),
            Mask::FirstName | Mask::LastName | Mask::City => fit(format!("{} {hex}", pick(&FIRST, 0)), hex),
            Mask::Username => fit(format!("{}_{hex}", pick(&FIRST, 0).to_lowercase()), hex),
            // example.com is reserved: mail to it reaches nobody.
            Mask::Email => fit(format!("{}.{}.{hex}@example.com", pick(&FIRST, 0), pick(&LAST, 2)).to_lowercase(), format!("{}@example.com", &hex[..max.saturating_sub(12).clamp(1, 12)])),
            // No country has the code +999: a call or text reaches nobody.
            Mask::Phone => {
                let digits = real.chars().filter(char::is_ascii_digit).count().clamp(9, 15);
                let digits = if numeric { digits.min(numeric_digits(g)) } else { digits };
                let n: String = format!("999{number:020}").chars().take(digits.max(4)).collect();
                if real.trim_start().starts_with('+') && !numeric { fit(format!("+{n}"), n) } else { fit(n.clone(), n) }
            }
            Mask::Address => fit(format!("{} {} Street", number % 899 + 1, pick(&STREETS, 0)), format!("{} {}", number % 899 + 1, pick(&STREETS, 0))),
            Mask::IpAddress if real.contains(':') => format!("2001:db8::{}:{}", &hex[..4], &hex[4..8]),
            // 198.18.0.0/15 is kept for tests.
            Mask::IpAddress => format!("198.{}.{}.{}", 18 + s[0] % 2, s[1], s[2]),
            Mask::PostCode | Mask::Number => {
                let other = self.same_shape(mask, &real);
                fit(other.clone(), other)
            }
            Mask::Secret => fit("masked".into(), "x".into()),
            Mask::Text => {
                let mut out = String::new();
                let mut i = 0usize;
                while out.len() < real.chars().count().min(400) {
                    if !out.is_empty() {
                        out.push(' ');
                    }
                    let at = self.seed(mask, &format!("{i}{real}"));
                    out.push_str(WORDS[usize::from(at[0]) % WORDS.len()]);
                    i += 1;
                }
                let short: String = out.chars().take(real.chars().count()).collect();
                fit(short.clone(), short)
            }
            Mask::BirthDate => match real.get(..4).and_then(|y| y.parse::<i32>().ok()).and_then(|y| chrono::NaiveDate::from_yo_opt(y, (number % 365) as u32 + 1)) {
                Some(d) => format!("{}{}", d.format("%Y-%m-%d"), if real.len() > 10 { " 00:00:00" } else { "" }),
                None => return if numeric { Value::Int((number % 28_000) as i64) } else { Value::Null },
            },
            Mask::Keep | Mask::Empty => unreachable!(),
        };
        if numeric {
            let digits: String = text.chars().filter(char::is_ascii_digit).take(numeric_digits(g)).collect();
            return digits.parse::<i64>().map_or(Value::Int(0), Value::Int);
        }
        Value::Text(text)
    }

    /// Other digits for digits, other letters for letters, the rest kept.
    fn same_shape(&self, mask: Mask, real: &str) -> String {
        let mut out = String::new();
        let mut bytes: VecDeque<u8> = VecDeque::new();
        let mut round = 0;
        for c in real.chars() {
            if bytes.is_empty() {
                bytes.extend(self.seed(mask, &format!("{round}:{real}")));
                round += 1;
            }
            out.push(match c {
                '0'..='9' => char::from(b'0' + bytes.pop_front().unwrap() % 10),
                c if c.is_lowercase() => char::from(b'a' + bytes.pop_front().unwrap() % 26),
                c if c.is_alphabetic() => char::from(b'A' + bytes.pop_front().unwrap() % 26),
                c => c,
            });
        }
        // A number must not lose a digit to a leading zero.
        if real.starts_with(|c: char| c.is_ascii_digit() && c != '0') && out.starts_with('0') {
            out.replace_range(..1, "4");
        }
        out
    }
}

/// Digits that surely fit the column.
fn numeric_digits(g: &Generic) -> usize {
    match g {
        Generic::Int { bits: 8, .. } => 2,
        Generic::Int { bits: 16, .. } => 4,
        Generic::Int { bits: 32, .. } => 9,
        Generic::Decimal(Some((p, s))) => (p.saturating_sub(*s) as usize).clamp(1, 18),
        _ => 15,
    }
}

/// One column of the copy, with what would stand in for it.
#[derive(Clone, Debug)]
pub struct ColumnChoice {
    pub table: TableRef,
    pub column: String,
    pub data_type: String,
    pub mask: Mask,
    /// Why this was suggested, or why a kept column deserves a look.
    pub why: Option<String>,
    /// Kept, but it may hold personal data all the same.
    pub look: bool,
}

/// `billingEmail_2` → ["billing", "email"].
pub(crate) fn words(name: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![String::new()];
    let mut before = ' ';
    for c in name.chars() {
        if !c.is_alphanumeric() || c.is_ascii_digit() {
            out.push(String::new());
        } else {
            if c.is_uppercase() && before.is_lowercase() {
                out.push(String::new());
            }
            out.last_mut().unwrap().extend(c.to_lowercase());
        }
        before = c;
    }
    out.retain(|w| !w.is_empty());
    out
}

const PEOPLE: [&str; 26] = [
    "user", "users", "customer", "customers", "person", "persons", "people", "employee", "employees", "contact", "contacts", "client", "clients", "patient", "patients",
    "member", "members", "staff", "student", "students", "teacher", "teachers", "lead", "leads", "guest", "guests",
];

pub(crate) fn by_name(table: &str, column: &str) -> Option<Mask> {
    let w = words(column);
    let has = |list: &[&str]| w.iter().any(|x| list.contains(&x.as_str()));
    let all: String = w.concat();
    let ends = |list: &[&str]| list.iter().any(|x| all.ends_with(x));
    if has(&["password", "passwd", "pwd", "passphrase", "secret", "token", "salt", "otp", "pin"]) || ends(&["password", "apikey", "privatekey", "secretkey", "accesskey"]) {
        return Some(Mask::Secret);
    }
    if has(&["email", "mail"]) || ends(&["email"]) {
        return Some(Mask::Email);
    }
    if has(&["phone", "mobile", "telephone", "tel", "fax", "msisdn", "whatsapp"]) || ends(&["phone", "phonenumber"]) {
        return Some(Mask::Phone);
    }
    if ends(&["firstname", "givenname", "forename"]) || has(&["fname", "forename"]) {
        return Some(Mask::FirstName);
    }
    if ends(&["lastname", "surname", "familyname", "middlename"]) || has(&["lname", "surname"]) {
        return Some(Mask::LastName);
    }
    if ends(&["username", "loginname"]) || has(&["login", "nickname"]) {
        return Some(Mask::Username);
    }
    if ends(&["ipaddress", "ipaddr"]) || has(&["ip", "ipv4", "ipv6"]) {
        return Some(Mask::IpAddress);
    }
    if ends(&["fullname", "customername", "contactname", "personname", "clientname", "employeename", "patientname", "ownername", "holdername", "displayname", "recipientname", "membername"])
        || (all == "name" && words(table).iter().any(|t| PEOPLE.contains(&t.as_str())))
    {
        return Some(Mask::FullName);
    }
    if has(&["address", "street", "addr"]) {
        return Some(Mask::Address);
    }
    if has(&["zip", "zipcode", "postcode", "postal", "pincode"]) || ends(&["postalcode"]) {
        return Some(Mask::PostCode);
    }
    if has(&["dob", "birthday", "birthdate", "birth", "born"]) || ends(&["dateofbirth"]) {
        return Some(Mask::BirthDate);
    }
    if has(&["ssn", "iban", "passport", "aadhaar", "aadhar", "pan", "nin", "sin"])
        || ends(&["cardnumber", "accountnumber", "nationalid", "taxid", "licensenumber", "licencenumber", "socialsecuritynumber", "creditcard", "accountno", "cardno"])
    {
        return Some(Mask::Number);
    }
    None
}

fn looks_like_email(s: &str) -> bool {
    let s = s.trim();
    s.split_once('@').is_some_and(|(a, b)| !a.is_empty() && b.contains('.') && !b.contains('@') && !s.contains(' '))
}

fn looks_like_phone(s: &str) -> bool {
    let digits = s.chars().filter(char::is_ascii_digit).count();
    (9..=15).contains(&digits) && s.contains(['+', '(', ' ', '-']) && s.chars().all(|c| c.is_ascii_digit() || "+()- .".contains(c)) && types_date(s).is_none()
}

fn types_date(s: &str) -> Option<()> {
    s.get(..10).and_then(|d| chrono::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok()).map(|_| ())
}

fn takes(mask: Mask, g: &Generic) -> bool {
    use Generic::*;
    match g {
        Bool | Date | DateTime(_) | DateTimeTz(_) | Time(_) => matches!(mask, Mask::BirthDate) && !matches!(g, Bool | Time(_)),
        Int { .. } | Decimal(_) | Float32 | Float64 => matches!(mask, Mask::Phone | Mask::Number | Mask::PostCode | Mask::Empty),
        Char(_) | VarChar(_) | Text => true,
        // These hold only what their type allows.
        Uuid | Json | Enum(_) | Bytes(_) | Other(_) => mask == Mask::Empty,
    }
}

/// The masks that make sense for a column.
pub fn choices(kind: crate::model::DriverKind, data_type: &str) -> Vec<Mask> {
    let g = types::parse(kind, data_type);
    Mask::ALL.into_iter().filter(|m| matches!(m, Mask::Keep | Mask::Empty) || takes(*m, &g)).collect()
}

/// Suggests what to mask, from the columns' names and a look at their values.
pub async fn suggest(source: &Session, tables: &[TableRef]) -> Result<Vec<ColumnChoice>> {
    let mut out: Vec<ColumnChoice> = Vec::new();
    let mut structures: Vec<TableStructure> = Vec::new();
    for t in tables {
        let s = source.structure(t).await?;
        let sample = source.browse(&crate::query::BrowseRequest { table: t.clone(), filters: vec![], sort: vec![], limit: 200, offset: 0, columns: vec![] }).await?;
        for c in &s.columns {
            let g = types::parse(source.kind(), &c.data_type);
            let values: Vec<String> = match sample.columns.iter().position(|x| x.name == c.name) {
                Some(i) => sample.rows.iter().map(|r| &r[i]).filter(|v| !v.is_null()).map(Value::display).filter(|v| !v.trim().is_empty()).collect(),
                None => vec![],
            };
            let share = |f: fn(&str) -> bool| !values.is_empty() && values.iter().filter(|v| f(v)).count() * 5 >= values.len() * 2;
            let named = by_name(&t.name, &c.name).filter(|m| takes(*m, &g));
            let textual = matches!(g, Generic::Char(_) | Generic::VarChar(_) | Generic::Text);
            let (mask, why) = match named {
                Some(m) => (m, Some("by its name")),
                None if textual && share(looks_like_email) => (Mask::Email, Some("its values look like email addresses")),
                None if textual && share(looks_like_phone) => (Mask::Phone, Some("its values look like phone numbers")),
                None => (Mask::Keep, None),
            };
            let person = by_name(&t.name, &c.name).is_some();
            let long = values.iter().filter(|v| v.chars().count() > 40 && v.contains(' ')).count() * 5 > values.len();
            let mentions = values.iter().any(|v| v.split([' ', ',', ';', '"', '<', '>']).any(looks_like_email));
            let look = mask == Mask::Keep && (person || mentions || (textual && long) || matches!(g, Generic::Json | Generic::Bytes(_)) || words(&c.name).iter().any(|w| ["note", "notes", "comment", "comments", "bio", "message", "gender", "religion", "latitude", "longitude", "lat", "lng", "location"].contains(&w.as_str())));
            let why = why.or(if !look {
                None
            } else if person {
                Some("its name suggests personal data, but its type cannot hold a stand-in")
            } else if mentions {
                Some("some of its text has email addresses in it")
            } else if matches!(g, Generic::Json | Generic::Bytes(_)) {
                Some("whatever is inside it is copied as it is")
            } else {
                Some("free text or a detail that may point to a person")
            });
            out.push(ColumnChoice { table: t.clone(), column: c.name.clone(), data_type: c.data_type.clone(), mask, why: why.map(str::to_string), look });
        }
        structures.push(s);
    }
    follow_links(&mut out, &structures);
    Ok(out)
}

/// A column that points to a masked one must be masked the same way, or the
/// rows would no longer match.
pub fn follow_links(choices: &mut [ColumnChoice], structures: &[TableStructure]) {
    for _ in 0..structures.len() {
        let mut changed = false;
        for s in structures {
            for f in &s.foreign_keys {
                for (c, r) in f.columns.iter().zip(&f.ref_columns) {
                    let same = |t: &TableRef| t.name == f.ref_table && (f.ref_schema.is_none() || t.schema.is_none() || t.schema == f.ref_schema);
                    let Some(parent) = choices.iter().find(|x| same(&x.table) && &x.column == r).map(|x| x.mask) else { continue };
                    if let Some(child) = choices.iter_mut().find(|x| x.table == s.table && &x.column == c && x.mask != parent) {
                        child.mask = parent;
                        child.look = false;
                        child.why = Some(format!("it points to {}.{r}", f.ref_table));
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub tables: Vec<TableResult>,
    /// "customers.email: Fake email".
    pub masked: Vec<String>,
    /// Columns copied as they are, and among them those worth a look.
    pub kept: Vec<String>,
    pub look_at: Vec<String>,
}

/// Makes the test copy: up to `rows` rows of each table, newest key first,
/// and every row those point to. Tables the target already has are skipped.
pub async fn run(
    source: &Session,
    target: &Session,
    choices: &[ColumnChoice],
    rows: u32,
    target_schema: Option<&str>,
    progress: &(dyn Fn(Progress) + Send + Sync),
    cancel: &AtomicBool,
) -> Result<Report> {
    let mut tables: Vec<TableRef> = Vec::new();
    for c in choices {
        if !tables.contains(&c.table) {
            tables.push(c.table.clone());
        }
    }
    if tables.is_empty() {
        bail!("choose at least one table");
    }
    if source.config.id == target.config.id && source.database() == target.database() && (target_schema.is_none() || target_schema == source.schema().as_deref()) {
        bail!("choose another database for the test copy than the one it is made from");
    }
    let options = Options { target_schema: target_schema.map(str::to_string), if_exists: IfExists::Skip, rows: true };
    let mut plan = copy::plan(source, target, &tables, &options).await?;
    // Too many rows for a table without a key is no trouble here.
    for t in plan.tables.iter_mut().filter(|t| !t.exists) {
        t.blocked = None;
    }
    copy::prepare(source, target).await?;
    let mut chosen = pick_rows(source, &plan, rows, progress, cancel).await?;

    let masker = Masker::default();
    for t in &mut plan.tables {
        let s = source.structure(&t.source).await?;
        let unique = |c: &str| s.columns.iter().any(|x| x.name == c && x.primary_key) || s.indexes.iter().any(|i| i.unique && i.columns.iter().any(|x| x == c));
        let masks: Vec<Mask> =
            t.columns.iter().map(|c| choices.iter().find(|x| x.table == t.source && x.column == c.name).map_or(Mask::Keep, |x| x.mask)).collect();
        for row in chosen.get_mut(&t.source).into_iter().flatten() {
            for ((v, c), m) in row.iter_mut().zip(&t.columns).zip(&masks) {
                *v = masker.mask(*m, v, &c.generic, unique(&c.name));
            }
        }
        t.rows = chosen.get(&t.source).map_or(0, |r| r.len() as u64);
    }
    let tables = copy::run_chosen(source, target, &plan, Some(chosen), progress, cancel).await?;
    let name = |c: &ColumnChoice| format!("{}.{}", c.table.name, c.column);
    Ok(Report {
        tables,
        masked: choices.iter().filter(|c| c.mask != Mask::Keep).map(|c| format!("{}: {}", name(c), c.mask.label())).collect(),
        kept: choices.iter().filter(|c| c.mask == Mask::Keep).map(name).collect(),
        look_at: choices.iter().filter(|c| c.mask == Mask::Keep && c.look).map(name).collect(),
    })
}

/// The rows to copy: the newest of each table, then whatever they point to,
/// until no row points to one that is missing.
async fn pick_rows(source: &Session, plan: &Plan, rows: u32, progress: &(dyn Fn(Progress) + Send + Sync), cancel: &AtomicBool) -> Result<Chosen> {
    let d = source.dialect();
    let live: Vec<_> = plan.tables.iter().filter(|t| t.blocked.is_none()).collect();
    let select = |cols: &[CopyColumn]| cols.iter().map(|c| copy::select_expr(d, c)).collect::<Vec<_>>().join(", ");
    let mut chosen: Chosen = HashMap::new();
    let mut seen: HashMap<TableRef, HashSet<Vec<Option<String>>>> = HashMap::new();
    let identity = |cols: &[CopyColumn], key: &[String], row: &[Value]| -> Vec<Option<String>> {
        cols.iter().zip(row).filter(|(c, _)| key.is_empty() || key.contains(&c.name)).map(|(c, v)| types::canonical(v, &c.generic)).collect()
    };
    let mut structures: HashMap<TableRef, TableStructure> = HashMap::new();
    let mut queue: VecDeque<(TableRef, Vec<Value>)> = VecDeque::new();
    for (i, t) in live.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            bail!("stopped before anything was written");
        }
        progress(Progress { table: format!("choosing rows of {}", t.source.qualified()), tables_done: i, tables: live.len(), ..Default::default() });
        structures.insert(t.source.clone(), source.structure(&t.source).await?);
        let order = t.key.iter().map(|k| format!("{} DESC", d.quote_ident(k))).collect::<Vec<_>>().join(", ");
        let order = if order.is_empty() { String::new() } else { format!(" ORDER BY {order}") };
        let table = d.table(&t.source);
        let sql = if d.0 == crate::model::DriverKind::SqlServer {
            format!("SELECT TOP ({rows}) {} FROM {table}{order}", select(&t.columns))
        } else {
            format!("SELECT {} FROM {table}{order} LIMIT {rows}", select(&t.columns))
        };
        let mut found = source.driver().execute(&sql).await?.rows;
        found.reverse();
        let known = seen.entry(t.source.clone()).or_default();
        for r in &found {
            known.insert(identity(&t.columns, &t.key, r));
            queue.push_back((t.source.clone(), r.clone()));
        }
        chosen.insert(t.source.clone(), found);
    }
    // Rows pointed to, table by table and in batches.
    while !queue.is_empty() {
        if cancel.load(Ordering::Relaxed) {
            bail!("stopped before anything was written");
        }
        let batch: Vec<(TableRef, Vec<Value>)> = queue.drain(..).collect();
        let mut wanted: HashMap<(TableRef, Vec<String>), HashMap<Vec<String>, Vec<Value>>> = HashMap::new();
        for (table, row) in &batch {
            let Some(t) = live.iter().find(|t| &t.source == table) else { continue };
            for f in &structures[table].foreign_keys {
                let Some(parent) = live.iter().find(|p| p.source.name == f.ref_table && (f.ref_schema.is_none() || p.source.schema.is_none() || p.source.schema == f.ref_schema)) else {
                    continue;
                };
                let values: Option<Vec<Value>> = f.columns.iter().map(|c| t.columns.iter().position(|x| &x.name == c).map(|i| row[i].clone())).collect();
                let Some(values) = values.filter(|v| !v.iter().any(Value::is_null)) else { continue };
                // SQLite may name only the table, meaning its primary key.
                let refs = if f.ref_columns.iter().any(String::is_empty) { parent.key.clone() } else { f.ref_columns.clone() };
                wanted.entry((parent.source.clone(), refs)).or_default().insert(values.iter().map(Value::display).collect(), values);
            }
        }
        for ((table, refs), values) in wanted {
            let t = live.iter().find(|t| t.source == table).unwrap();
            let known = seen.entry(table.clone()).or_default();
            // Already chosen, when the link is to the key itself.
            let generic = |c: &String| t.columns.iter().find(|x| &x.name == c).map_or(Generic::Text, |x| x.generic.clone());
            let in_key_order = refs == t.columns.iter().filter(|c| t.key.contains(&c.name)).map(|c| c.name.clone()).collect::<Vec<_>>();
            let left: Vec<Vec<Value>> = values
                .into_values()
                .filter(|v| !in_key_order || !known.contains(&v.iter().zip(&refs).map(|(v, c)| types::canonical(v, &generic(c))).collect::<Vec<_>>()))
                .collect();
            for chunk in left.chunks(100) {
                let any = chunk.iter().map(|v| format!("({})", d.where_key(&refs.iter().cloned().zip(v.iter().cloned()).collect()))).collect::<Vec<_>>().join(" OR ");
                let sql = format!("SELECT {} FROM {} WHERE {any}", select(&t.columns), d.table(&table));
                for r in source.driver().execute(&sql).await?.rows {
                    if known.insert(identity(&t.columns, &t.key, &r)) {
                        chosen.entry(table.clone()).or_default().push(r.clone());
                        queue.push_back((table.clone(), r));
                    }
                }
            }
        }
    }
    Ok(chosen)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_are_recognized() {
        for (t, c, want) in [
            ("customers", "name", Some(Mask::FullName)),
            ("products", "name", None),
            ("x", "billingEmail", Some(Mask::Email)),
            ("x", "email_address", Some(Mask::Email)),
            ("x", "first_name", Some(Mask::FirstName)),
            ("x", "surname", Some(Mask::LastName)),
            ("x", "mobile_no", Some(Mask::Phone)),
            ("x", "phonenumber", Some(Mask::Phone)),
            ("x", "ip", Some(Mask::IpAddress)),
            ("x", "shipping", None),
            ("x", "description", None),
            ("x", "date_of_birth", Some(Mask::BirthDate)),
            ("x", "card_number", Some(Mask::Number)),
            ("x", "api_key", Some(Mask::Secret)),
            ("x", "company", None),
            ("x", "zip_code", Some(Mask::PostCode)),
            ("x", "email_sent_at", Some(Mask::Email)),
        ] {
            assert_eq!(by_name(t, c), want, "{t}.{c}");
        }
        assert!(looks_like_phone("+1 (555) 010-9999") && !looks_like_phone("2024-02-03 10:11") && !looks_like_phone("123456789"));
        assert!(!takes(Mask::Email, &Generic::DateTime(6)));
    }

    #[test]
    fn stand_ins_are_steady_and_fit() {
        let m = Masker::default();
        let text = Generic::Text;
        let mail = |v: &str| m.mask(Mask::Email, &v.into(), &text, true).display();
        assert_eq!(mail("Ann@Site.org"), mail("ann@site.org"));
        assert_ne!(mail("ann@site.org"), mail("bob@site.org"));
        assert!(mail("ann@site.org").ends_with("@example.com") && !mail("ann@site.org").contains("ann@"));
        assert_ne!(Masker::default().mask(Mask::Email, &"ann@site.org".into(), &text, true).display(), mail("ann@site.org"), "each copy differs");
        for mask in Mask::ALL.into_iter().filter(|m| !matches!(m, Mask::Keep | Mask::Empty | Mask::IpAddress | Mask::BirthDate)) {
            for n in [13u32, 20, 60] {
                let v = m.mask(mask, &"+44 20 7946 0958 x".into(), &Generic::VarChar(n), true).display();
                assert!(v.chars().count() <= n as usize, "{mask:?} {n}: {v}");
                assert_ne!(v, "+44 20 7946 0958 x", "{mask:?}");
            }
        }
        assert!(m.mask(Mask::Phone, &"+44 20 7946 0958".into(), &text, false).display().starts_with("+999"));
        let int = Generic::Int { bits: 32, unsigned: false };
        assert!(matches!(m.mask(Mask::Phone, &Value::Int(987654321), &int, false), Value::Int(n) if (999_000_000..=999_999_999).contains(&n)));
        let card = m.mask(Mask::Number, &"4111-1111-1111-1111".into(), &text, false).display();
        assert!(card.len() == 19 && card.matches('-').count() == 3 && card != "4111-1111-1111-1111");
        assert!(m.mask(Mask::BirthDate, &"1984-05-06".into(), &Generic::Date, false).display().starts_with("1984-"));
        assert_eq!(m.mask(Mask::Email, &Value::Null, &text, false), Value::Null);
        assert_eq!(m.mask(Mask::Keep, &"x".into(), &text, false), "x".into());
    }
}
