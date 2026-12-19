//! Accounting: connecting Sage or Xero, the jobs that write orders and invoices to it,
//! the scheduled sync of customers, products, prices and stock, and the settings routes.
//!
//! The order itself never waits on the accounting system. If it is down, the order goes
//! ahead in Voxen, the job retries with backoff, and after three failed tries staff get a
//! task and an alert (once). Nothing is lost.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use chrono::{Duration, Utc};
use db::accounting as qa;
use integrations::ProviderError;
use integrations::accounting::{Accounting, DocLine, SageZa, SalesDoc, Xero};
use integrations::crypto::random_token;
use jobs::{Job, JobError, queues};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::AppState;
use crate::agent::{ApiError, ApiResult};
use crate::auth::Staff;

/// After this many failed tries staff are told (the job keeps retrying up to 10).
const TELL_STAFF_AFTER: i32 = 3;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/accounting", get(get_accounting))
        .route(
            "/api/v1/accounting/settings",
            patch(update_accounting_settings),
        )
        .route("/api/v1/accounting/sage", post(connect_sage))
        .route("/api/v1/accounting/xero/start", post(xero_start))
        .route("/api/v1/accounting/{provider}/sync", post(sync_now))
        .route("/api/v1/accounting/{provider}", delete(disconnect))
        .route("/oauth/xero/callback", get(xero_callback))
}

fn provider_label(p: &str) -> &'static str {
    match p {
        "sage_za" => "Sage Accounting",
        "xero" => "Xero",
        _ => "the accounting system",
    }
}

fn setting<'a>(settings: &'a Value, key: &str) -> Option<&'a str> {
    settings
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

async fn supplier_settings(conn: &mut PgConnection, sid: Uuid) -> Result<Value, sqlx::Error> {
    Ok(qa::supplier_for_invoice(conn, sid)
        .await?
        .map(|s| s.settings)
        .unwrap_or(Value::Null))
}

