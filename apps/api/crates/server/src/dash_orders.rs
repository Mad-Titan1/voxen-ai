//! Dashboard: today, orders (list, detail, edit, actions, picking slip, fallback import), tasks.

use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use chrono::Utc;
use db::agent as q;
use db::dash::{self as d, HoldRow, MessageRow, OrderHead, OrderLineRow, OrderRow};
use db::dash2::{self as d2, TaskRow};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::AppState;
use crate::agent::{ApiError, ApiResult, price_for, recalc};
use crate::auth::Staff;
use crate::pdf::{PAGE_H, PAGE_W, Pdf};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/today", get(today))
        .route("/api/v1/orders", get(list_orders).post(create_order))
        .route("/api/v1/orders/import-fallback", post(import_fallback))
        .route("/api/v1/orders/{id}", get(order_detail))
        .route("/api/v1/orders/{id}/lines", post(add_line))
        .route(
            "/api/v1/orders/{id}/lines/{line_id}",
            patch(update_line).delete(remove_line),
        )
        .route("/api/v1/orders/{id}/actions", post(order_action))
        .route("/api/v1/orders/{id}/picking-slip.pdf", get(picking_slip))
        .route("/api/v1/tasks", get(list_tasks))
        .route("/api/v1/tasks/{id}", patch(update_task))
}

pub(crate) async fn tenant(
    st: &AppState,
    staff: &Staff,
) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, ApiError> {
    Ok(db::begin_tenant(&st.pool, staff.supplier_id).await?)
}

/// Midnight today in South Africa, as UTC.
pub(crate) fn start_of_today() -> chrono::DateTime<Utc> {
    let Some(sast) = chrono::FixedOffset::east_opt(2 * 3600) else {
        return Utc::now();
    };
    let today = Utc::now().with_timezone(&sast).date_naive();
    today
        .and_hms_opt(0, 0, 0)
        .and_then(|t| t.and_local_timezone(sast).single())
        .map_or_else(Utc::now, |t| t.with_timezone(&Utc))
}

// ---------- today ----------

/// Numbers for the home screen, for today in South African time.
#[utoipa::path(get, path = "/api/v1/today", responses((status = 200, body = d::Today)), tag = "dashboard")]
pub async fn today(State(st): State<AppState>, staff: Staff) -> ApiResult<d::Today> {
    let mut tx = tenant(&st, &staff).await?;
    Ok(Json(d::today(&mut tx, start_of_today()).await?))
}

// ---------- orders ----------

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ListQuery {
    /// A status, or "attention" for everything that needs a person.
    pub status: Option<String>,
    pub q: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Serialize, ToSchema)]
pub struct OrderList {
    pub orders: Vec<OrderRow>,
    pub total: i64,
}

fn page(limit: Option<i64>, offset: Option<i64>) -> (i64, i64) {
    (
        limit.unwrap_or(50).clamp(1, 200),
        offset.unwrap_or(0).max(0),
    )
}

/// Orders, newest first.
#[utoipa::path(get, path = "/api/v1/orders", params(ListQuery), responses((status = 200, body = OrderList)), tag = "dashboard")]
pub async fn list_orders(
    State(st): State<AppState>,
    staff: Staff,
    Query(p): Query<ListQuery>,
) -> ApiResult<OrderList> {
    let (limit, offset) = page(p.limit, p.offset);
    let mut tx = tenant(&st, &staff).await?;
    let status = p.status.as_deref().filter(|s| !s.is_empty() && *s != "all");
    let q = p.q.as_deref().filter(|s| !s.trim().is_empty());
    let (orders, total) = d::list_orders(&mut tx, status, q, limit, offset).await?;
    Ok(Json(OrderList { orders, total }))
}

#[derive(Serialize, ToSchema)]
pub struct OrderDetail {
    pub order: OrderHead,
    /// e.g. VX-00042
    pub reference: String,
    pub lines: Vec<OrderLineRow>,
    pub holds: Vec<HoldRow>,
    pub messages: Vec<MessageRow>,
    /// Lines can be added, changed or removed.
    pub editable: bool,
    /// Buttons to show: confirm, send_for_confirmation, resend_confirmation, release_hold,
    /// mark_picked, mark_dispatched, cancel.
    pub actions: Vec<String>,
}

