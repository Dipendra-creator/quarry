//! What a testing database holds: a small shop with customers, products and
//! orders, and questions to ask about it, each with a query that answers it.

use chrono::{Days, NaiveDate};

use crate::model::DriverKind;

/// Something to ask the AI assistant, and a query that answers it.
pub struct Example {
    pub question: &'static str,
    pub query: String,
}

struct Customer {
    id: i32,
    name: &'static str,
    city: &'static str,
    /// The customer who told them about the shop.
    referred_by: Option<i32>,
}

struct Product {
    id: i32,
    name: &'static str,
    category: &'static str,
    /// In hundredths, so that no engine rounds it.
    cents: i32,
}

struct Order {
    id: i32,
    customer: i32,
    product: i32,
    quantity: i32,
    status: &'static str,
    ordered_on: NaiveDate,
}

const CUSTOMERS: [Customer; 12] = [
    Customer { id: 1, name: "Asha Nair", city: "Pune", referred_by: None },
    Customer { id: 2, name: "Ben Carter", city: "Leeds", referred_by: None },
    Customer { id: 3, name: "Chloe Martin", city: "Lyon", referred_by: Some(1) },
    Customer { id: 4, name: "Dev Malhotra", city: "Pune", referred_by: Some(1) },
    Customer { id: 5, name: "Elena Rossi", city: "Turin", referred_by: Some(3) },
    Customer { id: 6, name: "Farid Aziz", city: "Leeds", referred_by: Some(2) },
    Customer { id: 7, name: "Grace Owusu", city: "Accra", referred_by: None },
    Customer { id: 8, name: "Hugo Silva", city: "Porto", referred_by: Some(5) },
    Customer { id: 9, name: "Ines Moreau", city: "Lyon", referred_by: Some(3) },
    Customer { id: 10, name: "Jonas Weber", city: "Kiel", referred_by: None },
    Customer { id: 11, name: "Kavya Rao", city: "Pune", referred_by: Some(4) },
    Customer { id: 12, name: "Liam Byrne", city: "Cork", referred_by: Some(6) },
];

const PRODUCTS: [Product; 10] = [
    Product { id: 1, name: "Desk lamp", category: "Office", cents: 3450 },
    Product { id: 2, name: "Notebook", category: "Office", cents: 625 },
    Product { id: 3, name: "Fountain pen", category: "Office", cents: 4200 },
    Product { id: 4, name: "Coffee grinder", category: "Kitchen", cents: 5900 },
    Product { id: 5, name: "Teapot", category: "Kitchen", cents: 2875 },
    Product { id: 6, name: "Chef's knife", category: "Kitchen", cents: 7400 },
    Product { id: 7, name: "Bike light", category: "Outdoor", cents: 1999 },
    Product { id: 8, name: "Rain jacket", category: "Outdoor", cents: 8900 },
    Product { id: 9, name: "Water bottle", category: "Outdoor", cents: 1550 },
    Product { id: 10, name: "Camping stove", category: "Outdoor", cents: 6400 },
];

const ORDERS: i32 = 60;

/// Orders from about half a year ago until yesterday, counted from `today`.
/// The same ones each time. Kavya (11) never ordered, Dev (4) stopped a while
/// ago and nobody bought the stove (10), so that questions about gaps have an
/// answer.
fn orders(today: NaiveDate) -> Vec<Order> {
    let mut seed: u32 = 2026;
    let mut pick = |n: u32| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        ((seed >> 16) % n) as i32
    };
    (1..=ORDERS)
        .map(|id| {
            let days_ago = (ORDERS - id) * 3 + 1;
            let buyers: &[i32] = if days_ago > 75 { &[1, 2, 3, 4, 4, 5, 6, 7, 8] } else { &[1, 2, 3, 5, 5, 7, 8, 9, 10, 12] };
            let customer = buyers[pick(buyers.len() as u32) as usize];
            let (product, quantity) = (pick(9) + 1, pick(4) + 1);
            let status = match id {
                _ if days_ago < 6 => "shipped",
                _ if id % 11 == 0 => "returned",
                _ if id % 7 == 0 => "cancelled",
                _ => "delivered",
            };
            Order { id, customer, product, quantity, status, ordered_on: today - Days::new(days_ago as u64) }
        })
        .collect()
}