// ---------- building a client ----------

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error(transparent)]
    Provider(#[from] ProviderError),
    #[error(transparent)]
    Db(#[from] sqlx::Error),
    #[error("{0}")]
    Setup(String),
}

impl From<db::DbError> for ClientError {
    fn from(e: db::DbError) -> Self {
        Self::Db(e.into())
    }
}

/// The client for a supplier's connection. Refreshes and saves Xero tokens first when
/// they are about to expire (in its own committed transaction: Xero rotates refresh
/// tokens, so a new one must never be lost to a later rollback).
///
/// # Errors
/// Missing keys, sealed secrets that don't open, or a refused token refresh.
pub async fn client_for(st: &AppState, c: &qa::Connection) -> Result<Accounting, ClientError> {
    if let Some(fake) = &st.cfg.accounting_fake {
        return Ok(Accounting::Fake(fake.clone()));
    }
    let sealer = st
        .cfg
        .sealer
        .as_ref()
        .ok_or_else(|| ClientError::Setup("ENCRYPTION_KEY is not set".into()))?;
    let open = |b: &Option<Vec<u8>>| -> Result<String, ClientError> {
        let bytes = b
            .as_ref()
            .ok_or_else(|| ClientError::Setup("not connected".into()))?;
        let plain = sealer
            .open(bytes)
            .map_err(|e| ClientError::Setup(e.to_string()))?;
        String::from_utf8(plain).map_err(|e| ClientError::Setup(e.to_string()))
    };
    let mut tx = db::begin_tenant(&st.pool, c.supplier_id).await?;
    let settings = supplier_settings(&mut tx, c.supplier_id).await?;
    match c.provider.as_str() {
        "sage_za" => {
            let key = st
                .cfg
                .sage_api_key
                .as_deref()
                .ok_or_else(|| ClientError::Setup("SAGE_ZA_API_KEY is not set".into()))?;
            let mut s = SageZa::new(
                key,
                &open(&c.username_enc)?,
                &open(&c.password_enc)?,
                c.tenant_ref.clone(),
            );
            s.tax_type_id = settings.get("sage_tax_type_id").and_then(Value::as_i64);
            Ok(Accounting::Sage(s))
        }
        "xero" => {
            let app = st.cfg.xero.clone().ok_or_else(|| {
                ClientError::Setup("XERO_CLIENT_ID / XERO_CLIENT_SECRET are not set".into())
            })?;
            let mut access = open(&c.access_token_enc)?;
            if c.token_expires_at
                .is_none_or(|t| t < Utc::now() + Duration::minutes(2))
            {
                let t = app.refresh(&open(&c.refresh_token_enc)?).await?;
                let seal = |s: &str| {
                    sealer
                        .seal(s.as_bytes())
                        .map_err(|e| ClientError::Setup(e.to_string()))
                };
                qa::save_tokens(
                    &mut tx,
                    c.id,
                    &seal(&t.access_token)?,
                    &seal(&t.refresh_token)?,
                    Utc::now() + Duration::seconds(t.expires_in_secs),
                    None,
                    None,
                )
                .await?;
                tx.commit().await?;
                access = t.access_token;
            }
            Ok(Accounting::Xero(Xero {
                api_url: app.api_url.clone(),
                access_token: access,
                tenant_id: c
                    .tenant_ref
                    .clone()
                    .ok_or_else(|| ClientError::Setup("no Xero organisation".into()))?,
                tenant_name: c.company_name.clone(),
                tax_type: setting(&settings, "xero_tax_type")
                    .unwrap_or("OUTPUT")
                    .into(),
                sales_account: setting(&settings, "xero_sales_account")
                    .unwrap_or("200")
                    .into(),
                http: app.http.clone(),
            }))
        }
        other => Err(ClientError::Setup(format!("unknown provider {other}"))),
    }
}

// ---------- hooks (inside the transaction that changed the order) ----------

/// The order was confirmed: queue writing it to the accounting system, if there is one.
///
/// # Errors
/// Database error.
pub async fn order_confirmed(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    order_id: Uuid,
) -> Result<(), sqlx::Error> {
    if qa::active_connection(conn).await?.is_some() {
        qa::set_order_accounting(conn, order_id, "pending", None, None, None).await?;
        jobs::enqueue(
            conn,
            queues::ACCOUNTING_PUSH_ORDER,
            &json!({"supplier_id": supplier_id, "order_id": order_id}),
            None,
            Some(&format!("acct-push:{order_id}")),
        )
        .await?;
    } else {
        qa::set_order_accounting(conn, order_id, "not_connected", None, None, None).await?;
    }
    Ok(())
}

/// The order was dispatched: queue the tax invoice (in Sage/Xero, or our own).
///
/// # Errors
/// Database error.
pub async fn order_dispatched(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    order_id: Uuid,
) -> Result<(), sqlx::Error> {
    jobs::enqueue(
        conn,
        queues::ACCOUNTING_INVOICE,
        &json!({"supplier_id": supplier_id, "order_id": order_id}),
        None,
        Some(&format!("acct-invoice:{order_id}")),
    )
    .await?;
    Ok(())
}

// ---------- jobs ----------

fn retry(e: impl std::fmt::Display) -> JobError {
    JobError::Retry(e.to_string())
}

async fn sales_doc(
    conn: &mut PgConnection,
    o: &qa::OrderForAccounting,
) -> Result<SalesDoc, String> {
    let customer_ref = o.customer_ext_ref.clone().ok_or_else(|| {
        format!(
            "{} isn't linked to the accounting system yet. Add them there (or run a sync), then press \"Send to accounting\".",
            o.customer_name.as_deref().unwrap_or("This customer")
        )
    })?;
    let lines = qa::lines_for_accounting(conn, o.id)
        .await
        .map_err(|e| e.to_string())?;
    Ok(SalesDoc {
        reference: db::messaging::order_ref(o.order_number, o.id),
        date: qa::sast_date(o.dispatched_at.unwrap_or_else(Utc::now)),
        customer_ref,
        lines: lines
            .into_iter()
            .map(|l| DocLine {
                item_ref: l.product_ext_ref,
                code: l.sku,
                description: l.description,
                qty: l.qty,
                unit_price_excl_vat_cents: l.unit_price_excl_vat_cents,
                vat_rate_bp: l.vat_rate_bp,
            })
            .collect(),
        total_incl_vat_cents: o.total_cents,
    })
}

/// Records a failure on the order and, once, tells staff. Returns the job outcome.
async fn failed(
    st: &AppState,
    sid: Uuid,
    order_id: Uuid,
    job: &Job,
    what: &str,
    err: &ClientError,
) -> Result<(), JobError> {
    let permanent = !matches!(err, ClientError::Provider(e) if e.is_temporary())
        && !matches!(err, ClientError::Db(_));
    let tell = permanent || job.attempts >= TELL_STAFF_AFTER;
    if tell {
        let mut tx = db::begin_tenant(&st.pool, sid).await.map_err(retry)?;
        let o = qa::order_for_accounting(&mut tx, order_id).await?;
        let first_time = o.as_ref().is_some_and(|o| o.accounting_status != "failed");
        let msg = err.to_string();
        qa::set_order_accounting(&mut tx, order_id, "failed", None, None, Some(&msg)).await?;
        if let (true, Some(o)) = (first_time, o) {
            if let (ClientError::Provider(ProviderError::Auth(_)), Some(c)) =
                (err, qa::active_connection(&mut tx).await?)
            {
                qa::set_connection_error(&mut tx, c.id, &msg).await?;
            }
            let reference = db::messaging::order_ref(o.order_number, o.id);
            let body = format!(
                "Order {reference} for {}: {what} failed. {msg}\nThe order is safe in Voxen. {}",
                o.customer_name.as_deref().unwrap_or("a customer"),
                if permanent {
                    "Fix the problem, then press \"Send to accounting\" on the order."
                } else {
                    "Voxen keeps retrying."
                }
            );
            db::messaging::create_task(
                &mut tx,
                sid,
                "accounting",
                o.customer_account_id,
                None,
                &body,
            )
            .await?;
            crate::notify::queue_staff_alert(
                &mut tx,
                sid,
                &format!("Accounting problem with {reference}"),
                &body,
            )
            .await?;
        }
        tx.commit().await?;
    }
    if permanent {
        Err(JobError::Fail(err.to_string()))
    } else {
        Err(JobError::Retry(err.to_string()))
    }
}

/// Writes a confirmed order to the accounting system.
///
/// # Errors
/// Retry on temporary failures; Fail when someone has to fix something first.
pub async fn push_order(
    st: &AppState,
    sid: Uuid,
    order_id: Uuid,
    job: &Job,
) -> Result<(), JobError> {
    let mut tx = db::begin_tenant(&st.pool, sid).await.map_err(retry)?;
    let Some(c) = qa::active_connection(&mut tx).await? else {
        qa::set_order_accounting(&mut tx, order_id, "not_connected", None, None, None).await?;
        tx.commit().await?;
        return Ok(());
    };
    let Some(o) = qa::order_for_accounting(&mut tx, order_id).await? else {
        return Err(JobError::Fail("order not found".into()));
    };
    if matches!(o.accounting_status.as_str(), "sent" | "invoiced") || o.status == "cancelled" {
        return Ok(());
    }
    let doc = match sales_doc(&mut tx, &o).await {
        Ok(d) => d,
        Err(m) => {
            return failed(
                st,
                sid,
                order_id,
                job,
                "sending the order",
                &ClientError::Setup(m),
            )
            .await;
        }
    };
    drop(tx);
    let written = match client_for(st, &c).await {
        Ok(client) => client.push_order(&doc).await.map_err(ClientError::from),
        Err(e) => Err(e),
    };
    match written {
        Ok(w) => {
            let mut tx = db::begin_tenant(&st.pool, sid).await.map_err(retry)?;
            qa::set_order_accounting(&mut tx, order_id, "sent", Some(&w.ext_ref), None, None)
                .await?;
            totals_check(&mut tx, sid, &o, w.total_incl_vat_cents, &c.provider).await?;
            tx.commit().await?;
            Ok(())
        }
        Err(e) => failed(st, sid, order_id, job, "sending the order", &e).await,
    }
}

/// Sage and Xero calculate VAT themselves. If their total differs from ours, a person checks.
async fn totals_check(
    conn: &mut PgConnection,
    sid: Uuid,
    o: &qa::OrderForAccounting,
    theirs: Option<i64>,
    provider: &str,
) -> Result<(), sqlx::Error> {
    if let Some(t) = theirs.filter(|t| (t - o.total_cents).abs() > 1) {
        let body = format!(
            "{} has {} for order {}, Voxen has {}. Check prices and VAT settings there.",
            provider_label(provider),
            domain::format_rand(t),
            db::messaging::order_ref(o.order_number, o.id),
            domain::format_rand(o.total_cents)
        );
        db::messaging::create_task(conn, sid, "accounting", o.customer_account_id, None, &body)
            .await?;
    }
    Ok(())
}

/// The order was dispatched: tax invoice in Sage/Xero, or Voxen's own when the supplier
/// chose that.
///
/// # Errors
/// Retry on temporary failures; Fail when someone has to fix something first.
pub async fn invoice_order(
    st: &AppState,
    sid: Uuid,
    order_id: Uuid,
    job: &Job,
) -> Result<(), JobError> {
    let mut tx = db::begin_tenant(&st.pool, sid).await.map_err(retry)?;
    let Some(o) = qa::order_for_accounting(&mut tx, order_id).await? else {
        return Err(JobError::Fail("order not found".into()));
    };
    let Some(c) = qa::active_connection(&mut tx).await? else {
        let settings = supplier_settings(&mut tx, sid).await?;
        if setting(&settings, "invoicing") != Some("voxen") {
            return Ok(());
        }
        return match crate::invoices::issue_for_order(&mut tx, sid, order_id).await {
            Ok((invoice_id, new)) => {
                if new {
                    qa::set_order_accounting(
                        &mut tx,
                        order_id,
                        "invoiced",
                        None,
                        Some(&invoice_id.to_string()),
                        None,
                    )
                    .await?;
                    crate::notify::queue_invoice_notice(&mut tx, sid, order_id, invoice_id).await?;
                }
                tx.commit().await?;
                Ok(())
            }
            Err(crate::invoices::IssueError::NotReady(m)) => {
                drop(tx);
                failed(
                    st,
                    sid,
                    order_id,
                    job,
                    "issuing the tax invoice",
                    &ClientError::Setup(m),
                )
                .await
            }
            Err(crate::invoices::IssueError::Db(e)) => Err(retry(e)),
        };
    };
    if o.accounting_status == "invoiced" {
        return Ok(());
    }
    let doc = match sales_doc(&mut tx, &o).await {
        Ok(d) => d,
        Err(m) => {
            return failed(
                st,
                sid,
                order_id,
                job,
                "creating the invoice",
                &ClientError::Setup(m),
            )
            .await;
        }
    };
    drop(tx);
    // In Xero the draft made at confirmation is approved; Sage makes a tax invoice.
    let pushed = (c.provider == "xero")
        .then_some(o.external_ref.as_deref())
        .flatten();
    let written = match client_for(st, &c).await {
        Ok(client) => client
            .invoice(&doc, pushed)
            .await
            .map_err(ClientError::from),
        Err(e) => Err(e),
    };
    match written {
        Ok(w) => {
            let mut tx = db::begin_tenant(&st.pool, sid).await.map_err(retry)?;
            let number = w.number.clone().unwrap_or_else(|| w.ext_ref.clone());
            qa::set_order_accounting(&mut tx, order_id, "invoiced", None, Some(&number), None)
                .await?;
            totals_check(&mut tx, sid, &o, w.total_incl_vat_cents, &c.provider).await?;
            tx.commit().await?;
            Ok(())
        }
        Err(e) => failed(st, sid, order_id, job, "creating the invoice", &e).await,
    }
}

#[derive(Debug, Default, Serialize, ToSchema, PartialEq, Eq)]
pub struct SyncCounts {
    pub customers_added: u32,
    pub customers_updated: u32,
    pub contacts_added: u32,
    pub products_added: u32,
    pub products_updated: u32,
    pub prices_updated: u32,
    pub stock_updated: u32,
    /// Records we couldn't use (no code, duplicate code), with why.
    pub skipped: Vec<String>,
}

/// Pulls customers, products, prices and stock. Safe to run any number of times: a second
/// run with nothing changed there changes nothing here.
///
/// # Errors
/// Retry on temporary failures.
pub async fn sync(st: &AppState, sid: Uuid) -> Result<(), JobError> {
    let mut tx = db::begin_tenant(&st.pool, sid).await.map_err(retry)?;
    let Some(c) = qa::active_connection(&mut tx).await? else {
        return Ok(());
    };
    drop(tx);
    match run_sync(st, sid, &c).await {
        Ok(_) => Ok(()),
        Err(ClientError::Provider(e)) if e.is_temporary() => Err(retry(e)),
        Err(ClientError::Db(e)) => Err(retry(e)),
        Err(e) => {
            let mut tx = db::begin_tenant(&st.pool, sid).await.map_err(retry)?;
            qa::set_connection_error(&mut tx, c.id, &e.to_string()).await?;
            tx.commit().await?;
            Err(JobError::Fail(e.to_string()))
        }
    }
}

/// # Errors
/// Provider or database failure.
pub async fn run_sync(
    st: &AppState,
    sid: Uuid,
    c: &qa::Connection,
) -> Result<SyncCounts, ClientError> {
    let client = client_for(st, c).await?;
    let customers = client.customers().await?;
    let items = client.items().await?;
    let mut n = SyncCounts::default();
    let mut tx = db::begin_tenant(&st.pool, sid).await?;
    for ext in customers.iter().filter(|c| c.active) {
        let u = qa::CustomerUpdate {
            ext_ref: &ext.ext_ref,
            name: &ext.name,
            vat_number: ext.vat_number.as_deref(),
            balance_cents: ext.balance_cents,
            overdue_cents: ext.overdue_cents,
            credit_limit_cents: ext.credit_limit_cents,
        };
        let id = match qa::find_customer(&mut tx, &ext.ext_ref, ext.code.as_deref()).await? {
            Some(id) => {
                if qa::update_customer(&mut tx, id, &u).await? {
                    n.customers_updated += 1;
                }
                id
            }
            None => {
                let code = ext.code.clone().unwrap_or_else(|| {
                    let prefix = if c.provider == "xero" { "XERO" } else { "SAGE" };
                    format!(
                        "{prefix}-{}",
                        ext.ext_ref
                            .chars()
                            .take(8)
                            .collect::<String>()
                            .to_uppercase()
                    )
                });
                let mut sp = sqlx::Acquire::begin(&mut *tx).await?;
                match qa::insert_customer(&mut sp, sid, &code, &u).await {
                    Ok(id) => {
                        sp.commit().await?;
                        n.customers_added += 1;
                        id
                    }
                    Err(e) => {
                        sp.rollback().await?;
                        n.skipped.push(format!("customer {}: {e}", ext.name));
                        continue;
                    }
                }
            }
        };
        if let Some(phone) = ext.phone.as_deref().and_then(domain::normalize_phone)
            && qa::ensure_contact(&mut tx, sid, id, &ext.name, &phone, ext.email.as_deref()).await?
        {
            n.contacts_added += 1;
        }
    }
    for item in &items {
        let id = match qa::find_product(&mut tx, &item.ext_ref, &item.code).await? {
            Some(id) => {
                if qa::update_product(&mut tx, id, &item.ext_ref, &item.description, item.active)
                    .await?
                {
                    n.products_updated += 1;
                }
                id
            }
            None => {
                let desc = if item.description.is_empty() {
                    &item.code
                } else {
                    &item.description
                };
                let mut sp = sqlx::Acquire::begin(&mut *tx).await?;
                match qa::insert_product(&mut sp, sid, &item.code, desc, &item.ext_ref, item.active)
                    .await
                {
                    Ok(id) => {
                        sp.commit().await?;
                        n.products_added += 1;
                        id
                    }
                    Err(e) => {
                        sp.rollback().await?;
                        n.skipped.push(format!("item {}: {e}", item.code));
                        continue;
                    }
                }
            }
        };
        if let Some(p) = item.price_excl_vat_cents.filter(|p| *p >= 0)
            && qa::sync_default_price(&mut tx, sid, id, p).await?
        {
            n.prices_updated += 1;
        }
        if let Some(q) = item.on_hand.and_then(|q| i32::try_from(q.max(0)).ok())
            && qa::sync_stock(&mut tx, sid, id, q).await?
        {
            n.stock_updated += 1;
        }
    }
    qa::record_sync(&mut tx, c.id, &json!(n)).await?;
    tx.commit().await?;
    tracing::info!(supplier = %sid, ?n, "accounting sync done");
    Ok(n)
}

/// Queues syncs that are due. Called by the scheduler.
///
/// # Errors
/// Database error.
pub async fn queue_due_syncs(st: &AppState) -> Result<usize, sqlx::Error> {
    let due = qa::system_due_syncs(&st.pool, st.cfg.accounting_sync_minutes).await?;
    let slot = Utc::now().timestamp() / (60 * i64::from(st.cfg.accounting_sync_minutes.max(1)));
    let mut conn = st.pool.acquire().await?;
    for sid in &due {
        jobs::enqueue(
            &mut conn,
            queues::ACCOUNTING_SYNC,
            &json!({"supplier_id": sid}),
            None,
            Some(&format!("acct-sync:{sid}:{slot}")),
        )
        .await?;
    }
    Ok(due.len())
}

// ---------- routes ----------

#[derive(Serialize, ToSchema)]
pub struct AccountingOut {
    pub connections: Vec<qa::ConnectionSummary>,
    /// accounting (Sage/Xero makes invoices) | voxen (Voxen issues SARS tax invoices) | none
    pub invoicing: String,
    pub sage_available: bool,
    pub xero_available: bool,
    pub can_edit: bool,
}

async fn out(
    st: &AppState,
    staff: &Staff,
    conn: &mut PgConnection,
) -> Result<AccountingOut, ApiError> {
    let settings = supplier_settings(conn, staff.supplier_id).await?;
    let fake = st.cfg.accounting_fake.is_some();
    Ok(AccountingOut {
        connections: qa::connections(conn).await?,
        invoicing: setting(&settings, "invoicing")
            .unwrap_or("accounting")
            .into(),
        sage_available: fake || st.cfg.sage_api_key.is_some(),
        xero_available: fake || st.cfg.xero.is_some(),
        can_edit: staff.require(&[]).is_ok(),
    })
}

/// Accounting connections and who issues tax invoices.
#[utoipa::path(get, path = "/api/v1/accounting", responses((status = 200, body = AccountingOut)), tag = "dashboard")]
pub async fn get_accounting(State(st): State<AppState>, staff: Staff) -> ApiResult<AccountingOut> {
    let mut tx = db::begin_tenant(&st.pool, staff.supplier_id).await?;
    Ok(Json(out(&st, &staff, &mut tx).await?))
}

#[derive(Deserialize, ToSchema)]
pub struct AccountingSettingsReq {
    /// accounting | voxen | none
    pub invoicing: Option<String>,
    /// Xero tax type for 15% sales (default OUTPUT).
    pub xero_tax_type: Option<String>,
    /// Xero revenue account code (default 200).
    pub xero_sales_account: Option<String>,
    /// Sage tax type id for 15% sales.
    pub sage_tax_type_id: Option<i64>,
}

/// Chooses who issues tax invoices, and the codes the accounting system needs.
#[utoipa::path(patch, path = "/api/v1/accounting/settings", request_body = AccountingSettingsReq, responses((status = 200, body = AccountingOut)), tag = "dashboard")]
pub async fn update_accounting_settings(
    State(st): State<AppState>,
    staff: Staff,
    Json(r): Json<AccountingSettingsReq>,
) -> ApiResult<AccountingOut> {
    staff.require(&[])?;
    let mut patch = serde_json::Map::new();
    if let Some(i) = r.invoicing {
        if !matches!(i.as_str(), "accounting" | "voxen" | "none") {
            return Err(ApiError::BadRequest(
                "invoicing is accounting, voxen or none.".into(),
            ));
        }
        patch.insert("invoicing".into(), json!(i));
    }
    for (k, v) in [
        ("xero_tax_type", r.xero_tax_type),
        ("xero_sales_account", r.xero_sales_account),
    ] {
        if let Some(v) = v {
            if v.len() > 40 {
                return Err(ApiError::BadRequest(format!("{k} is too long.")));
            }
            patch.insert(k.into(), json!(v.trim()));
        }
    }
    if let Some(t) = r.sage_tax_type_id {
        patch.insert("sage_tax_type_id".into(), json!(t));
    }
    let mut tx = db::begin_tenant(&st.pool, staff.supplier_id).await?;
    sqlx::query!(
        "update suppliers set settings = settings || $2, updated_at = now() where id = $1",
        staff.supplier_id,
        Value::Object(patch)
    )
    .execute(&mut *tx)
    .await?;
    db::dash::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "accounting.settings",
        "supplier",
        Some(staff.supplier_id),
    )
    .await?;
    let o = out(&st, &staff, &mut tx).await?;
    tx.commit().await?;
    Ok(Json(o))
}

