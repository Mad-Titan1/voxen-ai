#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Proves tenant isolation: one supplier can never read or write another
//! supplier's rows. Needs a Postgres in DATABASE_URL; each test gets its own
//! fresh database with all migrations applied.

use sqlx::{PgPool, Row};
use uuid::Uuid;

async fn make_supplier(pool: &PgPool, name: &str) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query("insert into suppliers (id, name) values ($1, $2)")
        .bind(id)
        .bind(name)
        .execute(pool)
        .await
        .unwrap();
    // Seed a product and customer for this supplier as the owner (bypasses RLS).
    sqlx::query("insert into products (supplier_id, sku, description) values ($1, 'SKU1', $2)")
        .bind(id)
        .bind(format!("{name} product"))
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("insert into customer_accounts (supplier_id, account_code, business_name) values ($1, 'C1', $2)").bind(id).bind(format!("{name} customer")).execute(pool).await.unwrap();
    id
}

async fn count(tx: &mut sqlx::Transaction<'static, sqlx::Postgres>, table: &str) -> i64 {
    sqlx::query(sqlx::AssertSqlSafe(format!("select count(*) from {table}")))
        .fetch_one(&mut **tx)
        .await
        .unwrap()
        .get(0)
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn tenant_sees_only_its_own_rows(pool: PgPool) {
    let a = make_supplier(&pool, "Alpha").await;
    let b = make_supplier(&pool, "Bravo").await;

    let mut tx = db::begin_tenant(&pool, a).await.unwrap();
    assert_eq!(count(&mut tx, "products").await, 1);
    assert_eq!(count(&mut tx, "customer_accounts").await, 1);
    assert_eq!(count(&mut tx, "suppliers").await, 1);
    let desc: String = sqlx::query("select description from products")
        .fetch_one(&mut *tx)
        .await
        .unwrap()
        .get(0);
    assert_eq!(desc, "Alpha product");
    // Even asking for B's rows by id returns nothing.
    let n: i64 = sqlx::query("select count(*) from products where supplier_id = $1")
        .bind(b)
        .fetch_one(&mut *tx)
        .await
        .unwrap()
        .get(0);
    assert_eq!(n, 0);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn tenant_cannot_write_other_tenants_rows(pool: PgPool) {
    let a = make_supplier(&pool, "Alpha").await;
    let b = make_supplier(&pool, "Bravo").await;

    // Insert pretending to be B: rejected by the policy's WITH CHECK.
    let mut tx = db::begin_tenant(&pool, a).await.unwrap();
    let err = sqlx::query(
        "insert into products (supplier_id, sku, description) values ($1, 'X', 'sneaky')",
    )
    .bind(b)
    .execute(&mut *tx)
    .await;
    assert!(err.is_err(), "insert for another supplier must fail");
    tx.rollback().await.unwrap();

    // Update and delete everything: only A's rows are touched.
    let mut tx = db::begin_tenant(&pool, a).await.unwrap();
    let updated = sqlx::query("update products set description = 'hacked'")
        .execute(&mut *tx)
        .await
        .unwrap()
        .rows_affected();
    assert_eq!(updated, 1);
    let deleted = sqlx::query("delete from customer_accounts")
        .execute(&mut *tx)
        .await
        .unwrap()
        .rows_affected();
    assert_eq!(deleted, 1);
    // Moving a row to B is also rejected.
    let moved = sqlx::query("update products set supplier_id = $1")
        .bind(b)
        .execute(&mut *tx)
        .await;
    assert!(moved.is_err(), "moving a row to another supplier must fail");
    tx.rollback().await.unwrap();

    let b_desc: String = sqlx::query("select description from products where supplier_id = $1")
        .bind(b)
        .fetch_one(&pool)
        .await
        .unwrap()
        .get(0);
    assert_eq!(b_desc, "Bravo product");
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn no_supplier_set_means_no_rows(pool: PgPool) {
    make_supplier(&pool, "Alpha").await;
    let mut tx = pool.begin().await.unwrap();
    sqlx::query("set local role voxen_app")
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(count(&mut tx, "products").await, 0);
    assert_eq!(count(&mut tx, "suppliers").await, 0);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn tenant_role_cannot_touch_platform_tables(pool: PgPool) {
    let a = make_supplier(&pool, "Alpha").await;
    let mut tx = db::begin_tenant(&pool, a).await.unwrap();
    // Platform tables are not granted to the tenant role at all.
    let users = sqlx::query("select count(*) from users")
        .fetch_one(&mut *tx)
        .await;
    assert!(users.is_err(), "tenant role must not read users");
    tx.rollback().await.unwrap();

    let mut tx = db::begin_tenant(&pool, a).await.unwrap();
    // It may queue jobs, but never read their payloads (other suppliers' data).
    let jobs = sqlx::query("select payload from jobs limit 1")
        .fetch_optional(&mut *tx)
        .await;
    assert!(jobs.is_err(), "tenant role must not read job payloads");
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn every_tenant_table_has_rls_and_a_policy(pool: PgPool) {
    // Guards future migrations: any table with supplier_id must be protected.
    let rows = sqlx::query(
        "select c.relname, c.relrowsecurity, exists (select 1 from pg_policies p where p.tablename = c.relname) as has_policy
         from pg_class c join pg_namespace n on n.oid = c.relnamespace
         where n.nspname = 'public' and c.relkind = 'r'
           and exists (select 1 from information_schema.columns col where col.table_name = c.relname and col.column_name = 'supplier_id')",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(
        rows.len() >= 25,
        "expected the tenant tables, found {}",
        rows.len()
    );
    for r in rows {
        let name: String = r.get(0);
        assert!(
            r.get::<bool, _>(1),
            "{name} does not have row level security enabled"
        );
        assert!(r.get::<bool, _>(2), "{name} has no policy");
    }
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn issued_invoices_are_immutable(pool: PgPool) {
    let a = make_supplier(&pool, "Alpha").await;
    let mut tx = db::begin_tenant(&pool, a).await.unwrap();
    sqlx::query("insert into invoices (supplier_id, number, subtotal_cents, vat_cents, total_cents, snapshot) values ($1, 1, 100, 15, 115, '{}')").bind(a).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    // Even the owner role cannot change or delete it.
    assert!(
        sqlx::query("update invoices set total_cents = 1")
            .execute(&pool)
            .await
            .is_err()
    );
    assert!(
        sqlx::query("delete from invoices")
            .execute(&pool)
            .await
            .is_err()
    );
}