const EDITABLE: &[&str] = &["draft", "awaiting_confirmation", "on_hold", "confirmed"];

fn actions_for(status: &str) -> Vec<String> {
    let a: &[&str] = match status {
        "draft" => &["send_for_confirmation", "confirm", "cancel"],
        "awaiting_confirmation" => &["confirm", "resend_confirmation", "cancel"],
        "on_hold" => &["release_hold", "confirm", "cancel"],
        "confirmed" | "sent_to_accounting" => &["mark_picked", "cancel"],
        "picked" => &["mark_dispatched"],
        _ => &[],
    };
    a.iter().map(|s| (*s).to_string()).collect()
}

/// Status actions plus "push_to_accounting" when the last write failed.
fn actions_for_head(head: &d::OrderHead) -> Vec<String> {
    let mut a = actions_for(&head.status);
    if matches!(head.accounting_status.as_str(), "failed" | "pending")
        && !matches!(
            head.status.as_str(),
            "draft" | "cancelled" | "awaiting_confirmation" | "on_hold"
        )
    {
        a.push("push_to_accounting".into());
    }
    a
}

async fn detail(conn: &mut PgConnection, id: Uuid) -> Result<OrderDetail, ApiError> {
    let order = d::order_head(conn, id)
        .await?
        .ok_or(ApiError::NotFound("order"))?;
    let lines = d::order_line_rows(conn, id).await?;
    let holds = d::order_holds(conn, id).await?;
    let messages = d::order_messages(conn, id).await?;
    Ok(OrderDetail {
        reference: db::messaging::order_ref(order.order_number, id),
        editable: EDITABLE.contains(&order.status.as_str()),
        actions: actions_for_head(&order),
        order,
        lines,
        holds,
        messages,
    })
}

/// One order with lines, holds and messages.
#[utoipa::path(get, path = "/api/v1/orders/{id}", params(("id" = Uuid, Path)), responses((status = 200, body = OrderDetail)), tag = "dashboard")]
pub async fn order_detail(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
) -> ApiResult<OrderDetail> {
    let mut tx = tenant(&st, &staff).await?;
    Ok(Json(detail(&mut tx, id).await?))
}

#[derive(Deserialize, ToSchema)]
pub struct NewOrderReq {
    pub customer_account_id: Uuid,
    pub contact_id: Option<Uuid>,
}

/// Starts an order typed in by staff (for example taken on a normal phone).
#[utoipa::path(post, path = "/api/v1/orders", request_body = NewOrderReq, responses((status = 200, body = OrderDetail)), tag = "dashboard")]
pub async fn create_order(
    State(st): State<AppState>,
    staff: Staff,
    Json(req): Json<NewOrderReq>,
) -> ApiResult<OrderDetail> {
    staff.require(&["sales"])?;
    let mut tx = tenant(&st, &staff).await?;
    d::customer(&mut tx, req.customer_account_id)
        .await?
        .ok_or(ApiError::NotFound("customer"))?;
    let id = q::create_order(
        &mut tx,
        staff.supplier_id,
        Some(req.customer_account_id),
        req.contact_id,
        None,
        true,
    )
    .await?;
    d::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "order.create",
        "order",
        Some(id),
    )
    .await?;
    let out = detail(&mut tx, id).await?;
    tx.commit().await?;
    Ok(Json(out))
}

#[derive(Deserialize, ToSchema)]
pub struct StaffLineReq {
    pub product_id: Uuid,
    pub qty: i32,
}

async fn editable(conn: &mut PgConnection, id: Uuid) -> Result<q::OrderHeader, ApiError> {
    let order = q::order_header(conn, id)
        .await?
        .ok_or(ApiError::NotFound("order"))?;
    if !EDITABLE.contains(&order.status.as_str()) {
        return Err(ApiError::Conflict(format!(
            "An order that is {} can't be changed.",
            order.status.replace('_', " ")
        )));
    }
    Ok(order)
}

fn check_qty(qty: i32) -> Result<(), ApiError> {
    if (1..=10_000).contains(&qty) {
        Ok(())
    } else {
        Err(ApiError::BadRequest(
            "Quantity must be between 1 and 10 000.".into(),
        ))
    }
}