async fn refuse_second(conn: &mut PgConnection, provider: &str) -> Result<(), ApiError> {
    if let Some(c) = qa::active_connection(conn).await?
        && c.provider != provider
    {
        return Err(ApiError::Conflict(format!(
            "{} is already connected. Disconnect it first: one accounting system at a time.",
            provider_label(&c.provider)
        )));
    }
    Ok(())
}

#[derive(Deserialize, ToSchema)]
pub struct SageConnectReq {
    /// The email you sign in to Sage Accounting with.
    pub username: String,
    pub password: String,
    /// Needed when the login has more than one company.
    pub company_id: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct SageConnectRes {
    pub connected: bool,
    /// When the login has several companies and none was chosen.
    pub companies: Vec<CompanyOut>,
    pub accounting: AccountingOut,
}

#[derive(Serialize, ToSchema)]
pub struct CompanyOut {
    pub id: String,
    pub name: String,
}

/// Connects Sage Business Cloud Accounting (South Africa) with the business's Sage login.
/// The password is encrypted before it is stored.
#[utoipa::path(post, path = "/api/v1/accounting/sage", request_body = SageConnectReq, responses((status = 200, body = SageConnectRes)), tag = "dashboard")]
pub async fn connect_sage(
    State(st): State<AppState>,
    staff: Staff,
    Json(r): Json<SageConnectReq>,
) -> ApiResult<SageConnectRes> {
    staff.require(&[])?;
    let mut tx = db::begin_tenant(&st.pool, staff.supplier_id).await?;
    refuse_second(&mut tx, "sage_za").await?;
    let (company_id, company_name) = if st.cfg.accounting_fake.is_some() {
        ("1".to_string(), "Fake Books (test)".to_string())
    } else {
        let key = st.cfg.sage_api_key.as_deref().ok_or_else(|| {
            ApiError::Conflict("Sage isn't set up on this server yet (SAGE_ZA_API_KEY).".into())
        })?;
        let sage = SageZa::new(key, r.username.trim(), &r.password, None);
        let companies = sage.companies().await.map_err(|e| match e {
            ProviderError::Auth(_) => {
                ApiError::BadRequest("Sage didn't accept that email and password.".into())
            }
            other => ApiError::Conflict(format!("Couldn't reach Sage: {other}")),
        })?;
        let chosen = match (&r.company_id, companies.as_slice()) {
            (Some(id), list) => list.iter().find(|c| &c.id == id).cloned(),
            (None, [only]) => Some(only.clone()),
            _ => None,
        };
        let Some(c) = chosen else {
            return Ok(Json(SageConnectRes {
                connected: false,
                companies: companies
                    .into_iter()
                    .map(|c| CompanyOut {
                        id: c.id,
                        name: c.name,
                    })
                    .collect(),
                accounting: out(&st, &staff, &mut tx).await?,
            }));
        };
        (c.id, c.name)
    };
    let sealer = st
        .cfg
        .sealer
        .as_ref()
        .ok_or_else(|| ApiError::Internal("ENCRYPTION_KEY is not set".into()))?;
    let seal = |s: &str| {
        sealer
            .seal(s.as_bytes())
            .map_err(|e| ApiError::Internal(e.to_string()))
    };
    qa::save_sage(
        &mut tx,
        staff.supplier_id,
        &seal(r.username.trim())?,
        &seal(&r.password)?,
        &company_id,
        &company_name,
    )
    .await?;
    db::dash::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "accounting.connect",
        "sage_za",
        None,
    )
    .await?;
    enqueue_sync(&mut tx, staff.supplier_id).await?;
    let accounting = out(&st, &staff, &mut tx).await?;
    tx.commit().await?;
    Ok(Json(SageConnectRes {
        connected: true,
        companies: vec![],
        accounting,
    }))
}