fn price(cents: i32) -> String {
    format!("{}.{:02}", cents / 100, cents % 100)
}

fn joined(id: i32, today: NaiveDate) -> NaiveDate {
    today - Days::new(420 - 18 * id as u64)
}

/// What fills an empty database, in the language of `kind`.
pub fn seed(kind: DriverKind, today: NaiveDate) -> String {
    match kind {
        DriverKind::Redis => redis_seed(today),
        DriverKind::MongoDb => mongo_seed(today),
        _ => sql_seed(kind, today),
    }
}

fn sql_seed(kind: DriverKind, today: NaiveDate) -> String {
    let quote = |s: &str| format!("'{}'", s.replace('\'', "''"));
    let mut out = if kind == DriverKind::ClickHouse {
        // No foreign keys there: the ids alone link the tables.
        "CREATE TABLE customers (id Int32, name String, city String, joined_on Date, referred_by Nullable(Int32)) ENGINE = MergeTree ORDER BY id;
CREATE TABLE products (id Int32, name String, category String, price Decimal(10, 2)) ENGINE = MergeTree ORDER BY id;
CREATE TABLE orders (id Int32, customer_id Int32, product_id Int32, quantity Int32, status String, ordered_on Date) ENGINE = MergeTree ORDER BY id;
"
        .to_string()
    } else {
        "CREATE TABLE customers (
    id INT NOT NULL PRIMARY KEY,
    name VARCHAR(80) NOT NULL,
    city VARCHAR(80) NOT NULL,
    joined_on DATE NOT NULL,
    referred_by INT,
    CONSTRAINT customers_referred_by FOREIGN KEY (referred_by) REFERENCES customers (id)
);
CREATE TABLE products (
    id INT NOT NULL PRIMARY KEY,
    name VARCHAR(80) NOT NULL,
    category VARCHAR(40) NOT NULL,
    price DECIMAL(10, 2) NOT NULL
);
CREATE TABLE orders (
    id INT NOT NULL PRIMARY KEY,
    customer_id INT NOT NULL,
    product_id INT NOT NULL,
    quantity INT NOT NULL,
    status VARCHAR(20) NOT NULL,
    ordered_on DATE NOT NULL,
    CONSTRAINT orders_customer FOREIGN KEY (customer_id) REFERENCES customers (id),
    CONSTRAINT orders_product FOREIGN KEY (product_id) REFERENCES products (id)
);
"
        .to_string()
    };
    let mut insert = |table: &str, columns: &str, rows: Vec<String>| {
        out.push_str(&format!("INSERT INTO {table} ({columns}) VALUES\n    ({});\n", rows.join("),\n    (")));
    };
    insert(
        "customers",
        "id, name, city, joined_on, referred_by",
        CUSTOMERS
            .iter()
            .map(|c| format!("{}, {}, {}, '{}', {}", c.id, quote(c.name), quote(c.city), joined(c.id, today), c.referred_by.map_or("NULL".into(), |r| r.to_string())))
            .collect(),
    );
    insert("products", "id, name, category, price", PRODUCTS.iter().map(|p| format!("{}, {}, {}, {}", p.id, quote(p.name), quote(p.category), price(p.cents))).collect());
    insert(
        "orders",
        "id, customer_id, product_id, quantity, status, ordered_on",
        orders(today).iter().map(|o| format!("{}, {}, {}, {}, {}, '{}'", o.id, o.customer, o.product, o.quantity, quote(o.status), o.ordered_on)).collect(),
    );
    out
}