/// Adds a line at the customer's price. Staff may add more than the stock on hand.
#[utoipa::path(post, path = "/api/v1/orders/{id}/lines", params(("id" = Uuid, Path)), request_body = StaffLineReq, responses((status = 200, body = OrderDetail)), tag = "dashboard")]
pub async fn add_line(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
    Json(req): Json<StaffLineReq>,
) -> ApiResult<OrderDetail> {
    staff.require(&["sales"])?;
    check_qty(req.qty)?;
    let mut tx = tenant(&st, &staff).await?;
    let order = editable(&mut tx, id).await?;
    let product = q::product_for_sale(&mut tx, req.product_id)
        .await?
        .ok_or(ApiError::NotFound("product"))?;
    let priced = price_for(&mut tx, &order, &product, req.qty).await?;
    let total = priced
        .unit
        .checked_mul(i64::from(req.qty))
        .ok_or_else(|| ApiError::BadRequest("quantity too large".into()))?;
    q::insert_line(
        &mut tx,
        &q::NewLine {
            supplier_id: staff.supplier_id,
            order_id: id,
            product_id: product.id,
            qty: req.qty,
            unit_price_excl_vat_cents: priced.unit,
            vat_rate_bp: priced.vat_bp,
            line_total_cents: total,
            spoken_text: None,
            match_confidence: None,
            source: "spoken",
        },
    )
    .await?;
    recalc(&mut tx, id).await?;
    d::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "order.line_add",
        "order",
        Some(id),
    )
    .await?;
    let out = detail(&mut tx, id).await?;
    tx.commit().await?;
    Ok(Json(out))
}

#[derive(Deserialize, ToSchema)]
pub struct QtyReq {
    pub qty: i32,
}

/// Changes a line's quantity (and its price tier).
#[utoipa::path(patch, path = "/api/v1/orders/{id}/lines/{line_id}", params(("id" = Uuid, Path), ("line_id" = Uuid, Path)), request_body = QtyReq, responses((status = 200, body = OrderDetail)), tag = "dashboard")]
pub async fn update_line(
    State(st): State<AppState>,
    staff: Staff,
    Path((id, line_id)): Path<(Uuid, Uuid)>,
    Json(req): Json<QtyReq>,
) -> ApiResult<OrderDetail> {
    staff.require(&["sales"])?;
    check_qty(req.qty)?;
    let mut tx = tenant(&st, &staff).await?;
    let order = editable(&mut tx, id).await?;
    let line = q::order_lines(&mut tx, id)
        .await?
        .into_iter()
        .find(|l| l.id == line_id)
        .ok_or(ApiError::NotFound("line"))?;
    let product = q::product_for_sale(&mut tx, line.product_id)
        .await?
        .ok_or(ApiError::NotFound("product"))?;
    let priced = price_for(&mut tx, &order, &product, req.qty).await?;
    let total = priced
        .unit
        .checked_mul(i64::from(req.qty))
        .ok_or_else(|| ApiError::BadRequest("quantity too large".into()))?;
    q::update_line(&mut tx, line_id, req.qty, priced.unit, total).await?;
    recalc(&mut tx, id).await?;
    d::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "order.line_update",
        "order",
        Some(id),
    )
    .await?;
    let out = detail(&mut tx, id).await?;
    tx.commit().await?;
    Ok(Json(out))
}

