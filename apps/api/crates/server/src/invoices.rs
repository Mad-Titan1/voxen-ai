//! Our own SARS tax invoices and credit notes, for suppliers who don't use Sage or Xero.
//!
//! A full tax invoice (VAT Act section 20(4)) carries: the words "Tax Invoice"; the
//! supplier's name, address and VAT number; the recipient's name, address and VAT number
//! (when registered); a serial number and date; a description, quantity and value of each
//! supply; and the VAT charged with the total. We always issue a full invoice, which is
//! valid for any amount (an abridged one is only an option at R5,000 or less).
//!
//! Numbers are sequential per supplier with no gaps (`document_counters`, taken inside the
//! issuing transaction). Issued documents are immutable: a database trigger refuses any
//! update or delete, and the PDF is always drawn from the stored snapshot.

use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use chrono::Utc;
use db::accounting as qa;
use domain::{LineInput, compute_totals};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgConnection;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::AppState;
use crate::agent::{ApiError, ApiResult};
use crate::auth::Staff;
use crate::pdf::{PAGE_H, PAGE_W, Pdf};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/invoices", get(list_invoices))
        .route("/api/v1/invoices/{id}", get(invoice_detail))
        .route("/api/v1/invoices/{id}/pdf", get(invoice_pdf))
        .route(
            "/api/v1/invoices/{id}/credit-notes",
            post(create_credit_note),
        )
        .route("/api/v1/credit-notes/{id}/pdf", get(credit_note_pdf))
        .route("/i/{id}/{token}", get(public_invoice_pdf))
}

pub fn invoice_display_number(n: i64) -> String {
    format!("INV-{n:06}")
}

pub fn credit_note_display_number(n: i64) -> String {
    format!("CN-{n:06}")
}

