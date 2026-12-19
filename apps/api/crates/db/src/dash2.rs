//! Dashboard queries: products, spoken names, settings, team, tasks, reports.

use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use serde::Serialize;
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

// ---------- products ----------

#[derive(Debug, Serialize, ToSchema)]
pub struct ProductRow {
    pub id: Uuid,
    pub sku: String,
    pub description: String,
    pub brand: Option<String>,
    pub pack_size: Option<String>,
    pub active: bool,
    pub available: i64,
    /// Default price list, lowest quantity tier.
    pub price_excl_vat_cents: Option<i64>,
    pub pending_names: i64,
}

/// # Errors
/// Database error.
pub async fn list_products(
    conn: &mut PgConnection,
    q: Option<&str>,
    only_active: bool,
    limit: i64,
    offset: i64,
) -> Result<(Vec<ProductRow>, i64), sqlx::Error> {
    let q = q.map(|s| format!("%{}%", s.trim().to_lowercase()));
    let rows = sqlx::query_as!(
        ProductRow,
        r#"select p.id, p.sku, p.description, p.brand, p.pack_size, p.active,
                  coalesce((select sum(on_hand - reserved) from stock_levels s where s.product_id = p.id), 0)::bigint as "available!",
                  (select i.price_excl_vat_cents from price_list_items i join price_lists l on l.id = i.price_list_id
                    where l.is_default and i.product_id = p.id order by i.min_qty limit 1) as "price_excl_vat_cents?",
                  (select count(*) from product_spoken_names n where n.product_id = p.id and not n.approved) as "pending_names!"
           from products p
           where (not $2 or p.active)
             and ($1::text is null or lower(p.description) like $1 or lower(p.sku) like $1 or lower(coalesce(p.brand, '')) like $1
                  or exists (select 1 from product_spoken_names n where n.product_id = p.id and lower(n.phrase) like $1))
           order by p.sku limit $3 offset $4"#,
        q,
        only_active,
        limit,
        offset
    )
    .fetch_all(&mut *conn)
    .await?;
    let total = sqlx::query_scalar!(
        r#"select count(*) as "n!" from products p where (not $2 or p.active)
             and ($1::text is null or lower(p.description) like $1 or lower(p.sku) like $1 or lower(coalesce(p.brand, '')) like $1
                  or exists (select 1 from product_spoken_names n where n.product_id = p.id and lower(n.phrase) like $1))"#,
        q,
        only_active
    )
    .fetch_one(conn)
    .await?;
    Ok((rows, total))
}

