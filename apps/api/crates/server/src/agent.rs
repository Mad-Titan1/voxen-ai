//! `/agent/v1/*`: the tools the voice agent calls during a phone call.
//!
//! Every request carries `Authorization: Bearer <AGENT_SERVICE_TOKEN>`. All
//! requests except `calls/start` also carry `X-Supplier-Id`; the API opens a
//! tenant transaction for that supplier, so row-level security, not the agent,
//! decides what can be read or written. Responses hold short `say` text the
//! agent can speak plus machine fields. Money is always calculated here.

use axum::extract::{FromRequestParts, Path, State};
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use chrono::{FixedOffset, Utc, Weekday};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use utoipa::ToSchema;
use uuid::Uuid;

use db::agent as q;
use domain::{
    CreditDecision, CreditHoldReason, CreditPosition, LineInput, PaymentType, PriceTier, RouteDay,
    Special, SpecialKind,
};

use crate::AppState;

/// Below this the agent must offer choices instead of picking a product.
pub const MATCH_THRESHOLD: f32 = 0.6;
const DEFAULT_VAT_BP: i32 = 1500;

// ---------- errors ----------

#[derive(Debug)]
pub enum ApiError {
    Unauthorized,
    /// Signed in but not allowed. The code tells the dashboard what to do.
    Forbidden(&'static str, String),
    BadRequest(String),
    NotFound(&'static str),
    Conflict(String),
    Internal(String),
}

impl From<sqlx::Error> for ApiError {
    fn from(e: sqlx::Error) -> Self {
        tracing::error!(error = %e, "database error");
        Self::Internal("database error".into())
    }
}

impl From<db::DbError> for ApiError {
    fn from(e: db::DbError) -> Self {
        tracing::error!(error = %e, "database error");
        Self::Internal("database error".into())
    }
}

#[derive(Serialize, ToSchema)]
pub struct ErrorBody {
    pub error: String,
    /// What the agent can say to the caller.
    pub say: String,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, error, say) = match self {
            Self::Unauthorized => (
                StatusCode::UNAUTHORIZED,
                "unauthorized".to_string(),
                "Sorry, something went wrong on our side.".to_string(),
            ),
            Self::Forbidden(code, m) => (StatusCode::FORBIDDEN, code.to_string(), m),
            Self::BadRequest(m) => (StatusCode::BAD_REQUEST, m.clone(), m),
            Self::NotFound(what) => (
                StatusCode::NOT_FOUND,
                format!("{what} not found"),
                format!("I couldn't find that {what}."),
            ),
            Self::Conflict(m) => (StatusCode::CONFLICT, m.clone(), m),
            Self::Internal(m) => {
                // Details go to the log, never to the browser or the caller.
                tracing::error!(error = %m, "internal error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal".to_string(),
                    "Sorry, our system is slow right now. Let me take a message.".to_string(),
                )
            }
        };
        (status, Json(ErrorBody { error, say })).into_response()
    }
}

pub type ApiResult<T> = Result<Json<T>, ApiError>;

// ---------- auth ----------

/// Proof that the caller holds the service token.
pub struct ServiceAuth;

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl FromRequestParts<AppState> for ServiceAuth {
    type Rejection = ApiError;
    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let expected = state.agent_service_token.as_bytes();
        if expected.is_empty() {
            return Err(ApiError::Unauthorized); // never open when unconfigured
        }
        let given = parts
            .headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .unwrap_or("");
        if constant_time_eq(given.as_bytes(), expected) {
            Ok(Self)
        } else {
            Err(ApiError::Unauthorized)
        }
    }
}

/// Service token plus the supplier this request acts for.
pub struct Tenant(pub Uuid);

impl FromRequestParts<AppState> for Tenant {
    type Rejection = ApiError;
    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        ServiceAuth::from_request_parts(parts, state).await?;
        let id = parts
            .headers
            .get("x-supplier-id")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| Uuid::parse_str(v).ok())
            .ok_or_else(|| ApiError::BadRequest("X-Supplier-Id header missing".into()))?;
        Ok(Self(id))
    }
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/agent/v1/calls/start", post(start_call))
        .route("/agent/v1/identify", post(identify))
        .route("/agent/v1/products/search", post(search_products))
        .route("/agent/v1/customers/{id}/usual", get(usual_order))
        .route("/agent/v1/orders", post(create_order))
        .route("/agent/v1/orders/{id}/lines", post(add_line))
        .route("/agent/v1/orders/{id}/lines/{line_id}", patch(update_line))
        .route("/agent/v1/orders/{id}/lines/{line_id}", delete(remove_line))
        .route("/agent/v1/orders/{id}/summary", get(order_summary))
        .route("/agent/v1/orders/{id}/submit", post(submit_order))
        .route("/agent/v1/calls/{id}/turns", post(log_turn))
        .route("/agent/v1/calls/{id}/end", post(end_call))
        .route("/agent/v1/calls/{id}/handoff", post(handoff))
        .route("/agent/v1/orders/{id}/suggestions", get(suggestions))
        .route("/agent/v1/orders/{id}/credit", get(credit))
        .route("/agent/v1/orders/{id}/delivery", get(delivery))
        .route("/agent/v1/customers/{id}/orders/recent", get(recent_orders))
        .route("/agent/v1/products/{id}/availability", post(availability))
}

// ---------- calls/start ----------

#[derive(Deserialize, ToSchema)]
pub struct StartCallReq {
    /// The number the caller dialled (identifies the supplier).
    pub to_e164: String,
    pub from_e164: Option<String>,
    /// A/B variant label chosen by the agent ("A" or "B").
    pub variant: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct StartCallRes {
    pub call_id: Uuid,
    pub supplier_id: Uuid,
    pub business_name: String,
    /// Greeting including the mandatory AI and recording disclosure, in the
    /// caller's preferred language when their number is known.
    pub greeting: String,
    /// en-ZA | af-ZA | zu-ZA
    pub language: String,
}

/// The mandatory disclosure, per language. Supplier settings can change the
/// opening line but never remove this. Afrikaans and isiZulu wording must be
/// checked by native speakers before a pilot (docs/DECISIONS.md).
pub fn disclosure(language: &str) -> &'static str {
    match language {
        "af-ZA" => "Ek is die KI-bestellingsassistent, en hierdie oproep word opgeneem.",
        "zu-ZA" => "Ngiwumsizi we-oda we-AI, futhi lolu cingo luyaqoshwa.",
        _ => "I'm the AI order assistant, and this call is recorded.",
    }
}

fn greeting(language: &str, business_name: &str, opening: Option<&str>) -> String {
    let (default_open, help) = match language {
        "af-ZA" => (
            format!("Dankie dat u {business_name} skakel"),
            "Hoe kan ek help?",
        ),
        "zu-ZA" => (
            format!("Siyabonga ngokushayela u-{business_name}"),
            "Ngingakusiza ngani?",
        ),
        _ => (
            format!("Thank you for calling {business_name}"),
            "How can I help?",
        ),
    };
    // A custom opening line is only used in English, the language staff wrote it in.
    let open = opening
        .filter(|_| language == "en-ZA")
        .map_or(default_open, str::to_string);
    format!("{open}. {} {help}", disclosure(language))
}