async fn enqueue_sync(conn: &mut PgConnection, sid: Uuid) -> Result<(), sqlx::Error> {
    jobs::enqueue(
        conn,
        queues::ACCOUNTING_SYNC,
        &json!({"supplier_id": sid}),
        None,
        Some(&format!(
            "acct-sync-now:{sid}:{}",
            Utc::now().timestamp() / 60
        )),
    )
    .await?;
    Ok(())
}

#[derive(Serialize, ToSchema)]
pub struct StartRes {
    /// Send the browser here.
    pub url: String,
}

fn xero_redirect(st: &AppState) -> String {
    format!(
        "{}/xero/callback",
        st.cfg.oauth_redirect_base.trim_end_matches('/')
    )
}

/// Starts connecting Xero: returns the Xero sign-in page to send the browser to.
#[utoipa::path(post, path = "/api/v1/accounting/xero/start", responses((status = 200, body = StartRes)), tag = "dashboard")]
pub async fn xero_start(State(st): State<AppState>, staff: Staff) -> ApiResult<StartRes> {
    staff.require(&[])?;
    let mut tx = db::begin_tenant(&st.pool, staff.supplier_id).await?;
    refuse_second(&mut tx, "xero").await?;
    let state = random_token();
    qa::start_oauth(&mut tx, staff.supplier_id, "xero", &state).await?;
    let url = match (&st.cfg.xero, &st.cfg.accounting_fake) {
        (_, Some(_)) => format!("{}?code=fake&state={state}", xero_redirect(&st)),
        (Some(app), None) => app.authorize_url(&xero_redirect(&st), &state),
        (None, None) => {
            return Err(ApiError::Conflict(
                "Xero isn't set up on this server yet (XERO_CLIENT_ID).".into(),
            ));
        }
    };
    tx.commit().await?;
    Ok(Json(StartRes { url }))
}