fn mongo_seed(today: NaiveDate) -> String {
    let text = |s: &str| serde_json::Value::from(s).to_string();
    let many = |name: &str, docs: Vec<String>| format!("db.{name}.insertMany([\n  {}\n]);\n", docs.join(",\n  "));
    let customers = CUSTOMERS.iter().map(|c| {
        let by = c.referred_by.map_or("null".into(), |r| r.to_string());
        format!("{{_id: {}, name: {}, city: {}, joined_on: ISODate(\"{}T00:00:00Z\"), referred_by: {by}}}", c.id, text(c.name), text(c.city), joined(c.id, today))
    });
    let products = PRODUCTS.iter().map(|p| format!("{{_id: {}, name: {}, category: {}, price: {}}}", p.id, text(p.name), text(p.category), price(p.cents)));
    let orders = orders(today);
    let orders = orders.iter().map(|o| {
        format!(
            "{{_id: {}, customer_id: {}, product_id: {}, quantity: {}, status: {}, ordered_on: ISODate(\"{}T00:00:00Z\")}}",
            o.id,
            o.customer,
            o.product,
            o.quantity,
            text(o.status),
            o.ordered_on
        )
    });
    [many("customers", customers.collect()), many("products", products.collect()), many("orders", orders.collect())].concat()
}

/// Hashes hold the rows; sets and sorted sets do what keys and indexes do elsewhere.
fn redis_seed(today: NaiveDate) -> String {
    let mut out = String::new();
    for c in &CUSTOMERS {
        out.push_str(&format!("HSET customer:{} name \"{}\" city \"{}\" joined_on {}", c.id, c.name, c.city, joined(c.id, today)));
        if let Some(by) = c.referred_by {
            out.push_str(&format!(" referred_by {by}"));
        }
        out.push_str(&format!("\nSADD city:{} {}\n", c.city, c.id));
    }
    for p in &PRODUCTS {
        out.push_str(&format!("HSET product:{} name \"{}\" category {} price {}\n", p.id, p.name, p.category, price(p.cents)));
        out.push_str(&format!("ZADD products:sold 0 {}\n", p.id));
    }
    for o in orders(today) {
        out.push_str(&format!("HSET order:{} customer {} product {} quantity {} status {} ordered_on {}\n", o.id, o.customer, o.product, o.quantity, o.status, o.ordered_on));
        out.push_str(&format!("SADD customer:{}:orders {}\n", o.customer, o.id));
        out.push_str(&format!("ZADD orders:by_day {} {}\n", o.ordered_on.format("%Y%m%d"), o.id));
        if o.status != "cancelled" && o.status != "returned" {
            out.push_str(&format!("ZINCRBY products:sold {} {}\n", o.quantity, o.product));
        }
    }
    out
}

/// What the tables hold, for the screen that offers a testing database.
pub fn holds(kind: DriverKind) -> &'static str {
    match kind {
        DriverKind::Redis => "12 customers, 10 products and 60 orders as hashes. Each order names its customer and product, and sets list a customer's orders and what sells best.",
        DriverKind::MongoDb => "Three collections: 12 customers, 10 products and 60 orders. Each order names its customer and product by id.",
        DriverKind::ClickHouse => "Three tables: 12 customers, 10 products and 60 orders. ClickHouse has no foreign keys, so the ids alone link them.",
        _ => "Three tables: 12 customers, 10 products and 60 orders. Foreign keys link each order to its customer and product, and customers to who referred them.",
    }
}

/// Questions for the AI assistant that this data can answer.
pub fn examples(kind: DriverKind) -> Vec<Example> {
    let ex = |question, query: &str| Example { question, query: query.into() };
    match kind {
        DriverKind::Redis => vec![
            ex("Which three products sold the most?", "ZREVRANGE products:sold 0 2 WITHSCORES"),
            ex("Which orders did customer 5 place?", "SMEMBERS customer:5:orders"),
            ex("What were the five newest orders?", "ZREVRANGE orders:by_day 0 4 WITHSCORES"),
            ex("Which customers live in Pune?", "SMEMBERS city:Pune"),
        ],
        DriverKind::MongoDb => mongo_examples(),
        _ => sql_examples(kind),
    }
}