#[derive(Debug, thiserror::Error)]
pub enum IssueError {
    #[error("{0}")]
    NotReady(String),
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

impl From<IssueError> for ApiError {
    fn from(e: IssueError) -> Self {
        match e {
            IssueError::NotReady(m) => Self::Conflict(m),
            IssueError::Db(e) => Self::from(e),
        }
    }
}

fn party_supplier(s: &qa::SupplierForInvoice) -> Value {
    json!({
        "name": s.trading_name.clone().unwrap_or_else(|| s.name.clone()),
        "legal_name": s.name,
        "address": s.address,
        "vat_number": s.vat_number,
    })
}

/// Issues the tax invoice for a dispatched order. Safe to call twice: returns the
/// existing invoice id. Run inside a tenant transaction; commit to keep the number.
///
/// # Errors
/// `NotReady` when details the law requires are missing; database errors.
pub async fn issue_for_order(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    order_id: Uuid,
) -> Result<(Uuid, bool), IssueError> {
    if let Some(id) = qa::invoice_for_order(conn, order_id).await? {
        return Ok((id, false));
    }
    let order = qa::order_for_accounting(conn, order_id)
        .await?
        .ok_or_else(|| IssueError::NotReady("Order not found.".into()))?;
    let supplier = qa::supplier_for_invoice(conn, supplier_id)
        .await?
        .ok_or_else(|| IssueError::NotReady("Supplier not found.".into()))?;
    if supplier
        .vat_number
        .as_deref()
        .is_none_or(|v| v.trim().is_empty())
        || supplier
            .address
            .as_deref()
            .is_none_or(|v| v.trim().is_empty())
    {
        return Err(IssueError::NotReady(
            "Add your VAT number and address under Settings → Business before Voxen can issue tax invoices.".into(),
        ));
    }
    let account_id = order
        .customer_account_id
        .ok_or_else(|| IssueError::NotReady("The order has no customer account.".into()))?;
    let customer = qa::customer_for_invoice(conn, account_id)
        .await?
        .ok_or_else(|| IssueError::NotReady("Customer not found.".into()))?;
    let lines = qa::lines_for_accounting(conn, order_id).await?;
    if lines.is_empty() {
        return Err(IssueError::NotReady("The order has no lines.".into()));
    }
    // Recalculate from the lines with the same rules as the order, and refuse if the
    // stored order totals disagree (they never should).
    let totals = compute_totals(
        &lines
            .iter()
            .map(|l| LineInput {
                qty: l.qty,
                unit_price_excl_vat_cents: l.unit_price_excl_vat_cents,
                vat_rate_bp: u32::try_from(l.vat_rate_bp).unwrap_or(1500),
            })
            .collect::<Vec<_>>(),
    )
    .map_err(|e| IssueError::NotReady(e.to_string()))?;
    if totals.total_incl_vat_cents != order.total_cents {
        return Err(IssueError::NotReady(format!(
            "Order total {} doesn't match its lines {}; open the order and save it again.",
            order.total_cents, totals.total_incl_vat_cents
        )));
    }

    let number = qa::next_number(conn, supplier_id, "invoice").await?;
    let issued_at = Utc::now();
    let snapshot = json!({
        "document": "Tax Invoice",
        "number": number,
        "display_number": invoice_display_number(number),
        "date": qa::sast_date(issued_at).format("%Y-%m-%d").to_string(),
        "order_reference": db::messaging::order_ref(order.order_number, order.id),
        "supplier": party_supplier(&supplier),
        "customer": {
            "name": customer.business_name,
            "account_code": customer.account_code,
            "address": customer.billing_address.clone().or(customer.delivery_address.clone()),
            "vat_number": customer.vat_number,
        },
        "lines": lines.iter().zip(&totals.lines).map(|(l, t)| json!({
            "sku": l.sku,
            "description": match &l.pack_size { Some(p) if !p.is_empty() => format!("{} ({p})", l.description), _ => l.description.clone() },
            "qty": l.qty,
            "unit_price_excl_vat_cents": l.unit_price_excl_vat_cents,
            "vat_rate_bp": l.vat_rate_bp,
            "line_total_excl_vat_cents": t.line_total_excl_vat_cents,
        })).collect::<Vec<_>>(),
        "subtotal_excl_vat_cents": totals.subtotal_excl_vat_cents,
        "vat_cents": totals.vat_cents,
        "total_incl_vat_cents": totals.total_incl_vat_cents,
    });
    let pdf = render(&snapshot);
    let sha = hex_sha(&pdf);
    let id = qa::insert_invoice(
        conn,
        &qa::NewInvoice {
            supplier_id,
            order_id,
            customer_account_id: Some(account_id),
            number,
            issued_at,
            subtotal_cents: totals.subtotal_excl_vat_cents,
            vat_cents: totals.vat_cents,
            total_cents: totals.total_incl_vat_cents,
            snapshot: &snapshot,
            pdf_sha256: &sha,
        },
    )
    .await?;
    Ok((id, true))
}

fn hex_sha(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(bytes))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreditLine {
    /// Position of the line on the invoice, from 0.
    pub line: usize,
    pub qty: i32,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreditNoteReq {
    pub lines: Vec<CreditLine>,
    /// Printed on the credit note, e.g. "2 cases returned damaged".
    pub reason: String,
}

fn snap_lines(snapshot: &Value) -> Vec<Value> {
    snapshot
        .get("lines")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn snap_i64(v: &Value, k: &str) -> i64 {
    v.get(k).and_then(Value::as_i64).unwrap_or(0)
}

/// Issues a credit note for returned goods against an invoice.
///
/// # Errors
/// `NotReady` for quantities that weren't invoiced or were already credited.
pub async fn issue_credit_note(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    invoice_id: Uuid,
    req: &CreditNoteReq,
) -> Result<Uuid, IssueError> {
    let inv = qa::invoice(conn, invoice_id)
        .await?
        .ok_or_else(|| IssueError::NotReady("Invoice not found.".into()))?;
    if req.reason.trim().is_empty() {
        return Err(IssueError::NotReady(
            "Say why (it's printed on the credit note).".into(),
        ));
    }
    let lines = snap_lines(&inv.snapshot);
    let mut credited = vec![0_i64; lines.len()];
    for cn in qa::credit_notes_for(conn, invoice_id).await? {
        for l in snap_lines(&cn.snapshot) {
            if let Some(i) = l
                .get("invoice_line")
                .and_then(Value::as_u64)
                .and_then(|i| usize::try_from(i).ok())
                && let Some(c) = credited.get_mut(i)
            {
                *c += snap_i64(&l, "qty");
            }
        }
    }
    let mut picked = Vec::new();
    for cl in &req.lines {
        let line = lines.get(cl.line).ok_or_else(|| {
            IssueError::NotReady(format!("Line {} isn't on the invoice.", cl.line + 1))
        })?;
        let left = snap_i64(line, "qty") - credited.get(cl.line).copied().unwrap_or(0);
        if cl.qty < 1 || i64::from(cl.qty) > left {
            return Err(IssueError::NotReady(format!(
                "Line {}: you can credit 1 to {left}.",
                cl.line + 1
            )));
        }
        credited[cl.line] += i64::from(cl.qty);
        picked.push((cl.line, cl.qty, line.clone()));
    }
    if picked.is_empty() {
        return Err(IssueError::NotReady("Choose at least one line.".into()));
    }
    let totals = compute_totals(
        &picked
            .iter()
            .map(|(_, qty, l)| LineInput {
                qty: *qty,
                unit_price_excl_vat_cents: snap_i64(l, "unit_price_excl_vat_cents"),
                vat_rate_bp: u32::try_from(snap_i64(l, "vat_rate_bp")).unwrap_or(1500),
            })
            .collect::<Vec<_>>(),
    )
    .map_err(|e| IssueError::NotReady(e.to_string()))?;
    let number = qa::next_number(conn, supplier_id, "credit_note").await?;
    let issued_at = Utc::now();
    let snapshot = json!({
        "document": "Credit Note",
        "number": number,
        "display_number": credit_note_display_number(number),
        "date": qa::sast_date(issued_at).format("%Y-%m-%d").to_string(),
        "invoice_number": inv.snapshot.get("display_number"),
        "invoice_date": inv.snapshot.get("date"),
        "order_reference": inv.snapshot.get("order_reference"),
        "reason": req.reason.trim(),
        "supplier": inv.snapshot.get("supplier"),
        "customer": inv.snapshot.get("customer"),
        "lines": picked.iter().zip(&totals.lines).map(|((i, qty, l), t)| json!({
            "invoice_line": i,
            "sku": l.get("sku"),
            "description": l.get("description"),
            "qty": qty,
            "unit_price_excl_vat_cents": snap_i64(l, "unit_price_excl_vat_cents"),
            "vat_rate_bp": snap_i64(l, "vat_rate_bp"),
            "line_total_excl_vat_cents": t.line_total_excl_vat_cents,
        })).collect::<Vec<_>>(),
        "subtotal_excl_vat_cents": totals.subtotal_excl_vat_cents,
        "vat_cents": totals.vat_cents,
        "total_incl_vat_cents": totals.total_incl_vat_cents,
    });
    Ok(qa::insert_credit_note(
        conn,
        &qa::NewCreditNote {
            supplier_id,
            invoice_id,
            number,
            issued_at,
            reason: req.reason.trim(),
            subtotal_cents: totals.subtotal_excl_vat_cents,
            vat_cents: totals.vat_cents,
            total_cents: totals.total_incl_vat_cents,
            snapshot: &snapshot,
        },
    )
    .await?)
}

// ---------- PDF ----------

fn s<'a>(v: &'a Value, path: &[&str]) -> &'a str {
    let mut cur = v;
    for p in path {
        cur = cur.get(*p).unwrap_or(&Value::Null);
    }
    cur.as_str().unwrap_or("")
}

fn wrap(text: &str, max_chars: usize) -> Vec<String> {
    let mut out = Vec::new();
    for para in text.split('\n') {
        let mut line = String::new();
        for word in para.split_whitespace() {
            if !line.is_empty() && line.len() + word.len() + 1 > max_chars {
                out.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        if !line.is_empty() {
            out.push(line);
        }
    }
    out
}

/// Draws a tax invoice or credit note from its snapshot. Deterministic: the same snapshot
/// always gives the same bytes.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn render(doc: &Value) -> Vec<u8> {
    let rand = |k: &str| domain::format_rand(snap_i64(doc, k));
    let mut pdf = Pdf::new();
    let left = 40.0;
    let right = PAGE_W - 40.0;
    let title = s(doc, &["document"]).to_uppercase();
    let lines = snap_lines(doc);
    let mut page = 1;

    let header = |pdf: &mut Pdf, page: usize| -> f32 {
        let mut y = PAGE_H - 50.0;
        pdf.text(left, y, 20.0, true, &title);
        pdf.text_right(right, y, 12.0, true, s(doc, &["display_number"]));
        y -= 16.0;
        pdf.text_right(
            right,
            y,
            9.0,
            false,
            &format!("Date: {}", s(doc, &["date"])),
        );
        y -= 12.0;
        if let Some(inv) = doc.get("invoice_number").and_then(Value::as_str) {
            pdf.text_right(
                right,
                y,
                9.0,
                false,
                &format!("For tax invoice {inv} of {}", s(doc, &["invoice_date"])),
            );
            y -= 12.0;
        }
        pdf.text_right(
            right,
            y,
            9.0,
            false,
            &format!("Order {}   Page {page}", s(doc, &["order_reference"])),
        );
        // From
        let mut yl = PAGE_H - 74.0;
        pdf.text(left, yl, 11.0, true, s(doc, &["supplier", "name"]));
        yl -= 12.0;
        let legal = s(doc, &["supplier", "legal_name"]);
        if legal != s(doc, &["supplier", "name"]) {
            pdf.text(left, yl, 8.0, false, legal);
            yl -= 11.0;
        }
        for l in wrap(s(doc, &["supplier", "address"]), 60) {
            pdf.text(left, yl, 8.0, false, &l);
            yl -= 10.0;
        }
        pdf.text(
            left,
            yl,
            8.0,
            true,
            &format!("VAT number: {}", s(doc, &["supplier", "vat_number"])),
        );
        yl -= 22.0;
        // To
        pdf.text(left, yl, 8.0, true, "TO");
        yl -= 12.0;
        pdf.text(left, yl, 10.0, true, s(doc, &["customer", "name"]));
        pdf.text_right(
            right,
            yl,
            8.0,
            false,
            &format!("Account {}", s(doc, &["customer", "account_code"])),
        );
        yl -= 11.0;
        for l in wrap(s(doc, &["customer", "address"]), 70) {
            pdf.text(left, yl, 8.0, false, &l);
            yl -= 10.0;
        }
        let cvat = s(doc, &["customer", "vat_number"]);
        if !cvat.is_empty() {
            pdf.text(
                left,
                yl,
                8.0,
                false,
                &format!("Customer VAT number: {cvat}"),
            );
            yl -= 10.0;
        }
        if let Some(r) = doc.get("reason").and_then(Value::as_str) {
            yl -= 4.0;
            pdf.text(left, yl, 9.0, false, &format!("Reason: {r}"));
            yl -= 10.0;
        }
        yl -= 14.0;
        let y = yl.min(y - 20.0);
        pdf.text(left, y, 8.0, true, "Code");
        pdf.text(left + 70.0, y, 8.0, true, "Description");
        pdf.text_right(left + 345.0, y, 8.0, true, "Qty");
        pdf.text_right(left + 415.0, y, 8.0, true, "Unit excl.");
        pdf.text_right(left + 450.0, y, 8.0, true, "VAT");
        pdf.text_right(right, y, 8.0, true, "Total excl.");
        pdf.line(left, y - 4.0, right, y - 4.0, 0.6);
        y - 16.0
    };

    let mut y = header(&mut pdf, page);
    for l in &lines {
        let desc = wrap(
            l.get("description").and_then(Value::as_str).unwrap_or(""),
            48,
        );
        let need = 12.0 * desc.len().max(1) as f32;
        if y - need < 150.0 {
            pdf.new_page();
            page += 1;
            y = header(&mut pdf, page);
        }
        pdf.text(
            left,
            y,
            8.0,
            false,
            l.get("sku").and_then(Value::as_str).unwrap_or(""),
        );
        for (i, d) in desc.iter().enumerate() {
            pdf.text(left + 70.0, y - 10.0 * i as f32, 8.0, false, d);
        }
        pdf.text_right(left + 345.0, y, 8.0, false, &snap_i64(l, "qty").to_string());
        pdf.text_right(
            left + 415.0,
            y,
            8.0,
            false,
            &domain::format_rand(snap_i64(l, "unit_price_excl_vat_cents")),
        );
        pdf.text_right(
            left + 450.0,
            y,
            8.0,
            false,
            &format!("{}%", snap_i64(l, "vat_rate_bp") / 100),
        );
        pdf.text_right(
            right,
            y,
            8.0,
            false,
            &domain::format_rand(snap_i64(l, "line_total_excl_vat_cents")),
        );
        y -= need;
    }
    pdf.line(left, y + 4.0, right, y + 4.0, 0.6);
    y -= 10.0;
    for (label, key, bold) in [
        ("Total excl. VAT", "subtotal_excl_vat_cents", false),
        ("VAT at 15%", "vat_cents", false),
        ("Total incl. VAT", "total_incl_vat_cents", true),
    ] {
        pdf.text_right(right - 110.0, y, 9.0, bold, label);
        pdf.text_right(right, y, 9.0, bold, &rand(key));
        y -= 14.0;
    }
    pdf.text(left, 40.0, 7.0, false, "Amounts in South African rand. This document was issued by Voxen for the supplier named above.");
    pdf.finish()
}

fn pdf_response(bytes: Vec<u8>, filename: &str) -> Response {
    (
        [
            (header::CONTENT_TYPE, "application/pdf".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("inline; filename=\"{filename}.pdf\""),
            ),
            (header::CACHE_CONTROL, "private, no-store".to_string()),
        ],
        bytes,
    )
        .into_response()
}

// ---------- links for customers ----------

/// Signed link to an invoice PDF, for the WhatsApp/email notice.
#[must_use]
pub fn public_link(st: &AppState, invoice_id: Uuid) -> String {
    format!(
        "{}/i/{invoice_id}/{}",
        st.cfg.public_api_url.trim_end_matches('/'),
        crate::notify::signed_token(&st.cfg.session_secret, "invoice", invoice_id)
    )
}

async fn public_invoice_pdf(
    State(st): State<AppState>,
    Path((id, token)): Path<(Uuid, String)>,
) -> Result<Response, ApiError> {
    if !crate::notify::signed_token_ok(&st.cfg.session_secret, "invoice", id, &token) {
        return Err(ApiError::NotFound("invoice"));
    }
    let mut conn = st.pool.acquire().await?;
    let snap = sqlx::query_scalar!("select snapshot from invoices where id = $1", id)
        .fetch_optional(&mut *conn)
        .await?
        .ok_or(ApiError::NotFound("invoice"))?;
    let name = s(&snap, &["display_number"]).to_string();
    Ok(pdf_response(render(&snap), &name))
}

// ---------- dashboard routes ----------

async fn tenant(
    st: &AppState,
    staff: &Staff,
) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, ApiError> {
    Ok(db::begin_tenant(&st.pool, staff.supplier_id).await?)
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct InvoiceQuery {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Serialize, ToSchema)]
pub struct InvoiceList {
    pub invoices: Vec<qa::InvoiceRow>,
    pub total: i64,
}

/// Tax invoices Voxen issued, newest first.
#[utoipa::path(get, path = "/api/v1/invoices", params(InvoiceQuery), responses((status = 200, body = InvoiceList)), tag = "dashboard")]
pub async fn list_invoices(
    State(st): State<AppState>,
    staff: Staff,
    Query(q): Query<InvoiceQuery>,
) -> ApiResult<InvoiceList> {
    staff.require(&["accounts", "sales", "dispatch"])?;
    let mut tx = tenant(&st, &staff).await?;
    let (invoices, total) = qa::list_invoices(
        &mut tx,
        q.limit.unwrap_or(50).clamp(1, 200),
        q.offset.unwrap_or(0).max(0),
    )
    .await?;
    Ok(Json(InvoiceList { invoices, total }))
}

#[derive(Serialize, ToSchema)]
pub struct InvoiceLine {
    pub sku: String,
    pub description: String,
    pub qty: i64,
    /// Not yet credited.
    pub creditable_qty: i64,
    pub unit_price_excl_vat_cents: i64,
    pub line_total_excl_vat_cents: i64,
}

#[derive(Serialize, ToSchema)]
pub struct InvoiceDetail {
    pub invoice: qa::InvoiceRow,
    pub display_number: String,
    pub lines: Vec<InvoiceLine>,
    pub credit_notes: Vec<CreditNoteOut>,
}

#[derive(Serialize, ToSchema)]
pub struct CreditNoteOut {
    #[serde(flatten)]
    pub row: qa::CreditNoteRow,
    pub display_number: String,
}

async fn detail(conn: &mut PgConnection, id: Uuid) -> Result<InvoiceDetail, ApiError> {
    let inv = qa::invoice(conn, id)
        .await?
        .ok_or(ApiError::NotFound("invoice"))?;
    let notes = qa::credit_notes_for(conn, id).await?;
    let lines = snap_lines(&inv.snapshot);
    let mut credited = vec![0_i64; lines.len()];
    for n in &notes {
        for l in snap_lines(&n.snapshot) {
            if let Some(c) = l
                .get("invoice_line")
                .and_then(Value::as_u64)
                .and_then(|i| usize::try_from(i).ok())
                .and_then(|i| credited.get_mut(i))
            {
                *c += snap_i64(&l, "qty");
            }
        }
    }
    Ok(InvoiceDetail {
        display_number: s(&inv.snapshot, &["display_number"]).to_string(),
        lines: lines
            .iter()
            .zip(credited)
            .map(|(l, c)| InvoiceLine {
                sku: s(l, &["sku"]).to_string(),
                description: s(l, &["description"]).to_string(),
                qty: snap_i64(l, "qty"),
                creditable_qty: snap_i64(l, "qty") - c,
                unit_price_excl_vat_cents: snap_i64(l, "unit_price_excl_vat_cents"),
                line_total_excl_vat_cents: snap_i64(l, "line_total_excl_vat_cents"),
            })
            .collect(),
        credit_notes: notes
            .into_iter()
            .map(|row| CreditNoteOut {
                display_number: credit_note_display_number(row.number),
                row,
            })
            .collect(),
        invoice: inv.row,
    })
}

/// One invoice with its lines and credit notes.
#[utoipa::path(get, path = "/api/v1/invoices/{id}", params(("id" = Uuid, Path)), responses((status = 200, body = InvoiceDetail)), tag = "dashboard")]
pub async fn invoice_detail(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
) -> ApiResult<InvoiceDetail> {
    let mut tx = tenant(&st, &staff).await?;
    Ok(Json(detail(&mut tx, id).await?))
}

/// The invoice as a PDF.
#[utoipa::path(get, path = "/api/v1/invoices/{id}/pdf", params(("id" = Uuid, Path)), responses((status = 200, content_type = "application/pdf")), tag = "dashboard")]
pub async fn invoice_pdf(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
) -> Result<Response, ApiError> {
    let mut tx = tenant(&st, &staff).await?;
    let inv = qa::invoice(&mut tx, id)
        .await?
        .ok_or(ApiError::NotFound("invoice"))?;
    let name = s(&inv.snapshot, &["display_number"]).to_string();
    Ok(pdf_response(render(&inv.snapshot), &name))
}

/// Credits returned goods against an invoice.
#[utoipa::path(post, path = "/api/v1/invoices/{id}/credit-notes", params(("id" = Uuid, Path)), request_body = CreditNoteReq, responses((status = 200, body = InvoiceDetail), (status = 409)), tag = "dashboard")]
pub async fn create_credit_note(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
    Json(req): Json<CreditNoteReq>,
) -> ApiResult<InvoiceDetail> {
    staff.require(&["accounts"])?;
    let mut tx = tenant(&st, &staff).await?;
    let cn = issue_credit_note(&mut tx, staff.supplier_id, id, &req).await?;
    db::dash::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "credit_note.issue",
        "credit_note",
        Some(cn),
    )
    .await?;
    let out = detail(&mut tx, id).await?;
    tx.commit().await?;
    Ok(Json(out))
}

/// A credit note as a PDF.
#[utoipa::path(get, path = "/api/v1/credit-notes/{id}/pdf", params(("id" = Uuid, Path)), responses((status = 200, content_type = "application/pdf")), tag = "dashboard")]
pub async fn credit_note_pdf(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
) -> Result<Response, ApiError> {
    let mut tx = tenant(&st, &staff).await?;
    let cn = qa::credit_note(&mut tx, id)
        .await?
        .ok_or(ApiError::NotFound("credit note"))?;
    Ok(pdf_response(
        render(&cn.snapshot),
        &credit_note_display_number(cn.number),
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn pdf_has_the_words_the_law_needs_and_is_deterministic() {
        let doc = json!({
            "document": "Tax Invoice", "display_number": "INV-000001", "date": "2026-12-19", "order_reference": "VX-00042",
            "supplier": {"name": "Mzansi Traders", "legal_name": "Mzansi Traders (Pty) Ltd", "address": "1 Test Street, Johannesburg", "vat_number": "4000000000"},
            "customer": {"name": "Thabo's Spaza", "account_code": "SPAZ001", "address": "2 Main Rd, Soweto", "vat_number": "4123456789"},
            "lines": [{"sku": "MZ1001", "description": "Coca-Cola 2L", "qty": 3, "unit_price_excl_vat_cents": 1999, "vat_rate_bp": 1500, "line_total_excl_vat_cents": 5997}],
            "subtotal_excl_vat_cents": 5997, "vat_cents": 900, "total_incl_vat_cents": 6897
        });
        let a = render(&doc);
        assert_eq!(a, render(&doc));
        let text = String::from_utf8_lossy(&a);
        for needle in [
            "TAX INVOICE",
            "INV-000001",
            "VAT number: 4000000000",
            "Customer VAT number: 4123456789",
            "Thabo's Spaza",
            "Coca-Cola 2L",
            "Total incl. VAT",
            &domain::format_rand(6897),
        ] {
            assert!(text.contains(needle), "missing {needle}");
        }
    }

    #[test]
    fn numbers_are_padded() {
        assert_eq!(invoice_display_number(42), "INV-000042");
        assert_eq!(credit_note_display_number(7), "CN-000007");
    }
}