#[derive(Deserialize)]
pub struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
}

/// Xero sends the browser back here. No session needed: the single-use `state` says which
/// business this is for.
async fn xero_callback(State(st): State<AppState>, Query(q): Query<CallbackQuery>) -> Response {
    let back = |result: &str| {
        Redirect::to(&format!(
            "{}/settings?tab=Connections&xero={result}",
            st.cfg.app_base_url.trim_end_matches('/')
        ))
        .into_response()
    };
    let Some(state) = q.state.as_deref() else {
        return (StatusCode::BAD_REQUEST, "missing state").into_response();
    };
    let Ok(Some((conn_id, sid, _))) = qa::system_take_oauth_state(&st.pool, state).await else {
        return back("expired");
    };
    if q.error.is_some() {
        return back("cancelled");
    }
    let Some(code) = q.code else {
        return back("cancelled");
    };
    match finish_xero(&st, conn_id, sid, &code).await {
        Ok(()) => back("connected"),
        Err(e) => {
            tracing::warn!(error = %e, "Xero connect failed");
            back("failed")
        }
    }
}

async fn finish_xero(
    st: &AppState,
    conn_id: Uuid,
    sid: Uuid,
    code: &str,
) -> Result<(), ClientError> {
    let sealer = st
        .cfg
        .sealer
        .as_ref()
        .ok_or_else(|| ClientError::Setup("ENCRYPTION_KEY is not set".into()))?;
    let seal = |s: &str| {
        sealer
            .seal(s.as_bytes())
            .map_err(|e| ClientError::Setup(e.to_string()))
    };
    let (tokens, tenant, name) = if st.cfg.accounting_fake.is_some() {
        (
            integrations::accounting::XeroTokens {
                access_token: "fake-access".into(),
                refresh_token: "fake-refresh".into(),
                expires_in_secs: 1800,
            },
            "fake-tenant".to_string(),
            "Fake Books (test)".to_string(),
        )
    } else {
        let app = st
            .cfg
            .xero
            .clone()
            .ok_or_else(|| ClientError::Setup("Xero is not set up".into()))?;
        let t = app.exchange_code(code, &xero_redirect(st)).await?;
        let orgs = app.connections(&t.access_token).await?;
        let (tenant, name) = orgs
            .into_iter()
            .next()
            .ok_or_else(|| ClientError::Setup("No Xero organisation was chosen.".into()))?;
        (t, tenant, name)
    };
    let mut tx = db::begin_tenant(&st.pool, sid).await?;
    qa::save_tokens(
        &mut tx,
        conn_id,
        &seal(&tokens.access_token)?,
        &seal(&tokens.refresh_token)?,
        Utc::now() + Duration::seconds(tokens.expires_in_secs),
        Some(&tenant),
        Some(&name),
    )
    .await?;
    db::dash::audit(
        &mut tx,
        sid,
        "system:xero",
        "accounting.connect",
        "xero",
        None,
    )
    .await?;
    enqueue_sync(&mut tx, sid).await?;
    tx.commit().await?;
    Ok(())
}