fn mongo_examples() -> Vec<Example> {
    vec![
        Example {
            question: "Which customers haven't ordered in the last 60 days?",
            query: r#"db.customers.aggregate([
  {$lookup: {from: "orders", localField: "_id", foreignField: "customer_id", as: "orders"}},
  {$project: {name: 1, city: 1, last_order: {$max: "$orders.ordered_on"}}},
  {$match: {$expr: {$lt: ["$last_order", {$dateSubtract: {startDate: "$$NOW", unit: "day", amount: 60}}]}}},
  {$sort: {last_order: 1}}
])"#
            .into(),
        },
        Example {
            question: "Which product brought in the most money in each category?",
            query: r#"db.orders.aggregate([
  {$match: {status: {$nin: ["cancelled", "returned"]}}},
  {$lookup: {from: "products", localField: "product_id", foreignField: "_id", as: "product"}},
  {$unwind: "$product"},
  {$group: {_id: {category: "$product.category", name: "$product.name"}, revenue: {$sum: {$multiply: ["$quantity", "$product.price"]}}}},
  {$sort: {revenue: -1}},
  {$group: {_id: "$_id.category", product: {$first: "$_id.name"}, revenue: {$first: "$revenue"}}},
  {$sort: {revenue: -1}}
])"#
            .into(),
        },
        Example {
            question: "How did sales change from month to month?",
            query: r#"db.orders.aggregate([
  {$match: {status: {$nin: ["cancelled", "returned"]}}},
  {$lookup: {from: "products", localField: "product_id", foreignField: "_id", as: "product"}},
  {$unwind: "$product"},
  {$group: {_id: {$dateToString: {date: "$ordered_on", format: "%Y-%m"}}, orders: {$sum: 1}, revenue: {$sum: {$multiply: ["$quantity", "$product.price"]}}}},
  {$sort: {_id: 1}}
])"#
            .into(),
        },
        Example {
            question: "Which products has nobody ordered?",
            query: r#"db.products.aggregate([
  {$lookup: {from: "orders", localField: "_id", foreignField: "product_id", as: "orders"}},
  {$match: {orders: {$size: 0}}},
  {$project: {name: 1, category: 1, price: 1}}
])"#
            .into(),
        },
    ]
}