/// Removes a line.
#[utoipa::path(delete, path = "/api/v1/orders/{id}/lines/{line_id}", params(("id" = Uuid, Path), ("line_id" = Uuid, Path)), responses((status = 200, body = OrderDetail)), tag = "dashboard")]
pub async fn remove_line(
    State(st): State<AppState>,
    staff: Staff,
    Path((id, line_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<OrderDetail> {
    staff.require(&["sales"])?;
    let mut tx = tenant(&st, &staff).await?;
    editable(&mut tx, id).await?;
    if q::delete_line(&mut tx, id, line_id).await? == 0 {
        return Err(ApiError::NotFound("line"));
    }
    recalc(&mut tx, id).await?;
    d::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "order.line_remove",
        "order",
        Some(id),
    )
    .await?;
    let out = detail(&mut tx, id).await?;
    tx.commit().await?;
    Ok(Json(out))
}

#[derive(Deserialize, ToSchema)]
pub struct ActionReq {
    /// One of the order's `actions`.
    pub action: String,
    pub note: Option<String>,
}

/// Moves an order on: confirm, release a hold, mark picked or dispatched, cancel, or (re)send the confirmation.
#[utoipa::path(post, path = "/api/v1/orders/{id}/actions", params(("id" = Uuid, Path)), request_body = ActionReq, responses((status = 200, body = OrderDetail), (status = 409)), tag = "dashboard")]
pub async fn order_action(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
    Json(req): Json<ActionReq>,
) -> ApiResult<OrderDetail> {
    let sid = staff.supplier_id;
    let mut tx = tenant(&st, &staff).await?;
    let head = d::order_head(&mut tx, id)
        .await?
        .ok_or(ApiError::NotFound("order"))?;
    if !actions_for_head(&head).contains(&req.action) {
        return Err(ApiError::Conflict(format!(
            "Can't {} an order that is {}.",
            req.action.replace('_', " "),
            head.status.replace('_', " ")
        )));
    }
    let has_lines = !d::order_line_rows(&mut tx, id).await?.is_empty();
    let ok = match req.action.as_str() {
        "confirm" => {
            staff.require(&["sales", "accounts"])?;
            if !has_lines {
                return Err(ApiError::Conflict("Add at least one line first.".into()));
            }
            d::resolve_holds(&mut tx, id, Some(staff.session.user_id)).await?;
            let ok = d::set_status(
                &mut tx,
                id,
                &["draft", "awaiting_confirmation", "on_hold"],
                "confirmed",
                Some("staff"),
            )
            .await?;
            if ok {
                crate::accounting_hooks::order_confirmed(&mut tx, sid, id).await?;
            }
            ok
        }
        "send_for_confirmation" | "release_hold" => {
            staff.require(&["sales", "accounts"])?;
            if !has_lines {
                return Err(ApiError::Conflict("Add at least one line first.".into()));
            }
            d::resolve_holds(&mut tx, id, Some(staff.session.user_id)).await?;
            let ok = d::set_status(
                &mut tx,
                id,
                &["draft", "on_hold"],
                "awaiting_confirmation",
                None,
            )
            .await?;
            if ok {
                crate::notify::queue_order_confirmation(&mut tx, sid, id).await?;
            }
            ok
        }
        "resend_confirmation" => {
            staff.require(&["sales"])?;
            crate::notify::queue_resend_confirmation(&mut tx, sid, id).await?;
            true
        }
        "mark_picked" => {
            staff.require(&["sales", "dispatch"])?;
            d::set_status(
                &mut tx,
                id,
                &["confirmed", "sent_to_accounting"],
                "picked",
                None,
            )
            .await?
        }
        "mark_dispatched" => {
            staff.require(&["sales", "dispatch"])?;
            let ok = d::set_status(&mut tx, id, &["picked"], "dispatched", None).await?;
            if ok {
                crate::notify::queue_dispatch_notice(&mut tx, sid, id).await?;
                crate::accounting_hooks::order_dispatched(&mut tx, sid, id).await?;
            }
            ok
        }
        "cancel" => {
            staff.require(&["sales"])?;
            d::resolve_holds(&mut tx, id, Some(staff.session.user_id)).await?;
            d::set_status(
                &mut tx,
                id,
                &[
                    "draft",
                    "awaiting_confirmation",
                    "on_hold",
                    "confirmed",
                    "sent_to_accounting",
                ],
                "cancelled",
                None,
            )
            .await?
        }
        "push_to_accounting" => {
            staff.require(&["accounts"])?;
            crate::accounting::requeue_push(&mut tx, sid, id).await?;
            true
        }
        _ => false,
    };
    if !ok {
        return Err(ApiError::Conflict(
            "The order changed in the meantime. Refresh and try again.".into(),
        ));
    }
    let action = format!("order.{}", req.action);
    d::audit(&mut tx, sid, &staff.actor(), &action, "order", Some(id)).await?;
    if let Some(note) = req.note.as_deref().filter(|n| !n.trim().is_empty()) {
        db::messaging::create_task(
            &mut tx,
            sid,
            "message",
            head.customer_account_id,
            head.contact_id,
            &format!(
                "Note on {}: {note}",
                db::messaging::order_ref(head.order_number, id)
            ),
        )
        .await?;
    }
    let out = detail(&mut tx, id).await?;
    tx.commit().await?;
    Ok(Json(out))
}

// ---------- picking slip ----------

/// Picking slip as a PDF, for the warehouse.
#[utoipa::path(get, path = "/api/v1/orders/{id}/picking-slip.pdf", params(("id" = Uuid, Path)), responses((status = 200, content_type = "application/pdf")), tag = "dashboard")]
pub async fn picking_slip(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
) -> Result<Response, ApiError> {
    let mut tx = tenant(&st, &staff).await?;
    let o = detail(&mut tx, id).await?;
    let supplier = d2::supplier(&mut tx)
        .await?
        .ok_or(ApiError::NotFound("supplier"))?;
    let name = supplier
        .trading_name
        .clone()
        .unwrap_or(supplier.name.clone());
    let bytes = render_picking_slip(&name, &o);
    let filename = format!("picking-slip-{}.pdf", o.reference);
    Ok((
        [
            (header::CONTENT_TYPE, "application/pdf".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("inline; filename=\"{filename}\""),
            ),
        ],
        bytes,
    )
        .into_response())
}

fn render_picking_slip(supplier: &str, o: &OrderDetail) -> Vec<u8> {
    let mut pdf = Pdf::new();
    let left = 40.0;
    let right = PAGE_W - 40.0;
    let header = |pdf: &mut Pdf, page: usize| -> f32 {
        let mut y = PAGE_H - 50.0;
        pdf.text(left, y, 18.0, true, "PICKING SLIP");
        pdf.text_right(right, y, 12.0, true, &o.reference);
        y -= 18.0;
        pdf.text(left, y, 10.0, false, supplier);
        pdf.text_right(right, y, 9.0, false, &format!("Page {page}"));
        y -= 22.0;
        let cust = format!(
            "{} ({})",
            o.order
                .customer_name
                .as_deref()
                .unwrap_or("Unknown customer"),
            o.order.account_code.as_deref().unwrap_or("-")
        );
        pdf.text(left, y, 11.0, true, &cust);
        pdf.text_right(
            right,
            y,
            10.0,
            false,
            &format!(
                "Delivery: {}",
                o.order.delivery_date.map_or_else(
                    || "to be confirmed".into(),
                    |d| d.format("%a %-d %b %Y").to_string()
                )
            ),
        );
        y -= 14.0;
        pdf.text(
            left,
            y,
            9.0,
            false,
            o.order.delivery_address.as_deref().unwrap_or(""),
        );
        y -= 12.0;
        if let Some(c) = &o.order.contact_name {
            pdf.text(
                left,
                y,
                9.0,
                false,
                &format!(
                    "Contact: {c} {}",
                    o.order.contact_phone.as_deref().unwrap_or("")
                ),
            );
        }
        y -= 22.0;
        pdf.text(left, y, 9.0, true, "#");
        pdf.text(left + 22.0, y, 9.0, true, "Code");
        pdf.text(left + 85.0, y, 9.0, true, "Description");
        pdf.text(left + 340.0, y, 9.0, true, "Pack");
        pdf.text_right(left + 460.0, y, 9.0, true, "Qty");
        pdf.text(left + 478.0, y, 9.0, true, "Picked");
        y -= 6.0;
        pdf.line(left, y, right, y, 0.8);
        y - 16.0
    };
    let mut page = 1;
    let mut y = header(&mut pdf, page);
    for (i, l) in o.lines.iter().enumerate() {
        if y < 110.0 {
            pdf.new_page();
            page += 1;
            y = header(&mut pdf, page);
        }
        pdf.text(left, y, 9.0, false, &(i + 1).to_string());
        pdf.text(left + 22.0, y, 9.0, false, &l.sku);
        let desc: String = l.description.chars().take(52).collect();
        pdf.text(left + 85.0, y, 9.0, false, &desc);
        pdf.text(
            left + 340.0,
            y,
            9.0,
            false,
            &l.pack_size
                .clone()
                .unwrap_or_default()
                .chars()
                .take(20)
                .collect::<String>(),
        );
        pdf.text_right(left + 460.0, y, 10.0, true, &l.qty.to_string());
        pdf.rect(left + 485.0, y - 3.0, 12.0, 12.0);
        y -= 8.0;
        pdf.line(left, y, right, y, 0.2);
        y -= 14.0;
    }
    let units: i64 = o.lines.iter().map(|l| i64::from(l.qty)).sum();
    y -= 6.0;
    pdf.text(
        left,
        y,
        10.0,
        true,
        &format!("{} lines, {units} units", o.lines.len()),
    );
    y -= 40.0;
    pdf.text(left, y, 10.0, false, "Picked by: ______________________");
    pdf.text(
        left + 270.0,
        y,
        10.0,
        false,
        "Checked by: ______________________",
    );
    pdf.finish()
}

// ---------- fallback import ----------

#[derive(Deserialize, ToSchema)]
pub struct ImportReq {
    /// Contents of a `.fallback-orders/YYYY-MM-DD.jsonl` file from the voice agent.
    pub jsonl: String,
}

#[derive(Serialize, ToSchema)]
pub struct ImportRes {
    /// References of orders created (on hold for staff to check).
    pub created: Vec<String>,
    /// One line per record or item that was skipped, with why.
    pub skipped: Vec<String>,
}

#[derive(Deserialize)]
struct FallbackLine {
    product_id: Option<Uuid>,
    qty: i32,
    description: Option<String>,
}

#[derive(Deserialize)]
struct FallbackRecord {
    call_id: Option<Uuid>,
    customer_account_id: Option<Uuid>,
    verified: Option<bool>,
    order_id: Option<Uuid>,
    #[serde(default)]
    lines: Vec<FallbackLine>,
    from_e164: Option<String>,
}

/// Imports orders the voice agent saved to a file while the API was down. Safe to run twice.
#[utoipa::path(post, path = "/api/v1/orders/import-fallback", request_body = ImportReq, responses((status = 200, body = ImportRes)), tag = "dashboard")]
pub async fn import_fallback(
    State(st): State<AppState>,
    staff: Staff,
    Json(req): Json<ImportReq>,
) -> ApiResult<ImportRes> {
    staff.require(&["sales"])?;
    let sid = staff.supplier_id;
    let mut created = Vec::new();
    let mut skipped = Vec::new();
    for (n, raw) in req
        .jsonl
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
    {
        let row = n + 1;
        let rec: FallbackRecord = match serde_json::from_str(raw) {
            Ok(r) => r,
            Err(e) => {
                skipped.push(format!("Line {row}: not a saved order ({e})"));
                continue;
            }
        };
        let mut tx = tenant(&st, &staff).await?;
        // Already in the system? (submitted before the outage, or imported before)
        if let Some(call) = rec.call_id {
            let exists: bool = sqlx::query_scalar!(
                "select exists(select 1 from orders where call_id = $1 and status <> 'draft')",
                call
            )
            .fetch_one(&mut *tx)
            .await?
            .unwrap_or(false);
            if exists {
                skipped.push(format!(
                    "Line {row}: this call's order is already in the system"
                ));
                continue;
            }
            let known: bool =
                sqlx::query_scalar!("select exists(select 1 from calls where id = $1)", call)
                    .fetch_one(&mut *tx)
                    .await?
                    .unwrap_or(false);
            if !known {
                skipped.push(format!(
                    "Line {row}: call {call} belongs to another business"
                ));
                continue;
            }
        }
        let verified = rec.verified.unwrap_or(false) && rec.customer_account_id.is_some();
        let order_id = match rec.order_id {
            Some(o)
                if q::order_header(&mut tx, o)
                    .await?
                    .is_some_and(|h| h.status == "draft") =>
            {
                sqlx::query!("delete from order_lines where order_id = $1", o)
                    .execute(&mut *tx)
                    .await?;
                o
            }
            _ => {
                q::create_order(
                    &mut tx,
                    sid,
                    rec.customer_account_id,
                    None,
                    rec.call_id,
                    verified,
                )
                .await?
            }
        };
        let order = q::order_header(&mut tx, order_id)
            .await?
            .ok_or(ApiError::NotFound("order"))?;
        let mut added = 0;
        for l in &rec.lines {
            let Some(pid) = l.product_id else {
                skipped.push(format!(
                    "Line {row}: \"{}\" had no product, add it by hand",
                    l.description.as_deref().unwrap_or("?")
                ));
                continue;
            };
            let Some(product) = q::product_for_sale(&mut tx, pid).await? else {
                skipped.push(format!("Line {row}: unknown product {pid}"));
                continue;
            };
            if check_qty(l.qty).is_err() {
                skipped.push(format!("Line {row}: bad quantity {}", l.qty));
                continue;
            }
            let priced = price_for(&mut tx, &order, &product, l.qty).await?;
            q::insert_line(
                &mut tx,
                &q::NewLine {
                    supplier_id: sid,
                    order_id,
                    product_id: pid,
                    qty: l.qty,
                    unit_price_excl_vat_cents: priced.unit,
                    vat_rate_bp: priced.vat_bp,
                    line_total_cents: priced.unit * i64::from(l.qty),
                    spoken_text: l.description.as_deref(),
                    match_confidence: None,
                    source: "spoken",
                },
            )
            .await?;
            added += 1;
        }
        if added == 0 {
            skipped.push(format!("Line {row}: no lines could be imported"));
            continue;
        }
        recalc(&mut tx, order_id).await?;
        let reason = if verified {
            "unclear_line"
        } else {
            "unverified"
        };
        q::set_order_status(&mut tx, order_id, "on_hold", Some(reason), None).await?;
        q::add_hold(&mut tx, sid, order_id, reason).await?;
        let reference = db::messaging::order_ref(
            d::order_head(&mut tx, order_id)
                .await?
                .and_then(|h| h.order_number),
            order_id,
        );
        db::messaging::create_task(
            &mut tx,
            sid,
            "order_hold",
            rec.customer_account_id,
            None,
            &format!(
                "Order {reference} was saved while the system was down (caller {}). Check it with the customer, then release it.",
                rec.from_e164.as_deref().unwrap_or("unknown")
            ),
        )
        .await?;
        d::audit(
            &mut tx,
            sid,
            &staff.actor(),
            "order.import_fallback",
            "order",
            Some(order_id),
        )
        .await?;
        tx.commit().await?;
        created.push(reference);
    }
    Ok(Json(ImportRes { created, skipped }))
}

// ---------- tasks ----------

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct TaskQuery {
    /// open (default), done or cancelled
    pub status: Option<String>,
}

/// Work waiting for staff: callbacks, holds, change requests, messages.
#[utoipa::path(get, path = "/api/v1/tasks", params(TaskQuery), responses((status = 200, body = Vec<TaskRow>)), tag = "dashboard")]
pub async fn list_tasks(
    State(st): State<AppState>,
    staff: Staff,
    Query(p): Query<TaskQuery>,
) -> ApiResult<Vec<TaskRow>> {
    let mut tx = tenant(&st, &staff).await?;
    Ok(Json(
        d2::tasks(&mut tx, p.status.as_deref().unwrap_or("open"), 200).await?,
    ))
}

#[derive(Deserialize, ToSchema)]
pub struct TaskUpdate {
    /// open | done | cancelled
    pub status: String,
}

/// Marks a task done (or reopens it).
#[utoipa::path(patch, path = "/api/v1/tasks/{id}", params(("id" = Uuid, Path)), request_body = TaskUpdate, responses((status = 200)), tag = "dashboard")]
pub async fn update_task(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
    Json(req): Json<TaskUpdate>,
) -> Result<(), ApiError> {
    if !matches!(req.status.as_str(), "open" | "done" | "cancelled") {
        return Err(ApiError::BadRequest(
            "status must be open, done or cancelled".into(),
        ));
    }
    let mut tx = tenant(&st, &staff).await?;
    if !d2::set_task_status(&mut tx, id, &req.status, Some(staff.session.user_id)).await? {
        return Err(ApiError::NotFound("task"));
    }
    d::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        &format!("task.{}", req.status),
        "task",
        Some(id),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}
