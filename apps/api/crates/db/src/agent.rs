//! Queries behind the voice agent's tools (`/agent/v1/*`).
//!
//! Everything except [`resolve_number`] runs on a tenant transaction from
//! [`crate::begin_tenant`], so row-level security limits it to one supplier.

use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use serde::Serialize;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

/// The supplier that owns a dialled number. Runs as the owner (no tenant yet).
#[derive(Debug, Clone, Serialize)]
pub struct SupplierForNumber {
    pub supplier_id: Uuid,
    pub name: String,
    pub trading_name: Option<String>,
    pub settings: serde_json::Value,
}

/// # Errors
/// Database error.
pub async fn resolve_number(
    pool: &PgPool,
    e164: &str,
) -> Result<Option<SupplierForNumber>, sqlx::Error> {
    sqlx::query_as!(
        SupplierForNumber,
        r#"select s.id as supplier_id, s.name, s.trading_name, s.settings
           from phone_numbers p join suppliers s on s.id = p.supplier_id
           where p.e164 = $1 and p.active and s.status = 'active'"#,
        e164
    )
    .fetch_optional(pool)
    .await
}

/// Supplier settings for the current tenant.
///
/// # Errors
/// Database error.
pub async fn supplier_settings(
    conn: &mut PgConnection,
) -> Result<Option<SupplierForNumber>, sqlx::Error> {
    sqlx::query_as!(
        SupplierForNumber,
        r#"select id as supplier_id, name, trading_name, settings from suppliers where id = current_supplier_id()"#
    )
    .fetch_optional(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn create_call(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    from: Option<&str>,
    to: Option<&str>,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar!(
        "insert into calls (supplier_id, direction, from_e164, to_e164) values ($1, 'inbound', $2, $3) returning id",
        supplier_id,
        from,
        to
    )
    .fetch_one(conn)
    .await
}

#[derive(Debug, Clone, Serialize)]
pub struct CallerMatch {
    pub customer_account_id: Uuid,
    pub contact_id: Option<Uuid>,
    pub account_code: String,
    pub business_name: String,
    pub contact_name: Option<String>,
    pub preferred_language: Option<String>,
    pub can_order: Option<bool>,
    pub account_status: String,
    pub payment_type: String,
}

/// Finds the account whose contact has this phone number.
///
/// # Errors
/// Database error.
pub async fn caller_by_phone(
    conn: &mut PgConnection,
    phone: &str,
) -> Result<Option<CallerMatch>, sqlx::Error> {
    sqlx::query_as!(
        CallerMatch,
        r#"select a.id as customer_account_id, c.id as "contact_id?", a.account_code, a.business_name,
                  c.name as "contact_name?", c.preferred_language as "preferred_language?", c.can_order as "can_order?",
                  a.status as account_status, a.payment_type
           from customer_contacts c join customer_accounts a on a.id = c.customer_account_id
           where c.phone_e164 = $1 and a.status <> 'closed'
           order by c.can_order desc, c.created_at limit 1"#,
        phone
    )
    .fetch_optional(conn)
    .await
}

/// Finds an account by its code ("SPA001"), case-insensitive.
///
/// # Errors
/// Database error.
pub async fn account_by_code(
    conn: &mut PgConnection,
    code: &str,
) -> Result<Option<CallerMatch>, sqlx::Error> {
    sqlx::query_as!(
        CallerMatch,
        r#"select a.id as customer_account_id, null::uuid as "contact_id?", a.account_code, a.business_name,
                  null::text as "contact_name?", null::text as "preferred_language?", null::bool as "can_order?",
                  a.status as account_status, a.payment_type
           from customer_accounts a
           where upper(a.account_code) = upper(replace($1, ' ', '')) and a.status <> 'closed'"#,
        code
    )
    .fetch_optional(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn set_call_customer(
    conn: &mut PgConnection,
    call_id: Uuid,
    account_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "update calls set customer_account_id = $2 where id = $1",
        call_id,
        account_id
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// # Errors
/// Database error.
pub async fn create_task(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    kind: &str,
    call_id: Option<Uuid>,
    account_id: Option<Uuid>,
    body: &str,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar!(
        "insert into tasks (supplier_id, type, call_id, customer_account_id, body) values ($1, $2, $3, $4, $5) returning id",
        supplier_id,
        kind,
        call_id,
        account_id,
        body
    )
    .fetch_one(conn)
    .await
}

#[derive(Debug, Clone, Serialize)]
pub struct ProductHit {
    pub product_id: Uuid,
    pub sku: String,
    pub description: String,
    pub pack_size: Option<String>,
    pub matched_phrase: String,
    /// 0.0 to 1.0. Below the agent's threshold the caller must be asked.
    pub confidence: f32,
}

/// Fuzzy search over approved spoken names, descriptions and SKUs.
///
/// Scores each candidate by the best of: trigram similarity to what was heard,
/// trigram similarity to the normalised form ("2L" -> "two litre"), and
/// similarity of Double Metaphone codes (sound-alike STT errors). Products the
/// customer bought in the last 90 days get a small boost.
///
/// # Errors
/// Database error.
pub async fn search_products(
    conn: &mut PgConnection,
    raw: &str,
    normalized: &str,
    code: Option<&str>,
    customer_account_id: Option<Uuid>,
    limit: i64,
) -> Result<Vec<ProductHit>, sqlx::Error> {
    sqlx::query_as!(
        ProductHit,
        r#"with q as (select lower(trim($1)) as raw, lower(trim($2)) as norm, voxen_phonetic($2) as ph),
           candidates as (
             select n.product_id, n.phrase as matched,
                    greatest(
                      similarity(lower(n.phrase), q.raw), word_similarity(q.raw, lower(n.phrase)) * 0.9,
                      similarity(lower(n.phrase), q.norm), word_similarity(q.norm, lower(n.phrase)) * 0.9,
                      case when q.ph <> '' then similarity(n.phonetic, q.ph) * 0.85 else 0 end
                    ) as score
             from product_spoken_names n, q where n.approved
             union all
             select p.id, p.description,
                    greatest(
                      similarity(lower(p.description), q.raw), word_similarity(q.raw, lower(p.description)) * 0.85,
                      similarity(lower(p.description), q.norm) * 0.95,
                      case when q.ph <> '' then similarity(p.phonetic, q.ph) * 0.75 else 0 end
                    )
             from products p, q
             union all
             select p.id, p.sku, 1.0 from products p, q where lower(p.sku) = replace(q.raw, ' ', '') or lower(p.sku) = $5
           ),
           best as (
             select distinct on (product_id) product_id, matched, score from candidates order by product_id, score desc
           ),
           history as (
             select distinct l.product_id from order_lines l join orders o on o.id = l.order_id
             where o.customer_account_id = $3 and o.created_at > now() - interval '90 days'
           )
           select p.id as "product_id!", p.sku as "sku!", p.description as "description!", p.pack_size,
                  b.matched as "matched_phrase!",
                  least(1.0, b.score + case when h.product_id is not null then 0.08 else 0 end)::real as "confidence!"
           from best b join products p on p.id = b.product_id
           left join history h on h.product_id = p.id
           where p.active and b.score > 0.2
           order by 6 desc, p.sku limit $4"#,
        raw,
        normalized,
        customer_account_id,
        limit,
        code
    )
    .fetch_all(conn)
    .await
}

/// Remembers what a caller said for a product, for staff to approve in the
/// spoken-names editor. Does nothing if that phrase is already known.
///
/// # Errors
/// Database error.
pub async fn learn_spoken_name(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    product_id: Uuid,
    phrase: &str,
    language: &str,
) -> Result<bool, sqlx::Error> {
    let phrase = phrase.trim().to_lowercase();
    if phrase.len() < 3 || phrase.len() > 80 {
        return Ok(false);
    }
    let r = sqlx::query!(
        "insert into product_spoken_names (supplier_id, product_id, phrase, language, source, approved)
         select $1, $2, $3, $4, 'learned', false
         where not exists (select 1 from product_spoken_names where product_id = $2 and lower(phrase) = $3)
         on conflict do nothing",
        supplier_id,
        product_id,
        phrase,
        language
    )
    .execute(conn)
    .await?;
    Ok(r.rows_affected() > 0)
}

#[derive(Debug, Clone, Serialize)]
pub struct CustomerPricing {
    pub price_list_id: Option<Uuid>,
    pub credit_limit_cents: i64,
    pub balance_cents: i64,
    pub overdue_cents: i64,
    pub payment_type: String,
    pub route_id: Option<Uuid>,
}

/// # Errors
/// Database error.
pub async fn customer_pricing(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<CustomerPricing>, sqlx::Error> {
    sqlx::query_as!(
        CustomerPricing,
        "select price_list_id, credit_limit_cents, balance_cents, overdue_cents, payment_type, route_id from customer_accounts where id = $1",
        account_id
    )
    .fetch_optional(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn default_price_list(conn: &mut PgConnection) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!("select id from price_lists where is_default")
        .fetch_optional(conn)
        .await
}

#[derive(Debug, Clone)]
pub struct ProductForSale {
    pub id: Uuid,
    pub sku: String,
    pub description: String,
    pub pack_size: Option<String>,
    pub vat_applicable: bool,
    pub active: bool,
    pub available: i64,
}

/// # Errors
/// Database error.
pub async fn product_for_sale(
    conn: &mut PgConnection,
    product_id: Uuid,
) -> Result<Option<ProductForSale>, sqlx::Error> {
    sqlx::query_as!(
        ProductForSale,
        r#"select p.id, p.sku, p.description, p.pack_size, p.vat_applicable, p.active,
                  coalesce((select sum(on_hand - reserved) from stock_levels s where s.product_id = p.id), 0)::bigint as "available!"
           from products p where p.id = $1"#,
        product_id
    )
    .fetch_optional(conn)
    .await
}

#[derive(Debug, Clone)]
pub struct TierRow {
    pub min_qty: i32,
    pub price_excl_vat_cents: i64,
}

/// # Errors
/// Database error.
pub async fn price_tiers(
    conn: &mut PgConnection,
    price_list_id: Uuid,
    product_id: Uuid,
) -> Result<Vec<TierRow>, sqlx::Error> {
    sqlx::query_as!(
        TierRow,
        "select min_qty, price_excl_vat_cents from price_list_items where price_list_id = $1 and product_id = $2",
        price_list_id,
        product_id
    )
    .fetch_all(conn)
    .await
}

#[derive(Debug, Clone)]
pub struct SpecialRow {
    pub discount_type: String,
    pub value: i64,
    pub pitch_text: Option<String>,
}

/// The best currently running special for a product, if any.
///
/// # Errors
/// Database error.
pub async fn active_special(
    conn: &mut PgConnection,
    product_id: Uuid,
    now: DateTime<Utc>,
) -> Result<Option<SpecialRow>, sqlx::Error> {
    sqlx::query_as!(
        SpecialRow,
        "select discount_type, value, pitch_text from specials where product_id = $1 and starts_at <= $2 and ends_at > $2 order by created_at desc limit 1",
        product_id,
        now
    )
    .fetch_optional(conn)
    .await
}

#[derive(Debug, Clone, Serialize)]
pub struct SubstituteRow {
    pub product_id: Uuid,
    pub description: String,
    pub available: i64,
}

/// In-stock substitutes for a product, best first.
///
/// # Errors
/// Database error.
pub async fn substitutes(
    conn: &mut PgConnection,
    product_id: Uuid,
) -> Result<Vec<SubstituteRow>, sqlx::Error> {
    sqlx::query_as!(
        SubstituteRow,
        r#"select p.id as product_id, p.description,
                  coalesce((select sum(on_hand - reserved) from stock_levels s where s.product_id = p.id), 0)::bigint as "available!"
           from substitutions x join products p on p.id = x.substitute_product_id
           where x.product_id = $1 and p.active order by x.rank limit 3"#,
        product_id
    )
    .fetch_all(conn)
    .await
}

#[derive(Debug, Clone, Serialize)]
pub struct OrderHeader {
    pub id: Uuid,
    pub customer_account_id: Option<Uuid>,
    pub call_id: Option<Uuid>,
    pub status: String,
    pub verified_caller: bool,
    pub delivery_date: Option<NaiveDate>,
    pub subtotal_cents: i64,
    pub vat_cents: i64,
    pub total_cents: i64,
}

/// # Errors
/// Database error.
pub async fn create_order(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    account_id: Option<Uuid>,
    contact_id: Option<Uuid>,
    call_id: Option<Uuid>,
    verified: bool,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar!(
        "insert into orders (supplier_id, customer_account_id, contact_id, call_id, verified_caller, status) values ($1, $2, $3, $4, $5, 'draft') returning id",
        supplier_id,
        account_id,
        contact_id,
        call_id,
        verified
    )
    .fetch_one(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn order_header(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<OrderHeader>, sqlx::Error> {
    sqlx::query_as!(
        OrderHeader,
        "select id, customer_account_id, call_id, status, verified_caller, delivery_date, subtotal_cents, vat_cents, total_cents from orders where id = $1",
        order_id
    )
    .fetch_optional(conn)
    .await
}

#[derive(Debug, Clone, Serialize)]
pub struct LineRow {
    pub id: Uuid,
    pub product_id: Uuid,
    pub sku: String,
    pub description: String,
    pub qty: i32,
    pub unit_price_excl_vat_cents: i64,
    pub vat_rate_bp: i32,
    pub line_total_cents: i64,
}

/// # Errors
/// Database error.
pub async fn order_lines(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Vec<LineRow>, sqlx::Error> {
    sqlx::query_as!(
        LineRow,
        r#"select l.id, l.product_id, p.sku, p.description, l.qty, l.unit_price_excl_vat_cents, l.vat_rate_bp, l.line_total_cents
           from order_lines l join products p on p.id = l.product_id where l.order_id = $1 order by l.created_at, l.id"#,
        order_id
    )
    .fetch_all(conn)
    .await
}

pub struct NewLine<'a> {
    pub supplier_id: Uuid,
    pub order_id: Uuid,
    pub product_id: Uuid,
    pub qty: i32,
    pub unit_price_excl_vat_cents: i64,
    pub vat_rate_bp: i32,
    pub line_total_cents: i64,
    pub spoken_text: Option<&'a str>,
    pub match_confidence: Option<f32>,
    pub source: &'a str,
}

/// # Errors
/// Database error.
pub async fn insert_line(conn: &mut PgConnection, l: &NewLine<'_>) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar!(
        "insert into order_lines (supplier_id, order_id, product_id, qty, unit_price_excl_vat_cents, vat_rate_bp, line_total_cents, spoken_text, match_confidence, source)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) returning id",
        l.supplier_id,
        l.order_id,
        l.product_id,
        l.qty,
        l.unit_price_excl_vat_cents,
        l.vat_rate_bp,
        l.line_total_cents,
        l.spoken_text,
        l.match_confidence,
        l.source
    )
    .fetch_one(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn update_line(
    conn: &mut PgConnection,
    line_id: Uuid,
    qty: i32,
    unit_price: i64,
    line_total: i64,
) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query!(
        "update order_lines set qty = $2, unit_price_excl_vat_cents = $3, line_total_cents = $4 where id = $1",
        line_id,
        qty,
        unit_price,
        line_total
    )
    .execute(conn)
    .await?
    .rows_affected())
}

/// # Errors
/// Database error.
pub async fn delete_line(
    conn: &mut PgConnection,
    order_id: Uuid,
    line_id: Uuid,
) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query!(
        "delete from order_lines where id = $1 and order_id = $2",
        line_id,
        order_id
    )
    .execute(conn)
    .await?
    .rows_affected())
}

/// # Errors
/// Database error.
pub async fn set_order_totals(
    conn: &mut PgConnection,
    order_id: Uuid,
    subtotal: i64,
    vat: i64,
    total: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "update orders set subtotal_cents = $2, vat_cents = $3, total_cents = $4 where id = $1",
        order_id,
        subtotal,
        vat,
        total
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// # Errors
/// Database error.
pub async fn set_order_status(
    conn: &mut PgConnection,
    order_id: Uuid,
    status: &str,
    hold_reason: Option<&str>,
    delivery_date: Option<NaiveDate>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "update orders set status = $2, hold_reason = $3, delivery_date = coalesce($4, delivery_date), delivery_type = coalesce(delivery_type, 'delivery') where id = $1",
        order_id,
        status,
        hold_reason,
        delivery_date
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// # Errors
/// Database error.
pub async fn add_hold(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    order_id: Uuid,
    reason: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "insert into holds (supplier_id, order_id, reason) values ($1, $2, $3)",
        supplier_id,
        order_id,
        reason
    )
    .execute(conn)
    .await?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct RouteDayRow {
    pub weekday: i16,
    pub cut_off_time: NaiveTime,
}

/// # Errors
/// Database error.
pub async fn route_days(
    conn: &mut PgConnection,
    route_id: Uuid,
) -> Result<Vec<RouteDayRow>, sqlx::Error> {
    sqlx::query_as!(
        RouteDayRow,
        "select weekday, cut_off_time from route_days where route_id = $1",
        route_id
    )
    .fetch_all(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn queue_message(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    channel: &str,
    template: &str,
    to: &str,
    status: &str,
    order_id: Uuid,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar!(
        r#"insert into messages (supplier_id, channel, template, "to", status, order_id) values ($1, $2, $3, $4, $5, $6) returning id"#,
        supplier_id,
        channel,
        template,
        to,
        status,
        order_id
    )
    .fetch_one(conn)
    .await
}

/// WhatsApp number of the contact who placed the order, if they opted in.
///
/// # Errors
/// Database error.
pub async fn order_whatsapp_number(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    Ok(sqlx::query_scalar!(
        r#"select c.phone_e164 from orders o join customer_contacts c on c.id = o.contact_id where o.id = $1 and c.whatsapp_opt_in"#,
        order_id
    )
    .fetch_optional(conn)
    .await?
    .flatten())
}

pub struct NewTurn<'a> {
    pub supplier_id: Uuid,
    pub call_id: Uuid,
    pub speaker: &'a str,
    pub text: Option<&'a str>,
    pub language: Option<&'a str>,
    pub started_ms: Option<i32>,
    pub latency_ms: Option<i32>,
    pub tool_name: Option<&'a str>,
    pub tool_payload: Option<serde_json::Value>,
}

/// # Errors
/// Database error.
pub async fn log_turn(conn: &mut PgConnection, t: &NewTurn<'_>) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar!(
        "insert into call_turns (supplier_id, call_id, speaker, text_original, text_english, language, started_ms, latency_ms, tool_name, tool_payload)
         values ($1, $2, $3, $4, case when coalesce($5, 'en-ZA') = 'en-ZA' then $4 end, $5, $6, $7, $8, $9) returning id",
        t.supplier_id,
        t.call_id,
        t.speaker,
        t.text,
        t.language,
        t.started_ms,
        t.latency_ms,
        t.tool_name,
        t.tool_payload
    )
    .fetch_one(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn end_call(
    conn: &mut PgConnection,
    call_id: Uuid,
    outcome: &str,
    summary: Option<&str>,
    language: Option<&str>,
) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query!(
        "update calls set ended_at = now(), duration_s = extract(epoch from now() - started_at)::int, outcome = $2, summary = $3, language_detected = coalesce($4, language_detected)
         where id = $1",
        call_id,
        outcome,
        summary,
        language
    )
    .execute(conn)
    .await?
    .rows_affected())
}

#[derive(Debug, Clone, Serialize)]
pub struct UsualLine {
    pub product_id: Uuid,
    pub description: String,
    pub typical_qty: i32,
    pub times_ordered: i64,
}

/// Products in at least half of the customer's last 6 orders, with their typical quantity.
///
/// # Errors
/// Database error.
pub async fn usual_order(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Vec<UsualLine>, sqlx::Error> {
    sqlx::query_as!(
        UsualLine,
        r#"with recent as (
             select id from orders where customer_account_id = $1 and status not in ('draft','cancelled')
             order by created_at desc limit 6
           )
           select l.product_id as "product_id!", p.description as "description!",
                  (percentile_disc(0.5) within group (order by l.qty))::int as "typical_qty!",
                  count(distinct l.order_id) as "times_ordered!"
           from order_lines l join recent r on r.id = l.order_id join products p on p.id = l.product_id
           group by l.product_id, p.description
           having count(distinct l.order_id) * 2 >= (select count(*) from recent)
           order by 4 desc, 2 limit 12"#,
        account_id
    )
    .fetch_all(conn)
    .await
}

#[derive(Debug, Clone, Serialize)]
pub struct SuggestionRow {
    pub product_id: Uuid,
    pub description: String,
    /// usual | frequently_bought_with | special
    pub kind: String,
    pub pitch: Option<String>,
    pub score: f64,
}

/// Candidate suggestions for an order: usual items not yet on it, items often
/// bought with what is on it, and running specials. In stock only, best first.
///
/// # Errors
/// Database error.
pub async fn suggestion_candidates(
    conn: &mut PgConnection,
    order_id: Uuid,
    account_id: Option<Uuid>,
    now: DateTime<Utc>,
) -> Result<Vec<SuggestionRow>, sqlx::Error> {
    sqlx::query_as!(
        SuggestionRow,
        r#"with on_order as (select product_id from order_lines where order_id = $1),
           recent as (
             select id from orders where customer_account_id = $2 and status not in ('draft','cancelled')
             order by created_at desc limit 6
           ),
           usual as (
             select l.product_id, 'usual'::text as kind, null::text as pitch,
                    count(distinct l.order_id)::float8 / greatest((select count(*) from recent), 1) + 1.0 as score
             from order_lines l join recent r on r.id = l.order_id
             group by l.product_id having count(distinct l.order_id) * 2 >= (select count(*) from recent)
           ),
           together as (
             select l2.product_id, 'frequently_bought_with'::text as kind, null::text as pitch,
                    count(*)::float8 / 1000.0 + 0.5 as score
             from order_lines l1 join order_lines l2 on l2.order_id = l1.order_id and l2.product_id <> l1.product_id
             where l1.product_id in (select product_id from on_order)
               and l1.created_at > $3::timestamptz - interval '180 days'
             group by l2.product_id having count(*) >= 5
           ),
           special as (
             select product_id, 'special'::text as kind, pitch_text as pitch, 0.8::float8 as score
             from specials where starts_at <= $3::timestamptz and ends_at > $3::timestamptz
           ),
           alls as (select * from usual union all select * from together union all select * from special),
           best as (select distinct on (product_id) * from alls order by product_id, score desc)
           select p.id as "product_id!", p.description as "description!", b.kind as "kind!", b.pitch, b.score as "score!"
           from best b join products p on p.id = b.product_id
           where p.active and b.product_id not in (select product_id from on_order)
             and coalesce((select sum(on_hand - reserved) from stock_levels s where s.product_id = p.id), 0) > 0
           order by b.score desc, p.description limit 10"#,
        order_id,
        account_id,
        now
    )
    .fetch_all(conn)
    .await
}

#[derive(Debug, Clone, Serialize)]
pub struct RecentOrder {
    pub id: Uuid,
    pub status: String,
    pub delivery_date: Option<NaiveDate>,
    pub total_cents: i64,
    pub created_at: DateTime<Utc>,
    pub lines: i64,
}

/// # Errors
/// Database error.
pub async fn recent_orders(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Vec<RecentOrder>, sqlx::Error> {
    sqlx::query_as!(
        RecentOrder,
        r#"select o.id, o.status, o.delivery_date, o.total_cents, o.created_at,
                  (select count(*) from order_lines l where l.order_id = o.id) as "lines!"
           from orders o where o.customer_account_id = $1 and o.status <> 'draft'
           order by o.created_at desc limit 3"#,
        account_id
    )
    .fetch_all(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn create_handoff_task(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    kind: &str,
    call_id: Uuid,
    account_id: Option<Uuid>,
    reason: &str,
    body: &str,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar!(
        "insert into tasks (supplier_id, type, call_id, customer_account_id, reason, body) values ($1, $2, $3, $4, $5, $6) returning id",
        supplier_id,
        kind,
        call_id,
        account_id,
        reason,
        body
    )
    .fetch_one(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn call_customer(
    conn: &mut PgConnection,
    call_id: Uuid,
) -> Result<Option<Option<Uuid>>, sqlx::Error> {
    sqlx::query_scalar!(
        "select customer_account_id from calls where id = $1",
        call_id
    )
    .fetch_optional(conn)
    .await
}

/// # Errors
/// Database error.
pub async fn set_call_variant(
    conn: &mut PgConnection,
    call_id: Uuid,
    variant: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "update calls set variant = $2 where id = $1",
        call_id,
        variant
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// A caller wanted more than we had. Feeds the "lost sales" report.
///
/// # Errors
/// Database error.
pub async fn record_lost_sale(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    product_id: Uuid,
    qty: i32,
    customer_account_id: Option<Uuid>,
    order_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "insert into lost_sales (supplier_id, product_id, qty, customer_account_id, order_id) values ($1, $2, $3, $4, $5)",
        supplier_id,
        product_id,
        qty,
        customer_account_id,
        order_id
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// When a substitute goes on the order, the earlier lost sale wasn't lost after all.
///
/// # Errors
/// Database error.
pub async fn mark_substitute_taken(
    conn: &mut PgConnection,
    order_id: Uuid,
    added_product: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "update lost_sales set substitute_taken = true where order_id = $1 and not substitute_taken
           and product_id in (select product_id from substitutions where substitute_product_id = $2)",
        order_id,
        added_product
    )
    .execute(conn)
    .await?;
    Ok(())
}