/// # Errors
/// Database error.
pub async fn product(conn: &mut PgConnection, id: Uuid) -> Result<Option<ProductRow>, sqlx::Error> {
    sqlx::query_as!(
        ProductRow,
        r#"select p.id, p.sku, p.description, p.brand, p.pack_size, p.active,
                  coalesce((select sum(on_hand - reserved) from stock_levels s where s.product_id = p.id), 0)::bigint as "available!",
                  (select i.price_excl_vat_cents from price_list_items i join price_lists l on l.id = i.price_list_id
                    where l.is_default and i.product_id = p.id order by i.min_qty limit 1) as "price_excl_vat_cents?",
                  (select count(*) from product_spoken_names n where n.product_id = p.id and not n.approved) as "pending_names!"
           from products p where p.id = $1"#,
        id
    )
    .fetch_optional(conn)
    .await
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PriceRow {
    pub price_list_id: Uuid,
    pub price_list_name: String,
    pub min_qty: i32,
    pub price_excl_vat_cents: i64,
}

/// # Errors
/// Database error.
pub async fn product_prices(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Vec<PriceRow>, sqlx::Error> {
    sqlx::query_as!(
        PriceRow,
        "select i.price_list_id, l.name as price_list_name, i.min_qty, i.price_excl_vat_cents
         from price_list_items i join price_lists l on l.id = i.price_list_id
         where i.product_id = $1 order by l.is_default desc, l.name, i.min_qty",
        id
    )
    .fetch_all(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn set_price(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    product_id: Uuid,
    list: Uuid,
    min_qty: i32,
    cents: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "insert into price_list_items (supplier_id, price_list_id, product_id, min_qty, price_excl_vat_cents) values ($1, $2, $3, $4, $5)
         on conflict (price_list_id, product_id, min_qty) do update set price_excl_vat_cents = excluded.price_excl_vat_cents",
        supplier_id,
        list,
        product_id,
        min_qty,
        cents
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// # Errors
/// Database error.
pub async fn delete_price(
    conn: &mut PgConnection,
    product_id: Uuid,
    list: Uuid,
    min_qty: i32,
) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query!(
        "delete from price_list_items where product_id = $1 and price_list_id = $2 and min_qty = $3",
        product_id,
        list,
        min_qty
    )
    .execute(conn)
    .await?
    .rows_affected()
        > 0)
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SpokenNameRow {
    pub id: Uuid,
    pub product_id: Uuid,
    pub sku: String,
    pub description: String,
    pub phrase: String,
    pub language: String,
    pub source: String,
    pub approved: bool,
    pub created_at: DateTime<Utc>,
}

/// Names for one product, or (product `None`) every learned name waiting for approval.
///
/// # Errors
/// Database error.
pub async fn spoken_names(
    conn: &mut PgConnection,
    product: Option<Uuid>,
) -> Result<Vec<SpokenNameRow>, sqlx::Error> {
    sqlx::query_as!(
        SpokenNameRow,
        "select n.id, n.product_id, p.sku, p.description, n.phrase, n.language, n.source, n.approved, n.created_at
         from product_spoken_names n join products p on p.id = n.product_id
         where ($1::uuid is not null and n.product_id = $1) or ($1::uuid is null and not n.approved)
         order by n.approved, n.language, n.phrase limit 500",
        product
    )
    .fetch_all(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn add_spoken_name(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    product_id: Uuid,
    phrase: &str,
    language: &str,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar!(
        "insert into product_spoken_names (supplier_id, product_id, phrase, language, source, approved) values ($1, $2, lower(trim($3)), $4, 'staff', true)
         on conflict (product_id, phrase, language) do update set approved = true returning id",
        supplier_id,
        product_id,
        phrase,
        language
    )
    .fetch_one(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn approve_spoken_name(
    conn: &mut PgConnection,
    id: Uuid,
    approved: bool,
) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query!(
        "update product_spoken_names set approved = $2 where id = $1",
        id,
        approved
    )
    .execute(conn)
    .await?
    .rows_affected()
        > 0)
}

/// # Errors
/// Database error.
pub async fn delete_spoken_name(conn: &mut PgConnection, id: Uuid) -> Result<bool, sqlx::Error> {
    Ok(
        sqlx::query!("delete from product_spoken_names where id = $1", id)
            .execute(conn)
            .await?
            .rows_affected()
            > 0,
    )
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SubstituteRow {
    pub id: Uuid,
    pub product_id: Uuid,
    pub sku: String,
    pub description: String,
    pub rank: i32,
}

/// # Errors
/// Database error.
pub async fn substitutes(
    conn: &mut PgConnection,
    product_id: Uuid,
) -> Result<Vec<SubstituteRow>, sqlx::Error> {
    sqlx::query_as!(
        SubstituteRow,
        "select s.id, s.substitute_product_id as product_id, p.sku, p.description, s.rank
         from substitutions s join products p on p.id = s.substitute_product_id where s.product_id = $1 order by s.rank, p.sku",
        product_id
    )
    .fetch_all(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn add_substitute(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    product_id: Uuid,
    sub: Uuid,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar!(
        "insert into substitutions (supplier_id, product_id, substitute_product_id, rank)
         values ($1, $2, $3, coalesce((select max(rank) + 1 from substitutions where product_id = $2), 1))
         on conflict (product_id, substitute_product_id) do update set rank = substitutions.rank returning id",
        supplier_id,
        product_id,
        sub
    )
    .fetch_one(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn delete_substitute(conn: &mut PgConnection, id: Uuid) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query!("delete from substitutions where id = $1", id)
        .execute(conn)
        .await?
        .rows_affected()
        > 0)
}

#[derive(Debug, Serialize, ToSchema)]
pub struct StockRow {
    pub warehouse: String,
    pub on_hand: i32,
    pub reserved: i32,
    pub synced_at: Option<DateTime<Utc>>,
}

/// # Errors
/// Database error.
pub async fn stock(
    conn: &mut PgConnection,
    product_id: Uuid,
) -> Result<Vec<StockRow>, sqlx::Error> {
    sqlx::query_as!(
        StockRow,
        "select warehouse, on_hand, reserved, synced_at from stock_levels where product_id = $1 order by warehouse",
        product_id
    )
    .fetch_all(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn set_stock(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    product_id: Uuid,
    warehouse: &str,
    on_hand: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "insert into stock_levels (supplier_id, product_id, warehouse, on_hand) values ($1, $2, $3, $4)
         on conflict (product_id, warehouse) do update set on_hand = excluded.on_hand",
        supplier_id,
        product_id,
        warehouse,
        on_hand
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// # Errors
/// Database error.
pub async fn update_product(
    conn: &mut PgConnection,
    id: Uuid,
    description: Option<&str>,
    pack_size: Option<&str>,
    brand: Option<&str>,
    active: Option<bool>,
) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query!(
        "update products set description = coalesce($2, description), pack_size = coalesce($3, pack_size),
           brand = coalesce($4, brand), active = coalesce($5, active) where id = $1",
        id,
        description,
        pack_size,
        brand,
        active
    )
    .execute(conn)
    .await?
    .rows_affected()
        > 0)
}

/// # Errors
/// Database error (duplicate SKU).
pub async fn create_product(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    sku: &str,
    description: &str,
    pack_size: Option<&str>,
    brand: Option<&str>,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar!(
        "insert into products (supplier_id, sku, description, pack_size, brand) values ($1, upper(trim($2)), trim($3), $4, $5) returning id",
        supplier_id,
        sku,
        description,
        pack_size,
        brand
    )
    .fetch_one(conn)
    .await
}

// ---------- specials, routes, price lists ----------

#[derive(Debug, Serialize, ToSchema)]
pub struct SpecialRow {
    pub id: Uuid,
    pub product_id: Uuid,
    pub sku: String,
    pub description: String,
    /// percent_off_bp | amount_off_cents | fixed_price_cents
    pub discount_type: String,
    pub value: i64,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub pitch_text: Option<String>,
    pub active_now: bool,
}

/// # Errors
/// Database error.
pub async fn specials(conn: &mut PgConnection) -> Result<Vec<SpecialRow>, sqlx::Error> {
    sqlx::query_as!(
        SpecialRow,
        r#"select s.id, s.product_id, p.sku, p.description, s.discount_type, s.value, s.starts_at, s.ends_at, s.pitch_text,
                  (now() between s.starts_at and s.ends_at) as "active_now!"
           from specials s join products p on p.id = s.product_id where s.ends_at > now() - interval '30 days'
           order by s.starts_at desc"#
    )
    .fetch_all(conn)
    .await
}

/// # Errors
/// Database error.
#[allow(clippy::too_many_arguments)]
pub async fn add_special(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    product_id: Uuid,
    kind: &str,
    value: i64,
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
    pitch: Option<&str>,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar!(
        "insert into specials (supplier_id, product_id, discount_type, value, starts_at, ends_at, pitch_text) values ($1, $2, $3, $4, $5, $6, $7) returning id",
        supplier_id,
        product_id,
        kind,
        value,
        starts_at,
        ends_at,
        pitch
    )
    .fetch_one(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn delete_special(conn: &mut PgConnection, id: Uuid) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query!("delete from specials where id = $1", id)
        .execute(conn)
        .await?
        .rows_affected()
        > 0)
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RouteDayRow {
    pub route_id: Uuid,
    /// ISO weekday: 1 = Monday.
    pub weekday: i16,
    /// On the day before delivery.
    pub cut_off_time: NaiveTime,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct NamedRow {
    pub id: Uuid,
    pub name: String,
    pub is_default: bool,
}

/// # Errors
/// Database error.
pub async fn routes(
    conn: &mut PgConnection,
) -> Result<(Vec<NamedRow>, Vec<RouteDayRow>), sqlx::Error> {
    let routes = sqlx::query_as!(
        NamedRow,
        r#"select id, name, false as "is_default!" from routes order by name"#
    )
    .fetch_all(&mut *conn)
    .await?;
    let days = sqlx::query_as!(
        RouteDayRow,
        "select route_id, weekday, cut_off_time from route_days order by route_id, weekday"
    )
    .fetch_all(conn)
    .await?;
    Ok((routes, days))
}

/// Creates or replaces a route and its delivery days.
///
/// # Errors
/// Database error.
pub async fn save_route(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    id: Option<Uuid>,
    name: &str,
    days: &[(i16, NaiveTime)],
) -> Result<Uuid, sqlx::Error> {
    let id = match id {
        Some(id) => {
            sqlx::query!("update routes set name = $2 where id = $1", id, name)
                .execute(&mut *conn)
                .await?;
            id
        }
        None => {
            sqlx::query_scalar!(
                "insert into routes (supplier_id, name) values ($1, $2) returning id",
                supplier_id,
                name
            )
            .fetch_one(&mut *conn)
            .await?
        }
    };
    sqlx::query!("delete from route_days where route_id = $1", id)
        .execute(&mut *conn)
        .await?;
    for (wd, cut) in days {
        sqlx::query!(
            "insert into route_days (supplier_id, route_id, weekday, cut_off_time) values ($1, $2, $3, $4)",
            supplier_id,
            id,
            wd,
            cut
        )
        .execute(&mut *conn)
        .await?;
    }
    Ok(id)
}

/// # Errors
/// Database error (route still used by customers).
pub async fn delete_route(conn: &mut PgConnection, id: Uuid) -> Result<bool, sqlx::Error> {
    sqlx::query!(
        "update customer_accounts set route_id = null where route_id = $1",
        id
    )
    .execute(&mut *conn)
    .await?;
    Ok(sqlx::query!("delete from routes where id = $1", id)
        .execute(conn)
        .await?
        .rows_affected()
        > 0)
}

/// # Errors
/// Database error.
pub async fn price_lists(conn: &mut PgConnection) -> Result<Vec<NamedRow>, sqlx::Error> {
    sqlx::query_as!(
        NamedRow,
        "select id, name, is_default from price_lists order by is_default desc, name"
    )
    .fetch_all(conn)
    .await
}

// ---------- supplier settings ----------

#[derive(Debug, Serialize, ToSchema)]
pub struct SupplierRow {
    pub id: Uuid,
    pub name: String,
    pub trading_name: Option<String>,
    pub vat_number: Option<String>,
    pub address: Option<String>,
    pub plan: String,
    #[schema(value_type = Object)]
    pub settings: serde_json::Value,
}

/// # Errors
/// Database error.
pub async fn supplier(conn: &mut PgConnection) -> Result<Option<SupplierRow>, sqlx::Error> {
    sqlx::query_as!(
        SupplierRow,
        "select id, name, trading_name, vat_number, address, plan, settings from suppliers where id = current_supplier_id()"
    )
    .fetch_optional(conn)
    .await
}

/// Merges `patch` into the settings JSON and updates the business details given.
///
/// # Errors
/// Database error.
pub async fn update_supplier(
    conn: &mut PgConnection,
    trading_name: Option<&str>,
    vat_number: Option<&str>,
    address: Option<&str>,
    patch: &serde_json::Value,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "update suppliers set trading_name = coalesce($1, trading_name), vat_number = coalesce($2, vat_number),
           address = coalesce($3, address), settings = settings || $4 where id = current_supplier_id()",
        trading_name,
        vat_number,
        address,
        patch
    )
    .execute(conn)
    .await?;
    Ok(())
}

// ---------- team (users table is not tenant-scoped: owner connection) ----------

#[derive(Debug, Serialize, ToSchema)]
pub struct TeamMember {
    pub user_id: Uuid,
    pub email: String,
    pub name: Option<String>,
    pub role: String,
    pub totp_enabled: bool,
    pub last_login_at: Option<DateTime<Utc>>,
}

/// # Errors
/// Database error.
pub async fn system_team(
    conn: &mut PgConnection,
    supplier_id: Uuid,
) -> Result<Vec<TeamMember>, sqlx::Error> {
    sqlx::query_as!(
        TeamMember,
        "select u.id as user_id, u.email, u.name, m.role, u.totp_enabled, u.last_login_at
         from memberships m join users u on u.id = m.user_id where m.supplier_id = $1 order by u.email",
        supplier_id
    )
    .fetch_all(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn system_set_membership(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    user_id: Uuid,
    role: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "insert into memberships (supplier_id, user_id, role) values ($1, $2, $3)
         on conflict (supplier_id, user_id) do update set role = excluded.role",
        supplier_id,
        user_id,
        role
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// # Errors
/// Database error.
pub async fn system_remove_membership(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    user_id: Uuid,
) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query!(
        "delete from memberships where supplier_id = $1 and user_id = $2",
        supplier_id,
        user_id
    )
    .execute(conn)
    .await?
    .rows_affected()
        > 0)
}

// ---------- tasks ----------

#[derive(Debug, Serialize, ToSchema)]
pub struct TaskRow {
    pub id: Uuid,
    #[serde(rename = "type")]
    pub kind: String,
    pub reason: Option<String>,
    pub body: String,
    pub status: String,
    pub customer_account_id: Option<Uuid>,
    pub customer_name: Option<String>,
    pub call_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
}

/// # Errors
/// Database error.
pub async fn tasks(
    conn: &mut PgConnection,
    status: &str,
    limit: i64,
) -> Result<Vec<TaskRow>, sqlx::Error> {
    sqlx::query_as!(
        TaskRow,
        r#"select t.id as "id!", t.type as "kind!", t.reason, t.body as "body!", t.status as "status!", t.customer_account_id,
                  a.business_name as "customer_name?", t.call_id, t.created_at as "created_at!"
           from tasks t left join customer_accounts a on a.id = t.customer_account_id
           where t.status = $1 order by t.created_at desc limit $2"#,
        status,
        limit
    )
    .fetch_all(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn set_task_status(
    conn: &mut PgConnection,
    id: Uuid,
    status: &str,
    user: Option<Uuid>,
) -> Result<bool, sqlx::Error> {
    Ok(sqlx::query!(
        "update tasks set status = $2, assigned_to = coalesce($3, assigned_to) where id = $1",
        id,
        status,
        user
    )
    .execute(conn)
    .await?
    .rows_affected()
        > 0)
}

// ---------- reports ----------

#[derive(Debug, Serialize, ToSchema)]
pub struct ReportTotals {
    pub calls: i64,
    pub call_minutes: i64,
    pub orders: i64,
    pub order_value_cents: i64,
    pub average_order_cents: i64,
    pub suggestion_lines: i64,
    pub suggestion_value_cents: i64,
    /// Callers who wanted something we didn't have and didn't take a substitute.
    pub lost_sales: i64,
    /// Lost sales valued at the default price list.
    pub lost_sales_value_cents: i64,
    pub callbacks_waiting: i64,
    pub calls_english: i64,
    pub calls_afrikaans: i64,
    pub calls_isizulu: i64,
}

/// # Errors
/// Database error.
pub async fn report_totals(
    conn: &mut PgConnection,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Result<ReportTotals, sqlx::Error> {
    sqlx::query_as!(
        ReportTotals,
        r#"select
             (select count(*) from calls where started_at >= $1 and started_at < $2) as "calls!",
             (select coalesce(sum(duration_s), 0) / 60 from calls where started_at >= $1 and started_at < $2)::bigint as "call_minutes!",
             (select count(*) from orders where created_at >= $1 and created_at < $2 and status not in ('draft','cancelled')) as "orders!",
             (select coalesce(sum(total_cents), 0) from orders where created_at >= $1 and created_at < $2 and status not in ('draft','cancelled'))::bigint as "order_value_cents!",
             (select coalesce(avg(total_cents), 0) from orders where created_at >= $1 and created_at < $2 and status not in ('draft','cancelled'))::bigint as "average_order_cents!",
             (select count(*) from order_lines l join orders o on o.id = l.order_id where l.source = 'suggestion'
                and o.created_at >= $1 and o.created_at < $2 and o.status not in ('draft','cancelled')) as "suggestion_lines!",
             (select coalesce(sum(l.line_total_cents), 0) from order_lines l join orders o on o.id = l.order_id where l.source = 'suggestion'
                and o.created_at >= $1 and o.created_at < $2 and o.status not in ('draft','cancelled'))::bigint as "suggestion_value_cents!",
             (select count(*) from lost_sales where created_at >= $1 and created_at < $2 and not substitute_taken) as "lost_sales!",
             (select coalesce(sum(ls.qty * (select i.price_excl_vat_cents from price_list_items i join price_lists pl on pl.id = i.price_list_id
                                           where pl.is_default and i.product_id = ls.product_id order by i.min_qty limit 1)), 0)
                from lost_sales ls where ls.created_at >= $1 and ls.created_at < $2 and not ls.substitute_taken)::bigint as "lost_sales_value_cents!",
             (select count(*) from tasks where status = 'open' and type in ('callback','unconfirmed_order','order_change')) as "callbacks_waiting!",
             (select count(*) from calls where started_at >= $1 and started_at < $2 and coalesce(language_detected, 'en-ZA') = 'en-ZA') as "calls_english!",
             (select count(*) from calls where started_at >= $1 and started_at < $2 and language_detected = 'af-ZA') as "calls_afrikaans!",
             (select count(*) from calls where started_at >= $1 and started_at < $2 and language_detected = 'zu-ZA') as "calls_isizulu!""#,
        from,
        to
    )
    .fetch_one(conn)
    .await
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DayRow {
    pub day: NaiveDate,
    pub calls: i64,
    pub orders: i64,
    pub order_value_cents: i64,
}

/// Per day in South African time.
///
/// # Errors
/// Database error.
pub async fn report_days(
    conn: &mut PgConnection,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Result<Vec<DayRow>, sqlx::Error> {
    sqlx::query_as!(
        DayRow,
        r#"with days as (
             select generate_series(($1::timestamptz at time zone 'Africa/Johannesburg')::date, (($2::timestamptz - interval '1 second') at time zone 'Africa/Johannesburg')::date, interval '1 day')::date as day)
           select d.day as "day!",
                  (select count(*) from calls c where (c.started_at at time zone 'Africa/Johannesburg')::date = d.day) as "calls!",
                  (select count(*) from orders o where (o.created_at at time zone 'Africa/Johannesburg')::date = d.day and o.status not in ('draft','cancelled')) as "orders!",
                  (select coalesce(sum(o.total_cents), 0) from orders o where (o.created_at at time zone 'Africa/Johannesburg')::date = d.day and o.status not in ('draft','cancelled'))::bigint as "order_value_cents!"
           from days d order by d.day"#,
        from,
        to
    )
    .fetch_all(conn)
    .await
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TopProduct {
    pub sku: String,
    pub description: String,
    pub qty: i64,
    pub value_cents: i64,
}

/// # Errors
/// Database error.
pub async fn report_top_products(
    conn: &mut PgConnection,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Result<Vec<TopProduct>, sqlx::Error> {
    sqlx::query_as!(
        TopProduct,
        r#"select p.sku, p.description, sum(l.qty)::bigint as "qty!", sum(l.line_total_cents)::bigint as "value_cents!"
           from order_lines l join orders o on o.id = l.order_id join products p on p.id = l.product_id
           where o.created_at >= $1 and o.created_at < $2 and o.status not in ('draft','cancelled')
           group by p.sku, p.description order by 4 desc limit 10"#,
        from,
        to
    )
    .fetch_all(conn)
    .await
}

/// Every order line in the period, for the monthly CSV export.
#[derive(Debug)]
pub struct ExportLine {
    pub order_number: Option<i64>,
    pub created_at: DateTime<Utc>,
    pub status: String,
    pub account_code: Option<String>,
    pub business_name: Option<String>,
    pub sku: String,
    pub description: String,
    pub qty: i32,
    pub unit_price_excl_vat_cents: i64,
    pub line_total_cents: i64,
    pub source: String,
}

/// # Errors
/// Database error.
pub async fn export_lines(
    conn: &mut PgConnection,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Result<Vec<ExportLine>, sqlx::Error> {
    sqlx::query_as!(
        ExportLine,
        r#"select o.order_number, o.created_at, o.status, a.account_code as "account_code?", a.business_name as "business_name?",
                  p.sku, p.description, l.qty, l.unit_price_excl_vat_cents, l.line_total_cents, l.source
           from order_lines l join orders o on o.id = l.order_id join products p on p.id = l.product_id
           left join customer_accounts a on a.id = o.customer_account_id
           where o.created_at >= $1 and o.created_at < $2 and o.status not in ('draft','cancelled')
           order by o.created_at, o.id, l.created_at"#,
        from,
        to
    )
    .fetch_all(conn)
    .await
}
