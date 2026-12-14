#![allow(clippy::unwrap_used, clippy::expect_used)]
//! The seed loads, is repeatable, and its money adds up.

use sqlx::{PgPool, Row};

const CATALOGUE: &str = include_str!("../../../../../seed/catalogue.json");

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn seed_is_complete_repeatable_and_consistent(pool: PgPool) {
    let now = chrono::Utc::now();
    let first = db::seed::seed_mzansi(&pool, CATALOGUE, now).await.unwrap();
    assert_eq!(first.products, 200);
    assert_eq!(first.customers, 50);
    assert_eq!(first.routes, 3);
    assert_eq!(first.price_lists, 2);
    assert!(
        first.orders > 500,
        "expected 6 months of orders, got {}",
        first.orders
    );
    let second = db::seed::seed_mzansi(&pool, CATALOGUE, now).await.unwrap();
    assert_eq!(first.orders, second.orders);

    let mut tx = db::begin_tenant(&pool, db::seed::MZANSI_SUPPLIER_ID)
        .await
        .unwrap();
    let langs: Vec<String> =
        sqlx::query("select distinct language from product_spoken_names order by 1")
            .fetch_all(&mut *tx)
            .await
            .unwrap()
            .iter()
            .map(|r| r.get(0))
            .collect();
    assert_eq!(langs, ["af-ZA", "en-ZA", "zu-ZA"]);
    let bad: i64 = sqlx::query(
        "select count(*) from orders o join (select order_id, sum(line_total_cents) s from order_lines group by order_id) l on l.order_id = o.id
         where o.subtotal_cents <> l.s or o.total_cents <> o.subtotal_cents + o.vat_cents",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap()
    .get(0);
    assert_eq!(bad, 0, "orders whose totals don't add up");
    let oldest_days: f64 = sqlx::query(
        "select (extract(epoch from now() - min(created_at)) / 86400)::float8 from orders",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap()
    .get(0);
    assert!(oldest_days > 150.0, "history should span about six months");
}