#[utoipa::path(post, path = "/agent/v1/calls/start", request_body = StartCallReq, responses((status = 200, body = StartCallRes)))]
pub async fn start_call(
    _auth: ServiceAuth,
    State(st): State<AppState>,
    Json(req): Json<StartCallReq>,
) -> ApiResult<StartCallRes> {
    let supplier = q::resolve_number(&st.pool, &req.to_e164)
        .await?
        .ok_or(ApiError::NotFound("number"))?;
    let mut tx = db::begin_tenant(&st.pool, supplier.supplier_id).await?;
    let call_id = q::create_call(
        &mut tx,
        supplier.supplier_id,
        req.from_e164.as_deref(),
        Some(&req.to_e164),
    )
    .await?;
    if let Some(v) = req.variant.as_deref().filter(|v| v.len() <= 16) {
        q::set_call_variant(&mut tx, call_id, v).await?;
    }
    let language = match req.from_e164.as_deref() {
        Some(p) => q::caller_by_phone(&mut tx, p)
            .await?
            .and_then(|m| m.preferred_language),
        None => None,
    }
    .filter(|l| matches!(l.as_str(), "en-ZA" | "af-ZA" | "zu-ZA"))
    .unwrap_or_else(|| "en-ZA".to_string());
    tx.commit().await.map_err(ApiError::from)?;
    let business_name = supplier
        .trading_name
        .clone()
        .unwrap_or(supplier.name.clone());
    let opening = supplier.settings.get("greeting").and_then(|g| g.as_str());
    let greeting = greeting(&language, &business_name, opening);
    Ok(Json(StartCallRes {
        call_id,
        supplier_id: supplier.supplier_id,
        business_name,
        greeting,
        language,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_greeting_contains_the_disclosure() {
        for lang in ["en-ZA", "af-ZA", "zu-ZA", "xx"] {
            let g = greeting(lang, "Mzansi Traders", Some("Hello from Mzansi"));
            assert!(g.contains(disclosure(lang)), "{lang}: {g}");
            assert!(g.contains("Mzansi"), "{lang}: {g}");
        }
    }
}

// ---------- identify ----------

#[derive(Deserialize, ToSchema)]
pub struct IdentifyReq {
    pub call_id: Uuid,
    pub from_e164: Option<String>,
    pub account_code: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct IdentifyRes {
    pub found: bool,
    /// True when the phone number belongs to a contact on the account.
    pub verified: bool,
    pub customer_account_id: Option<Uuid>,
    pub contact_id: Option<Uuid>,
    pub business_name: Option<String>,
    pub contact_name: Option<String>,
    pub preferred_language: Option<String>,
    pub say: String,
}

#[utoipa::path(post, path = "/agent/v1/identify", request_body = IdentifyReq, responses((status = 200, body = IdentifyRes)))]
pub async fn identify(
    Tenant(sid): Tenant,
    State(st): State<AppState>,
    Json(req): Json<IdentifyReq>,
) -> ApiResult<IdentifyRes> {
    let mut tx = db::begin_tenant(&st.pool, sid).await?;
    let by_phone = match &req.from_e164 {
        Some(p) => q::caller_by_phone(&mut tx, p).await?,
        None => None,
    };
    let (m, verified) = match (by_phone, &req.account_code) {
        (Some(m), _) => (Some(m), true),
        (None, Some(code)) => (q::account_by_code(&mut tx, code).await?, false),
        (None, None) => (None, false),
    };
    let res = if let Some(m) = m {
        q::set_call_customer(&mut tx, req.call_id, m.customer_account_id).await?;
        let say = match (&m.contact_name, verified) {
            (Some(n), true) => format!("Hi {n}, I see you're calling for {}.", m.business_name),
            _ => format!(
                "Thanks, I have {} (account {}). This number isn't on the account, so I'll take the order for the team to check.",
                m.business_name, m.account_code
            ),
        };
        IdentifyRes {
            found: true,
            verified,
            customer_account_id: Some(m.customer_account_id),
            contact_id: m.contact_id,
            business_name: Some(m.business_name),
            contact_name: m.contact_name,
            preferred_language: m.preferred_language,
            say,
        }
    } else {
        if req.account_code.is_some() || req.from_e164.is_some() {
            let body = format!(
                "Unknown caller {} (account code given: {})",
                req.from_e164.as_deref().unwrap_or("withheld"),
                req.account_code.as_deref().unwrap_or("none")
            );
            q::create_task(&mut tx, sid, "new_lead", Some(req.call_id), None, &body).await?;
        }
        IdentifyRes {
            found: false,
            verified: false,
            customer_account_id: None,
            contact_id: None,
            business_name: None,
            contact_name: None,
            preferred_language: None,
            say: "I don't recognise this number. What is your account number or business name?"
                .into(),
        }
    };
    tx.commit().await.map_err(ApiError::from)?;
    Ok(Json(res))
}

// ---------- products/search ----------

#[derive(Deserialize, ToSchema)]
pub struct SearchReq {
    /// What the caller said, e.g. "coke two litre".
    pub query: String,
    pub customer_account_id: Option<Uuid>,
}

#[derive(Serialize, ToSchema)]
pub struct SearchHit {
    pub product_id: Uuid,
    pub sku: String,
    pub description: String,
    pub pack_size: Option<String>,
    pub confidence: f32,
}

#[derive(Serialize, ToSchema)]
pub struct SearchRes {
    /// True only when the top match is clear enough to use without asking.
    pub confident: bool,
    pub matches: Vec<SearchHit>,
    pub say: String,
}

#[utoipa::path(post, path = "/agent/v1/products/search", request_body = SearchReq, responses((status = 200, body = SearchRes)))]
pub async fn search_products(
    Tenant(sid): Tenant,
    State(st): State<AppState>,
    Json(req): Json<SearchReq>,
) -> ApiResult<SearchRes> {
    if req.query.trim().is_empty() {
        return Err(ApiError::BadRequest("Which product would you like?".into()));
    }
    let mut tx = db::begin_tenant(&st.pool, sid).await?;
    let normalized = domain::normalize_query(&req.query);
    let hits = q::search_products(
        &mut tx,
        &req.query,
        &normalized,
        domain::spoken_code(&req.query).as_deref(),
        req.customer_account_id,
        3,
    )
    .await?;
    let top = hits.first().map_or(0.0, |h| h.confidence);
    let second = hits.get(1).map_or(0.0, |h| h.confidence);
    // Confident only if the best is above the threshold and clearly ahead of the next.
    let confident = top >= MATCH_THRESHOLD && top - second >= 0.1;
    let say = match (confident, hits.as_slice()) {
        (_, []) => format!(
            "Sorry, I couldn't find \"{}\". Can you give me the product code or describe it differently?",
            req.query
        ),
        (true, [h, ..]) => format!(
            "That's {} ({}).",
            h.description,
            h.pack_size.as_deref().unwrap_or("each")
        ),
        (false, hs) => {
            let options: Vec<String> = hs.iter().map(|h| h.description.clone()).collect();
            format!("Did you mean {}?", options.join(", or "))
        }
    };
    Ok(Json(SearchRes {
        confident,
        matches: hits
            .into_iter()
            .map(|h| SearchHit {
                product_id: h.product_id,
                sku: h.sku,
                description: h.description,
                pack_size: h.pack_size,
                confidence: h.confidence,
            })
            .collect(),
        say,
    }))
}

// ---------- usual ----------

#[derive(Serialize, ToSchema)]
pub struct UsualRes {
    pub lines: Vec<UsualItem>,
    pub say: String,
}

#[derive(Serialize, ToSchema)]
pub struct UsualItem {
    pub product_id: Uuid,
    pub description: String,
    pub qty: i32,
}

#[utoipa::path(get, path = "/agent/v1/customers/{id}/usual", params(("id" = Uuid, Path)), responses((status = 200, body = UsualRes)))]
pub async fn usual_order(
    Tenant(sid): Tenant,
    State(st): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<UsualRes> {
    let mut tx = db::begin_tenant(&st.pool, sid).await?;
    let rows = q::usual_order(&mut tx, id).await?;
    let say = if rows.is_empty() {
        "I don't have a usual order for you yet.".to_string()
    } else {
        let items: Vec<String> = rows
            .iter()
            .map(|r| format!("{} {}", r.typical_qty, r.description))
            .collect();
        format!("Your usual is: {}. Same again?", items.join(", "))
    };
    Ok(Json(UsualRes {
        lines: rows
            .into_iter()
            .map(|r| UsualItem {
                product_id: r.product_id,
                description: r.description,
                qty: r.typical_qty,
            })
            .collect(),
        say,
    }))
}

// ---------- orders ----------

#[derive(Deserialize, ToSchema)]
pub struct CreateOrderReq {
    pub call_id: Option<Uuid>,
    pub customer_account_id: Option<Uuid>,
    pub contact_id: Option<Uuid>,
    /// From `identify`. Unverified orders are held for staff to check.
    pub verified: bool,
}

#[derive(Serialize, ToSchema)]
pub struct CreateOrderRes {
    pub order_id: Uuid,
}

#[utoipa::path(post, path = "/agent/v1/orders", request_body = CreateOrderReq, responses((status = 200, body = CreateOrderRes)))]
pub async fn create_order(
    Tenant(sid): Tenant,
    State(st): State<AppState>,
    Json(req): Json<CreateOrderReq>,
) -> ApiResult<CreateOrderRes> {
    let mut tx = db::begin_tenant(&st.pool, sid).await?;
    let verified = req.verified && req.customer_account_id.is_some();
    let order_id = q::create_order(
        &mut tx,
        sid,
        req.customer_account_id,
        req.contact_id,
        req.call_id,
        verified,
    )
    .await?;
    tx.commit().await.map_err(ApiError::from)?;
    Ok(Json(CreateOrderRes { order_id }))
}

#[derive(Deserialize, ToSchema)]
pub struct AddLineReq {
    pub product_id: Uuid,
    pub qty: i32,
    /// What the caller said, kept for QA.
    pub spoken_text: Option<String>,
    pub match_confidence: Option<f32>,
    /// spoken | usual | suggestion | special
    pub source: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct Substitute {
    pub product_id: Uuid,
    pub description: String,
}

#[derive(Serialize, ToSchema)]
pub struct LineRes {
    pub added: bool,
    pub line_id: Option<Uuid>,
    pub description: String,
    pub qty: i32,
    pub unit_price_excl_vat_cents: i64,
    pub line_total_excl_vat_cents: i64,
    pub in_stock: bool,
    pub substitutes: Vec<Substitute>,
    pub special_applied: Option<String>,
    pub order_total_incl_vat_cents: i64,
    pub say: String,
}

pub(crate) struct Priced {
    pub unit: i64,
    pub vat_bp: i32,
    pub special: Option<String>,
}

pub(crate) async fn price_for(
    conn: &mut PgConnection,
    order: &q::OrderHeader,
    product: &q::ProductForSale,
    qty: i32,
) -> Result<Priced, ApiError> {
    // Unverified callers only ever get the default list.
    let customer_list = match (order.verified_caller, order.customer_account_id) {
        (true, Some(acc)) => q::customer_pricing(conn, acc)
            .await?
            .and_then(|c| c.price_list_id),
        _ => None,
    };
    let list = match customer_list {
        Some(l) => l,
        None => q::default_price_list(conn)
            .await?
            .ok_or_else(|| ApiError::Internal("no default price list".into()))?,
    };
    let tiers: Vec<PriceTier> = q::price_tiers(conn, list, product.id)
        .await?
        .into_iter()
        .map(|t| PriceTier {
            min_qty: t.min_qty,
            price_excl_vat_cents: t.price_excl_vat_cents,
        })
        .collect();
    let special_row = q::active_special(conn, product.id, Utc::now()).await?;
    let special = special_row.as_ref().and_then(|s| {
        let kind = match s.discount_type.as_str() {
            "percent_off_bp" => SpecialKind::PercentOffBp,
            "amount_off_cents" => SpecialKind::AmountOffCents,
            "fixed_price_cents" => SpecialKind::FixedPriceCents,
            _ => return None,
        };
        Some(Special {
            kind,
            value: s.value,
        })
    });
    let unit = domain::unit_price_excl_vat(&tiers, qty, special)
        .map_err(|e| ApiError::Conflict(format!("Can't price {}: {e}", product.description)))?;
    let base = domain::unit_price_excl_vat(&tiers, qty, None).unwrap_or(unit);
    Ok(Priced {
        unit,
        vat_bp: if product.vat_applicable {
            DEFAULT_VAT_BP
        } else {
            0
        },
        special: if unit < base {
            special_row.and_then(|s| s.pitch_text)
        } else {
            None
        },
    })
}

/// Recalculates and stores the order's totals from its lines.
pub(crate) async fn recalc(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<domain::OrderTotals, ApiError> {
    let lines = q::order_lines(conn, order_id).await?;
    let inputs: Vec<LineInput> = lines
        .iter()
        .map(|l| LineInput {
            qty: l.qty,
            unit_price_excl_vat_cents: l.unit_price_excl_vat_cents,
            vat_rate_bp: u32::try_from(l.vat_rate_bp).unwrap_or(0),
        })
        .collect();
    let totals = domain::compute_totals(&inputs).map_err(|e| ApiError::Internal(e.to_string()))?;
    q::set_order_totals(
        conn,
        order_id,
        totals.subtotal_excl_vat_cents,
        totals.vat_cents,
        totals.total_incl_vat_cents,
    )
    .await?;
    Ok(totals)
}

async fn editable_order(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<q::OrderHeader, ApiError> {
    let order = q::order_header(conn, order_id)
        .await?
        .ok_or(ApiError::NotFound("order"))?;
    if order.status != "draft" {
        return Err(ApiError::Conflict(
            "That order has already been submitted.".into(),
        ));
    }
    Ok(order)
}

#[utoipa::path(post, path = "/agent/v1/orders/{id}/lines", params(("id" = Uuid, Path)), request_body = AddLineReq, responses((status = 200, body = LineRes)))]
pub async fn add_line(
    Tenant(sid): Tenant,
    State(st): State<AppState>,
    Path(order_id): Path<Uuid>,
    Json(req): Json<AddLineReq>,
) -> ApiResult<LineRes> {
    if req.qty < 1 || req.qty > 10_000 {
        return Err(ApiError::BadRequest("How many would you like?".into()));
    }
    let mut tx = db::begin_tenant(&st.pool, sid).await?;
    let order = editable_order(&mut tx, order_id).await?;
    let product = q::product_for_sale(&mut tx, req.product_id)
        .await?
        .filter(|p| p.active)
        .ok_or(ApiError::NotFound("product"))?;

    if product.available < i64::from(req.qty) {
        let subs: Vec<Substitute> = q::substitutes(&mut tx, product.id)
            .await?
            .into_iter()
            .filter(|s| s.available >= i64::from(req.qty))
            .map(|s| Substitute {
                product_id: s.product_id,
                description: s.description,
            })
            .collect();
        let say = match subs.first() {
            Some(s) => format!(
                "Sorry, we don't have enough {} in stock. I can offer {} instead. Would that work?",
                product.description, s.description
            ),
            None => format!(
                "Sorry, we don't have enough {} in stock right now.",
                product.description
            ),
        };
        q::record_lost_sale(
            &mut tx,
            sid,
            product.id,
            req.qty,
            order.customer_account_id,
            order_id,
        )
        .await?;
        tx.commit().await.map_err(ApiError::from)?;
        let total = order.total_cents;
        return Ok(Json(LineRes {
            added: false,
            line_id: None,
            description: product.description,
            qty: req.qty,
            unit_price_excl_vat_cents: 0,
            line_total_excl_vat_cents: 0,
            in_stock: false,
            substitutes: subs,
            special_applied: None,
            order_total_incl_vat_cents: total,
            say,
        }));
    }

    let priced = price_for(&mut tx, &order, &product, req.qty).await?;
    let line_total = priced
        .unit
        .checked_mul(i64::from(req.qty))
        .ok_or_else(|| ApiError::BadRequest("quantity too large".into()))?;
    let source = req
        .source
        .as_deref()
        .filter(|s| matches!(*s, "usual" | "suggestion" | "special"))
        .unwrap_or("spoken");
    let line_id = q::insert_line(
        &mut tx,
        &q::NewLine {
            supplier_id: sid,
            order_id,
            product_id: product.id,
            qty: req.qty,
            unit_price_excl_vat_cents: priced.unit,
            vat_rate_bp: priced.vat_bp,
            line_total_cents: line_total,
            spoken_text: req.spoken_text.as_deref(),
            match_confidence: req.match_confidence,
            source,
        },
    )
    .await?;
    q::mark_substitute_taken(&mut tx, order_id, product.id).await?;
    let totals = recalc(&mut tx, order_id).await?;
    // Learn new ways of saying products, for staff approval. Only when the match
    // wasn't already an exact known phrase.
    if let Some(spoken) = req
        .spoken_text
        .as_deref()
        .filter(|_| req.match_confidence.is_none_or(|c| c < 0.95))
    {
        q::learn_spoken_name(&mut tx, sid, product.id, spoken, "en-ZA").await?;
    }
    tx.commit().await.map_err(ApiError::from)?;
    let say = format!("Added {} {}.", req.qty, product.description);
    Ok(Json(LineRes {
        added: true,
        line_id: Some(line_id),
        description: product.description,
        qty: req.qty,
        unit_price_excl_vat_cents: priced.unit,
        line_total_excl_vat_cents: line_total,
        in_stock: true,
        substitutes: vec![],
        special_applied: priced.special,
        order_total_incl_vat_cents: totals.total_incl_vat_cents,
        say,
    }))
}

#[derive(Deserialize, ToSchema)]
pub struct UpdateLineReq {
    pub qty: i32,
}

#[utoipa::path(patch, path = "/agent/v1/orders/{id}/lines/{line_id}", params(("id" = Uuid, Path), ("line_id" = Uuid, Path)), request_body = UpdateLineReq, responses((status = 200, body = SummaryRes)))]
pub async fn update_line(
    Tenant(sid): Tenant,
    State(st): State<AppState>,
    Path((order_id, line_id)): Path<(Uuid, Uuid)>,
    Json(req): Json<UpdateLineReq>,
) -> ApiResult<SummaryRes> {
    if req.qty < 1 || req.qty > 10_000 {
        return Err(ApiError::BadRequest("How many would you like?".into()));
    }
    let mut tx = db::begin_tenant(&st.pool, sid).await?;
    let order = editable_order(&mut tx, order_id).await?;
    let line = q::order_lines(&mut tx, order_id)
        .await?
        .into_iter()
        .find(|l| l.id == line_id)
        .ok_or(ApiError::NotFound("line"))?;
    let product = q::product_for_sale(&mut tx, line.product_id)
        .await?
        .ok_or(ApiError::NotFound("product"))?;
    if product.available < i64::from(req.qty) {
        return Err(ApiError::Conflict(format!(
            "Sorry, we only have enough {} for a smaller quantity.",
            product.description
        )));
    }
    let priced = price_for(&mut tx, &order, &product, req.qty).await?;
    let total = priced
        .unit
        .checked_mul(i64::from(req.qty))
        .ok_or_else(|| ApiError::BadRequest("quantity too large".into()))?;
    q::update_line(&mut tx, line_id, req.qty, priced.unit, total).await?;
    recalc(&mut tx, order_id).await?;
    let summary = build_summary(&mut tx, order_id).await?;
    tx.commit().await.map_err(ApiError::from)?;
    Ok(Json(summary))
}

#[utoipa::path(delete, path = "/agent/v1/orders/{id}/lines/{line_id}", params(("id" = Uuid, Path), ("line_id" = Uuid, Path)), responses((status = 200, body = SummaryRes)))]
pub async fn remove_line(
    Tenant(sid): Tenant,
    State(st): State<AppState>,
    Path((order_id, line_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<SummaryRes> {
    let mut tx = db::begin_tenant(&st.pool, sid).await?;
    editable_order(&mut tx, order_id).await?;
    if q::delete_line(&mut tx, order_id, line_id).await? == 0 {
        return Err(ApiError::NotFound("line"));
    }
    recalc(&mut tx, order_id).await?;
    let summary = build_summary(&mut tx, order_id).await?;
    tx.commit().await.map_err(ApiError::from)?;
    Ok(Json(summary))
}

// ---------- summary ----------

#[derive(Serialize, ToSchema)]
pub struct SummaryLine {
    pub line_id: Uuid,
    pub sku: String,
    pub description: String,
    pub qty: i32,
    pub unit_price_excl_vat_cents: i64,
    pub line_total_excl_vat_cents: i64,
}

#[derive(Serialize, ToSchema)]
pub struct SummaryRes {
    pub order_id: Uuid,
    pub status: String,
    pub lines: Vec<SummaryLine>,
    pub subtotal_excl_vat_cents: i64,
    pub vat_cents: i64,
    pub total_incl_vat_cents: i64,
    /// e.g. "R419,73"
    pub total_display: String,
    /// Full read-back to speak, ending with the VAT-inclusive total in words.
    pub say: String,
    /// Above the supplier's large-order limit: hand off as a quote request.
    pub large_order: bool,
}

pub(crate) async fn build_summary(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<SummaryRes, ApiError> {
    let order = q::order_header(conn, order_id)
        .await?
        .ok_or(ApiError::NotFound("order"))?;
    let lines = q::order_lines(conn, order_id).await?;
    let settings = q::supplier_settings(conn)
        .await?
        .map(|s| s.settings)
        .unwrap_or_default();
    let large_order = order.total_cents > large_order_cents(&settings);
    let say = if lines.is_empty() {
        "There's nothing on the order yet.".to_string()
    } else {
        let items: Vec<String> = lines
            .iter()
            .map(|l| format!("{} {}", l.qty, l.description))
            .collect();
        format!(
            "So that's {}. The total including VAT is {}.",
            items.join(", "),
            domain::speak_rand_en(order.total_cents)
        )
    };
    Ok(SummaryRes {
        order_id,
        status: order.status,
        lines: lines
            .into_iter()
            .map(|l| SummaryLine {
                line_id: l.id,
                sku: l.sku,
                description: l.description,
                qty: l.qty,
                unit_price_excl_vat_cents: l.unit_price_excl_vat_cents,
                line_total_excl_vat_cents: l.line_total_cents,
            })
            .collect(),
        subtotal_excl_vat_cents: order.subtotal_cents,
        vat_cents: order.vat_cents,
        total_incl_vat_cents: order.total_cents,
        total_display: domain::format_rand(order.total_cents),
        say,
        large_order,
    })
}

#[utoipa::path(get, path = "/agent/v1/orders/{id}/summary", params(("id" = Uuid, Path)), responses((status = 200, body = SummaryRes)))]
pub async fn order_summary(
    Tenant(sid): Tenant,
    State(st): State<AppState>,
    Path(order_id): Path<Uuid>,
) -> ApiResult<SummaryRes> {
    let mut tx = db::begin_tenant(&st.pool, sid).await?;
    Ok(Json(build_summary(&mut tx, order_id).await?))
}

// ---------- submit ----------

#[derive(Serialize, ToSchema)]
pub struct SubmitRes {
    pub order_id: Uuid,
    /// awaiting_confirmation, or on_hold when staff must check it first.
    pub status: String,
    pub hold_reason: Option<String>,
    pub delivery_date: Option<chrono::NaiveDate>,
    pub confirmation_channel: Option<String>,
    pub total_incl_vat_cents: i64,
    pub say: String,
}

fn weekday_from_iso(n: i16) -> Option<Weekday> {
    match n {
        1 => Some(Weekday::Mon),
        2 => Some(Weekday::Tue),
        3 => Some(Weekday::Wed),
        4 => Some(Weekday::Thu),
        5 => Some(Weekday::Fri),
        6 => Some(Weekday::Sat),
        7 => Some(Weekday::Sun),
        _ => None,
    }
}

#[utoipa::path(post, path = "/agent/v1/orders/{id}/submit", params(("id" = Uuid, Path)), responses((status = 200, body = SubmitRes)))]
pub async fn submit_order(
    Tenant(sid): Tenant,
    State(st): State<AppState>,
    Path(order_id): Path<Uuid>,
) -> ApiResult<SubmitRes> {
    let mut tx = db::begin_tenant(&st.pool, sid).await?;
    let order = editable_order(&mut tx, order_id).await?;
    let totals = recalc(&mut tx, order_id).await?;
    if totals.lines.is_empty() {
        return Err(ApiError::Conflict(
            "There's nothing on the order yet.".into(),
        ));
    }
    let settings = q::supplier_settings(&mut tx)
        .await?
        .map(|s| s.settings)
        .unwrap_or_default();
    let closed: Vec<chrono::NaiveDate> = settings
        .get("closed_dates")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|d| d.as_str().and_then(|s| s.parse().ok()))
                .collect()
        })
        .unwrap_or_default();

    let customer = match order.customer_account_id {
        Some(acc) => q::customer_pricing(&mut tx, acc).await?,
        None => None,
    };
    let sast =
        FixedOffset::east_opt(2 * 3600).ok_or_else(|| ApiError::Internal("timezone".into()))?;
    let now_local = Utc::now().with_timezone(&sast).naive_local();
    let mut delivery = None;
    if let Some(route) = customer.as_ref().and_then(|c| c.route_id) {
        let days: Vec<RouteDay> = q::route_days(&mut tx, route)
            .await?
            .into_iter()
            .filter_map(|d| {
                weekday_from_iso(d.weekday).map(|w| RouteDay {
                    weekday: w,
                    cut_off: d.cut_off_time,
                })
            })
            .collect();
        delivery = domain::next_delivery_date(&days, now_local, &closed).ok();
    }

    let mut hold: Option<&str> = None;
    if !order.verified_caller {
        hold = Some("unverified");
    } else if let Some(c) = &customer {
        let pos = CreditPosition {
            payment_type: if c.payment_type == "cod" {
                PaymentType::Cod
            } else {
                PaymentType::Account
            },
            credit_limit_cents: c.credit_limit_cents,
            balance_cents: c.balance_cents,
            overdue_cents: c.overdue_cents,
        };
        if let CreditDecision::Hold { reason, .. } =
            domain::check_credit(pos, totals.total_incl_vat_cents)
        {
            hold = Some(match reason {
                CreditHoldReason::Overdue => "overdue",
                CreditHoldReason::OverLimit => "credit",
            });
        }
    }

    let status = if hold.is_some() {
        "on_hold"
    } else {
        "awaiting_confirmation"
    };
    q::set_order_status(&mut tx, order_id, status, hold, delivery).await?;
    if let Some(reason) = hold {
        q::add_hold(&mut tx, sid, order_id, reason).await?;
    }

    // How the customer will be asked to confirm. The message itself is sent by
    // a background job so a slow WhatsApp API never holds up the call.
    let reach = db::messaging::order_for_message(&mut tx, order_id).await?;
    let channel = reach.as_ref().and_then(|o| {
        if o.whatsapp_opt_in && o.contact_phone.is_some() {
            Some("whatsapp".to_string())
        } else if o.contact_email.is_some() {
            Some("email".to_string())
        } else {
            None
        }
    });
    let reference = db::messaging::order_ref(reach.as_ref().and_then(|o| o.order_number), order_id);
    let who = reach
        .as_ref()
        .and_then(|o| o.business_name.clone())
        .unwrap_or_else(|| "an unknown caller".into());
    match hold {
        None => crate::notify::queue_order_confirmation(&mut tx, sid, order_id).await?,
        Some(reason) => {
            let why = match reason {
                "unverified" => "the caller's number isn't on the account",
                "overdue" => "the account has overdue invoices",
                "credit" => "the order goes over the credit limit",
                _ => reason,
            };
            let body = format!(
                "Order {reference} from {who} ({}) is on hold because {why}. Please check it in the dashboard.",
                domain::format_rand(totals.total_incl_vat_cents)
            );
            db::messaging::create_task(
                &mut tx,
                sid,
                "order_hold",
                order.customer_account_id,
                reach.as_ref().and_then(|o| o.contact_id),
                &body,
            )
            .await?;
            crate::notify::queue_staff_alert(
                &mut tx,
                sid,
                &format!("Order {reference} on hold"),
                &body,
            )
            .await?;
        }
    }
    tx.commit().await.map_err(ApiError::from)?;

    let when = delivery.map(|d| format!(" for delivery on {}", d.format("%A %-d %B")));
    let say = match hold {
        None => format!(
            "Your order is in{}. {}",
            when.unwrap_or_default(),
            match channel.as_deref() {
                Some("whatsapp") => "I'm sending you a WhatsApp now, please tap Confirm.",
                Some(_) => "I'm emailing you the order now, please click Confirm.",
                None => "The team will confirm it with you.",
            }
        ),
        Some("unverified") => "I've taken your order. Because this number isn't on the account, the team will call to confirm it.".to_string(),
        Some(_) => "I've taken your order. Our accounts team needs to check it before it goes out, and they'll be in touch.".to_string(),
    };
    Ok(Json(SubmitRes {
        order_id,
        status: status.into(),
        hold_reason: hold.map(str::to_string),
        delivery_date: delivery,
        confirmation_channel: channel,
        total_incl_vat_cents: totals.total_incl_vat_cents,
        say,
    }))
}

// ---------- call logging ----------

#[derive(Deserialize, ToSchema)]
pub struct TurnReq {
    /// caller | agent | tool
    pub speaker: String,
    pub text: Option<String>,
    pub language: Option<String>,
    pub started_ms: Option<i32>,
    /// Caller stopped speaking -> agent audio started, in ms.
    pub latency_ms: Option<i32>,
    pub tool_name: Option<String>,
    pub tool_payload: Option<serde_json::Value>,
}

#[derive(Serialize, ToSchema)]
pub struct OkRes {
    pub ok: bool,
}

#[utoipa::path(post, path = "/agent/v1/calls/{id}/turns", params(("id" = Uuid, Path)), request_body = TurnReq, responses((status = 200, body = OkRes)))]
pub async fn log_turn(
    Tenant(sid): Tenant,
    State(st): State<AppState>,
    Path(call_id): Path<Uuid>,
    Json(req): Json<TurnReq>,
) -> ApiResult<OkRes> {
    if !matches!(req.speaker.as_str(), "caller" | "agent" | "tool") {
        return Err(ApiError::BadRequest(
            "speaker must be caller, agent or tool".into(),
        ));
    }
    let mut tx = db::begin_tenant(&st.pool, sid).await?;
    q::log_turn(
        &mut tx,
        &q::NewTurn {
            supplier_id: sid,
            call_id,
            speaker: &req.speaker,
            text: req.text.as_deref(),
            language: req.language.as_deref(),
            started_ms: req.started_ms,
            latency_ms: req.latency_ms,
            tool_name: req.tool_name.as_deref(),
            tool_payload: req.tool_payload,
        },
    )
    .await?;
    tx.commit().await.map_err(ApiError::from)?;
    Ok(Json(OkRes { ok: true }))
}

#[derive(Deserialize, ToSchema)]
pub struct EndCallReq {
    /// order | enquiry | message | transfer | abandoned
    pub outcome: String,
    pub summary: Option<String>,
    pub language: Option<String>,
}

#[utoipa::path(post, path = "/agent/v1/calls/{id}/end", params(("id" = Uuid, Path)), request_body = EndCallReq, responses((status = 200, body = OkRes)))]
pub async fn end_call(
    Tenant(sid): Tenant,
    State(st): State<AppState>,
    Path(call_id): Path<Uuid>,
    Json(req): Json<EndCallReq>,
) -> ApiResult<OkRes> {
    if !matches!(
        req.outcome.as_str(),
        "order" | "enquiry" | "message" | "transfer" | "abandoned"
    ) {
        return Err(ApiError::BadRequest("unknown outcome".into()));
    }
    let mut tx = db::begin_tenant(&st.pool, sid).await?;
    if q::end_call(
        &mut tx,
        call_id,
        &req.outcome,
        req.summary.as_deref(),
        req.language.as_deref(),
    )
    .await?
        == 0
    {
        return Err(ApiError::NotFound("call"));
    }
    crate::qa_review::queue_review(&mut tx, sid, call_id).await?;
    tx.commit().await.map_err(ApiError::from)?;
    Ok(Json(OkRes { ok: true }))
}

// ---------- phase 3: sales brain ----------

const MAX_SUGGESTIONS: usize = 2;
/// Orders above this (incl. VAT) go to a person as a quote request, unless the
/// supplier sets `large_order_cents`.
const DEFAULT_LARGE_ORDER_CENTS: i64 = 5_000_000;

fn sast_now() -> Result<chrono::NaiveDateTime, ApiError> {
    let sast =
        FixedOffset::east_opt(2 * 3600).ok_or_else(|| ApiError::Internal("timezone".into()))?;
    Ok(Utc::now().with_timezone(&sast).naive_local())
}

fn closed_dates(settings: &serde_json::Value) -> Vec<chrono::NaiveDate> {
    settings
        .get("closed_dates")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|d| d.as_str().and_then(|s| s.parse().ok()))
                .collect()
        })
        .unwrap_or_default()
}

fn parse_window(v: Option<&serde_json::Value>) -> Option<(chrono::NaiveTime, chrono::NaiveTime)> {
    let arr = v?.as_array()?;
    let parse = |i: usize| {
        arr.get(i)
            .and_then(|x| x.as_str())
            .and_then(|s| chrono::NaiveTime::parse_from_str(s, "%H:%M").ok())
    };
    Some((parse(0)?, parse(1)?))
}

/// Reads `settings.hours` ("HH:MM" strings) into domain business hours.
pub fn business_hours(settings: &serde_json::Value) -> domain::BusinessHours {
    let h = settings.get("hours");
    domain::BusinessHours {
        mon_fri: parse_window(h.and_then(|h| h.get("mon_fri"))),
        sat: parse_window(h.and_then(|h| h.get("sat"))),
        sun: parse_window(h.and_then(|h| h.get("sun"))),
    }
}

fn large_order_cents(settings: &serde_json::Value) -> i64 {
    settings
        .get("large_order_cents")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(DEFAULT_LARGE_ORDER_CENTS)
}

#[derive(Serialize, ToSchema)]
pub struct Suggestion {
    pub product_id: Uuid,
    pub description: String,
    /// usual | frequently_bought_with | special
    pub kind: String,
}

#[derive(Serialize, ToSchema)]
pub struct SuggestionsRes {
    pub suggestions: Vec<Suggestion>,
    pub say: String,
}

/// At most two suggestions, from different sources where possible.
#[utoipa::path(get, path = "/agent/v1/orders/{id}/suggestions", params(("id" = Uuid, Path)), responses((status = 200, body = SuggestionsRes)))]
pub async fn suggestions(
    Tenant(sid): Tenant,
    State(st): State<AppState>,
    Path(order_id): Path<Uuid>,
) -> ApiResult<SuggestionsRes> {
    let mut tx = db::begin_tenant(&st.pool, sid).await?;
    let order = q::order_header(&mut tx, order_id)
        .await?
        .ok_or(ApiError::NotFound("order"))?;
    let rows =
        q::suggestion_candidates(&mut tx, order_id, order.customer_account_id, Utc::now()).await?;
    let mut picked: Vec<q::SuggestionRow> = Vec::new();
    for r in &rows {
        if picked.len() == MAX_SUGGESTIONS {
            break;
        }
        if !picked.iter().any(|p| p.kind == r.kind) {
            picked.push(r.clone());
        }
    }
    for r in rows {
        if picked.len() == MAX_SUGGESTIONS {
            break;
        }
        if !picked.iter().any(|p| p.product_id == r.product_id) {
            picked.push(r);
        }
    }
    let phrases: Vec<String> = picked
        .iter()
        .map(|p| match p.kind.as_str() {
            "usual" => format!("you usually take {}", p.description),
            "special" => p
                .pitch
                .clone()
                .unwrap_or_else(|| format!("{} is on special", p.description)),
            _ => format!("customers often add {}", p.description),
        })
        .collect();
    let say = if phrases.is_empty() {
        String::new()
    } else {
        format!(
            "Before I read it back: {}. Would you like to add any of those?",
            phrases.join(", and ")
        )
    };
    Ok(Json(SuggestionsRes {
        suggestions: picked
            .into_iter()
            .map(|p| Suggestion {
                product_id: p.product_id,
                description: p.description,
                kind: p.kind,
            })
            .collect(),
        say,
    }))
}

#[derive(Serialize, ToSchema)]
pub struct CreditRes {
    /// approved | hold
    pub decision: String,
    pub hold_reason: Option<String>,
    pub say: String,
}

/// Credit check for the order as it stands. Never reveals balances to the caller.
#[utoipa::path(get, path = "/agent/v1/orders/{id}/credit", params(("id" = Uuid, Path)), responses((status = 200, body = CreditRes)))]
pub async fn credit(
    Tenant(sid): Tenant,
    State(st): State<AppState>,
    Path(order_id): Path<Uuid>,
) -> ApiResult<CreditRes> {
    let mut tx = db::begin_tenant(&st.pool, sid).await?;
    let order = q::order_header(&mut tx, order_id)
        .await?
        .ok_or(ApiError::NotFound("order"))?;
    let customer = match order.customer_account_id {
        Some(a) => q::customer_pricing(&mut tx, a).await?,
        None => None,
    };
    let Some(c) = customer else {
        return Ok(Json(CreditRes {
            decision: "hold".into(),
            hold_reason: Some("unverified".into()),
            say: "The team will check the account before this goes out.".into(),
        }));
    };
    let pos = CreditPosition {
        payment_type: if c.payment_type == "cod" {
            PaymentType::Cod
        } else {
            PaymentType::Account
        },
        credit_limit_cents: c.credit_limit_cents,
        balance_cents: c.balance_cents,
        overdue_cents: c.overdue_cents,
    };
    Ok(Json(match domain::check_credit(pos, order.total_cents) {
        CreditDecision::Approved => CreditRes { decision: "approved".into(), hold_reason: None, say: String::new() },
        CreditDecision::Hold { reason, .. } => CreditRes {
            decision: "hold".into(),
            hold_reason: Some(match reason {
                CreditHoldReason::Overdue => "overdue".into(),
                CreditHoldReason::OverLimit => "credit".into(),
            }),
            say: "I'll take the order, but our accounts team needs to check the account before it goes out. They'll contact you.".into(),
        },
    }))
}

#[derive(Serialize, ToSchema)]
pub struct DeliveryRes {
    pub delivery_date: Option<chrono::NaiveDate>,
    pub collection_available: bool,
    pub say: String,
}

#[utoipa::path(get, path = "/agent/v1/orders/{id}/delivery", params(("id" = Uuid, Path)), responses((status = 200, body = DeliveryRes)))]
pub async fn delivery(
    Tenant(sid): Tenant,
    State(st): State<AppState>,
    Path(order_id): Path<Uuid>,
) -> ApiResult<DeliveryRes> {
    let mut tx = db::begin_tenant(&st.pool, sid).await?;
    let order = q::order_header(&mut tx, order_id)
        .await?
        .ok_or(ApiError::NotFound("order"))?;
    let settings = q::supplier_settings(&mut tx)
        .await?
        .map(|s| s.settings)
        .unwrap_or_default();
    let route = match order.customer_account_id {
        Some(a) => q::customer_pricing(&mut tx, a)
            .await?
            .and_then(|c| c.route_id),
        None => None,
    };
    let mut date = None;
    if let Some(r) = route {
        let days: Vec<RouteDay> = q::route_days(&mut tx, r)
            .await?
            .into_iter()
            .filter_map(|d| {
                weekday_from_iso(d.weekday).map(|w| RouteDay {
                    weekday: w,
                    cut_off: d.cut_off_time,
                })
            })
            .collect();
        date = domain::next_delivery_date(&days, sast_now()?, &closed_dates(&settings)).ok();
    }
    let say = match date {
        Some(d) => format!(
            "We can deliver on {}, or you can collect.",
            d.format("%A %-d %B")
        ),
        None => "You can collect from the warehouse, or the team will arrange delivery.".into(),
    };
    Ok(Json(DeliveryRes {
        delivery_date: date,
        collection_available: true,
        say,
    }))
}

#[derive(Serialize, ToSchema)]
pub struct RecentOrderItem {
    pub order_id: Uuid,
    pub status: String,
    pub delivery_date: Option<chrono::NaiveDate>,
    pub total_incl_vat_cents: i64,
}

#[derive(Serialize, ToSchema)]
pub struct RecentOrdersRes {
    pub orders: Vec<RecentOrderItem>,
    pub say: String,
}

fn status_words(s: &str) -> &'static str {
    match s {
        "awaiting_confirmation" => "waiting for your WhatsApp confirmation",
        "confirmed" | "sent_to_accounting" => "confirmed and being prepared",
        "on_hold" => "with our team to check",
        "picked" => "packed and ready to go",
        "dispatched" => "out for delivery or delivered",
        "cancelled" => "cancelled",
        _ => "being processed",
    }
}

/// "Where's my order?"
#[utoipa::path(get, path = "/agent/v1/customers/{id}/orders/recent", params(("id" = Uuid, Path)), responses((status = 200, body = RecentOrdersRes)))]
pub async fn recent_orders(
    Tenant(sid): Tenant,
    State(st): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<RecentOrdersRes> {
    let mut tx = db::begin_tenant(&st.pool, sid).await?;
    let rows = q::recent_orders(&mut tx, id).await?;
    let say = match rows.first() {
        None => "I can't see any recent orders on your account.".into(),
        Some(o) => {
            let when = o
                .delivery_date
                .map(|d| format!(", for delivery on {}", d.format("%A %-d %B")))
                .unwrap_or_default();
            format!(
                "Your last order, from {}, is {}{}.",
                o.created_at.format("%-d %B"),
                status_words(&o.status),
                when
            )
        }
    };
    Ok(Json(RecentOrdersRes {
        orders: rows
            .into_iter()
            .map(|o| RecentOrderItem {
                order_id: o.id,
                status: o.status,
                delivery_date: o.delivery_date,
                total_incl_vat_cents: o.total_cents,
            })
            .collect(),
        say,
    }))
}

#[derive(Deserialize, ToSchema)]
pub struct AvailabilityReq {
    pub customer_account_id: Option<Uuid>,
    /// From `identify`: unverified callers hear default-list prices.
    pub verified: bool,
    pub qty: Option<i32>,
}

#[derive(Serialize, ToSchema)]
pub struct AvailabilityRes {
    pub description: String,
    pub in_stock: bool,
    pub unit_price_incl_vat_cents: i64,
    pub say: String,
}

/// Price for this customer and in stock yes/no. Never exact stock numbers.
#[utoipa::path(post, path = "/agent/v1/products/{id}/availability", params(("id" = Uuid, Path)), request_body = AvailabilityReq, responses((status = 200, body = AvailabilityRes)))]
pub async fn availability(
    Tenant(sid): Tenant,
    State(st): State<AppState>,
    Path(product_id): Path<Uuid>,
    Json(req): Json<AvailabilityReq>,
) -> ApiResult<AvailabilityRes> {
    let qty = req.qty.unwrap_or(1).max(1);
    let mut tx = db::begin_tenant(&st.pool, sid).await?;
    let product = q::product_for_sale(&mut tx, product_id)
        .await?
        .filter(|p| p.active)
        .ok_or(ApiError::NotFound("product"))?;
    let pseudo = q::OrderHeader {
        id: Uuid::nil(),
        customer_account_id: req.customer_account_id,
        call_id: None,
        status: "draft".into(),
        verified_caller: req.verified,
        delivery_date: None,
        subtotal_cents: 0,
        vat_cents: 0,
        total_cents: 0,
    };
    let priced = price_for(&mut tx, &pseudo, &product, qty).await?;
    let incl =
        priced.unit + domain::vat_on_excl(priced.unit, u32::try_from(priced.vat_bp).unwrap_or(0));
    let in_stock = product.available >= i64::from(qty);
    let say = format!(
        "{} is {} each including VAT{}{}",
        product.description,
        domain::speak_rand_en(incl),
        if in_stock {
            ", and we have it in stock."
        } else {
            ", but it's out of stock right now."
        },
        priced.special.map(|s| format!(" {s}.")).unwrap_or_default()
    );
    Ok(Json(AvailabilityRes {
        description: product.description,
        in_stock,
        unit_price_incl_vat_cents: incl,
        say,
    }))
}

#[derive(Deserialize, ToSchema)]
pub struct HandoffReq {
    /// asked_for_person | misunderstood | price_dispute | discount_request | large_order | complaint | return | other
    pub reason: String,
    /// What the caller wants, in a sentence, for the team.
    pub details: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct HandoffRes {
    /// transfer | callback
    pub action: String,
    pub transfer_number: Option<String>,
    pub task_id: Option<Uuid>,
    pub say: String,
}

/// Hands the caller to a person: transfer during business hours, otherwise a
/// callback task. Quotes and complaints always become tasks too.
#[utoipa::path(post, path = "/agent/v1/calls/{id}/handoff", params(("id" = Uuid, Path)), request_body = HandoffReq, responses((status = 200, body = HandoffRes)))]
pub async fn handoff(
    Tenant(sid): Tenant,
    State(st): State<AppState>,
    Path(call_id): Path<Uuid>,
    Json(req): Json<HandoffReq>,
) -> ApiResult<HandoffRes> {
    let kind = match req.reason.as_str() {
        "large_order" => "quote_request",
        "complaint" | "return" => "credit_request",
        "asked_for_person" | "misunderstood" | "price_dispute" | "discount_request" | "other" => {
            "callback"
        }
        _ => return Err(ApiError::BadRequest("unknown hand-off reason".into())),
    };
    let mut tx = db::begin_tenant(&st.pool, sid).await?;
    let account = q::call_customer(&mut tx, call_id)
        .await?
        .ok_or(ApiError::NotFound("call"))?;
    let settings = q::supplier_settings(&mut tx)
        .await?
        .map(|s| s.settings)
        .unwrap_or_default();
    let open = business_hours(&settings).is_open(sast_now()?, &closed_dates(&settings));
    let transfer = settings
        .get("transfer_number")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let body = format!(
        "{}: {}",
        req.reason.replace('_', " "),
        req.details.as_deref().unwrap_or("no details")
    );
    // Always leave a task, so nothing depends on the transfer being answered.
    let task_id =
        q::create_handoff_task(&mut tx, sid, kind, call_id, account, &req.reason, &body).await?;
    crate::notify::queue_staff_alert(
        &mut tx,
        sid,
        &format!("Caller needs a person ({})", req.reason),
        &body,
    )
    .await?;
    tx.commit().await.map_err(ApiError::from)?;

    let (action, transfer_number, say) = match (open, transfer) {
        (true, Some(n)) => ("transfer", Some(n), "Let me put you through to someone in the team now. Please hold.".to_string()),
        _ => ("callback", None, "Our team isn't available right now. I've left them a message and someone will call you back as soon as possible.".to_string()),
    };
    Ok(Json(HandoffRes {
        action: action.into(),
        transfer_number,
        task_id: Some(task_id),
        say,
    }))
}