fn sql_examples(kind: DriverKind) -> Vec<Example> {
    let click = kind == DriverKind::ClickHouse;
    let long_ago = match kind.base() {
        DriverKind::Postgres => "CURRENT_DATE - 60",
        DriverKind::MySql | DriverKind::MariaDb => "CURRENT_DATE - INTERVAL 60 DAY",
        DriverKind::SqlServer => "DATEADD(day, -60, CAST(GETDATE() AS date))",
        DriverKind::ClickHouse => "today() - 60",
        _ => "date('now', '-60 days')",
    };
    let month = match kind.base() {
        DriverKind::Postgres => "CAST(date_trunc('month', o.ordered_on) AS date)",
        DriverKind::MySql | DriverKind::MariaDb => "DATE_FORMAT(o.ordered_on, '%Y-%m')",
        DriverKind::SqlServer => "FORMAT(o.ordered_on, 'yyyy-MM')",
        DriverKind::ClickHouse => "formatDateTime(o.ordered_on, '%Y-%m')",
        _ => "strftime('%Y-%m', o.ordered_on)",
    };
    // ClickHouse fills a missing row of a LEFT JOIN with zeros unless told.
    let nulls = if click { "\nSETTINGS join_use_nulls = 1" } else { "" };
    let previous = if click { "lagInFrame(toNullable(revenue)) OVER (ORDER BY month ROWS BETWEEN 1 PRECEDING AND CURRENT ROW)" } else { "LAG(revenue) OVER (ORDER BY month)" };
    vec![
        Example {
            question: "Which customers haven't ordered in the last 60 days?",
            query: format!(
                "SELECT c.name, c.city, MAX(o.ordered_on) AS last_order
FROM customers c
LEFT JOIN orders o ON o.customer_id = c.id
GROUP BY c.id, c.name, c.city
HAVING MAX(o.ordered_on) IS NULL OR MAX(o.ordered_on) < {long_ago}
ORDER BY c.name{nulls};"
            ),
        },
        Example {
            question: "Which product brought in the most money in each category?",
            query: "WITH sales AS (
    SELECT p.category, p.name, SUM(o.quantity * p.price) AS revenue
    FROM orders o
    JOIN products p ON p.id = o.product_id
    WHERE o.status NOT IN ('cancelled', 'returned')
    GROUP BY p.category, p.name
),
ranked AS (
    SELECT category, name, revenue, RANK() OVER (PARTITION BY category ORDER BY revenue DESC) AS place
    FROM sales
)
SELECT category, name, revenue
FROM ranked
WHERE place = 1
ORDER BY revenue DESC;"
                .into(),
        },
        Example {
            question: "How did sales change from month to month?",
            query: format!(
                "WITH months AS (
    SELECT {month} AS month, SUM(o.quantity * p.price) AS revenue
    FROM orders o
    JOIN products p ON p.id = o.product_id
    WHERE o.status NOT IN ('cancelled', 'returned')
    GROUP BY {month}
)
SELECT month, revenue, revenue - {previous} AS difference
FROM months
ORDER BY month;"
            ),
        },
        Example {
            question: "Who referred whom, and how many orders did the new customers place?",
            query: "SELECT r.name AS referred_by, c.name AS customer, COUNT(o.id) AS orders
FROM customers c
JOIN customers r ON r.id = c.referred_by
LEFT JOIN orders o ON o.customer_id = c.id
GROUP BY r.name, c.name
ORDER BY r.name, c.name"
                .to_string()
                + nulls
                + ";",
        },
    ]
}

/// The examples as a script for the editor, with each question above its query.
pub fn script(kind: DriverKind) -> String {
    let note = match kind {
        DriverKind::Redis => "#",
        DriverKind::MongoDb => "//",
        _ => "--",
    };
    let mut out = format!(
        "{note} Made-up data. Click in a query and press Run Current,
{note} or ask the AI assistant the question above it.
"
    );
    for e in examples(kind) {
        out.push_str(&format!("\n{note} {}\n{}\n", e.question, e.query));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gaps_that_the_questions_are_about() {
        for day in ["2026-12-27", "2027-03-01", "2028-02-29"] {
            let today: NaiveDate = day.parse().unwrap();
            let orders = orders(today);
            assert_eq!(orders.len(), 60);
            assert!(orders.iter().all(|o| o.customer != 11 && o.product != 10));
            assert!(orders.iter().all(|o| (1..=12).contains(&o.customer) && (1..=9).contains(&o.product) && (1..=4).contains(&o.quantity)));
            let last = |c: i32| orders.iter().filter(|o| o.customer == c).map(|o| o.ordered_on).max().unwrap();
            assert!(last(4) < today - Days::new(60), "{}", last(4));
            assert!(orders.iter().all(|o| o.ordered_on < today));
        }
        // Whoever referred a customer comes first, so rows can go in one by one.
        assert!(CUSTOMERS.iter().all(|c| c.referred_by.is_none_or(|r| r < c.id)));
    }

    #[test]
    fn examples_only_read_and_scripts_split() {
        for kind in DriverKind::ALL {
            let examples = examples(kind);
            assert_eq!(examples.len(), 4);
            for e in &examples {
                assert!(crate::sql::is_read_only_for(kind, &e.query), "{kind:?}: {}", e.query);
            }
            assert_eq!(crate::sql::split_for(kind, &script(kind)).len(), 4, "{kind:?}");
            assert!(crate::sql::split_for(kind, &seed(kind, "2026-12-27".parse().unwrap())).len() >= 3);
        }
    }
}