/// Pulls customers, products, prices and stock now (runs in the background).
#[utoipa::path(post, path = "/api/v1/accounting/{provider}/sync", params(("provider" = String, Path)), responses((status = 200, body = AccountingOut)), tag = "dashboard")]
pub async fn sync_now(
    State(st): State<AppState>,
    staff: Staff,
    Path(_provider): Path<String>,
) -> ApiResult<AccountingOut> {
    staff.require(&["accounts"])?;
    let mut tx = db::begin_tenant(&st.pool, staff.supplier_id).await?;
    if qa::active_connection(&mut tx).await?.is_none() {
        return Err(ApiError::Conflict(
            "No accounting system is connected.".into(),
        ));
    }
    enqueue_sync(&mut tx, staff.supplier_id).await?;
    let o = out(&st, &staff, &mut tx).await?;
    tx.commit().await?;
    Ok(Json(o))
}

/// Disconnects and forgets the login or tokens. Orders already sent keep their references.
#[utoipa::path(delete, path = "/api/v1/accounting/{provider}", params(("provider" = String, Path)), responses((status = 200, body = AccountingOut)), tag = "dashboard")]
pub async fn disconnect(
    State(st): State<AppState>,
    staff: Staff,
    Path(provider): Path<String>,
) -> ApiResult<AccountingOut> {
    staff.require(&[])?;
    let mut tx = db::begin_tenant(&st.pool, staff.supplier_id).await?;
    qa::disconnect(&mut tx, &provider).await?;
    db::dash::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "accounting.disconnect",
        &provider,
        None,
    )
    .await?;
    let o = out(&st, &staff, &mut tx).await?;
    tx.commit().await?;
    Ok(Json(o))
}

/// Summary for the Settings → Connections tab.
///
/// # Errors
/// Database error.
pub async fn connections_summary(conn: &mut PgConnection) -> Result<Vec<Value>, sqlx::Error> {
    Ok(qa::connections(conn)
        .await?
        .into_iter()
        .map(|c| json!(c))
        .collect())
}

/// Queues writing the order again (button on the order).
///
/// # Errors
/// Database error.
pub async fn requeue_push(
    conn: &mut PgConnection,
    sid: Uuid,
    order_id: Uuid,
) -> Result<(), sqlx::Error> {
    qa::set_order_accounting(conn, order_id, "pending", None, None, None).await?;
    jobs::enqueue(
        conn,
        queues::ACCOUNTING_PUSH_ORDER,
        &json!({"supplier_id": sid, "order_id": order_id}),
        None,
        Some(&format!("acct-push:{order_id}:{}", Utc::now().timestamp())),
    )
    .await?;
    Ok(())
}
