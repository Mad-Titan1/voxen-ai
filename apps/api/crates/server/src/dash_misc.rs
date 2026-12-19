//! Dashboard: calls, customers, products, settings, team and reports.

use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use chrono::{DateTime, Datelike, NaiveDate, NaiveTime, Utc};
use db::dash::{self as d, CallRow, ContactRow, CustomerDetail, CustomerRow, OrderRow, TurnRow};
use db::dash2::{
    self as d2, DayRow, NamedRow, PriceRow, ProductRow, ReportTotals, RouteDayRow, SpecialRow,
    SpokenNameRow, StockRow, SubstituteRow, SupplierRow, TeamMember, TopProduct,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::AppState;
use crate::agent::{ApiError, ApiResult};
use crate::auth::Staff;
use crate::dash_orders::tenant;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/calls", get(list_calls))
        .route("/api/v1/calls/{id}", get(call_detail))
        .route("/api/v1/calls/{id}/recording", get(call_recording))
        .route(
            "/api/v1/customers",
            get(list_customers).post(create_customer),
        )
        .route(
            "/api/v1/customers/{id}",
            get(customer_detail).patch(update_customer),
        )
        .route("/api/v1/customers/{id}/contacts", post(add_contact))
        .route(
            "/api/v1/contacts/{id}",
            put(update_contact).delete(delete_contact),
        )
        .route("/api/v1/products", get(list_products).post(create_product))
        .route(
            "/api/v1/products/{id}",
            get(product_detail).patch(update_product),
        )
        .route("/api/v1/products/{id}/prices", put(set_price))
        .route("/api/v1/products/{id}/prices/delete", post(delete_price))
        .route("/api/v1/products/{id}/stock", put(set_stock))
        .route("/api/v1/products/{id}/spoken-names", post(add_spoken_name))
        .route("/api/v1/products/{id}/substitutes", post(add_substitute))
        .route("/api/v1/spoken-names", get(pending_spoken_names))
        .route(
            "/api/v1/spoken-names/{id}",
            patch(approve_spoken_name).delete(delete_spoken_name),
        )
        .route("/api/v1/substitutes/{id}", delete(delete_substitute))
        .route("/api/v1/settings", get(get_settings).patch(update_settings))
        .route("/api/v1/routes", post(create_route))
        .route(
            "/api/v1/routes/{id}",
            put(update_route).delete(delete_route),
        )
        .route("/api/v1/specials", post(create_special))
        .route("/api/v1/specials/{id}", delete(delete_special))
        .route("/api/v1/team", post(invite_member))
        .route(
            "/api/v1/team/{user_id}",
            patch(change_role).delete(remove_member),
        )
        .route("/api/v1/test-call", post(test_call))
        .route("/api/v1/reports", get(report))
        .route("/api/v1/reports/monthly.csv", get(monthly_csv))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Paging {
    pub q: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

fn page(limit: Option<i64>, offset: Option<i64>) -> (i64, i64) {
    (
        limit.unwrap_or(50).clamp(1, 200),
        offset.unwrap_or(0).max(0),
    )
}

fn q_of(q: Option<&String>) -> Option<&str> {
    q.map(String::as_str).filter(|s| !s.trim().is_empty())
}

fn bad_db(e: sqlx::Error) -> ApiError {
    if let sqlx::Error::Database(db) = &e {
        match db.kind() {
            sqlx::error::ErrorKind::UniqueViolation => {
                return ApiError::Conflict("That already exists.".into());
            }
            sqlx::error::ErrorKind::ForeignKeyViolation => {
                return ApiError::BadRequest("Something it points to doesn't exist.".into());
            }
            sqlx::error::ErrorKind::CheckViolation => {
                return ApiError::BadRequest("That value isn't allowed.".into());
            }
            _ => {}
        }
    }
    ApiError::from(e)
}

// ---------- calls ----------

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CallQuery {
    pub outcome: Option<String>,
    /// Only calls the QA review flagged.
    pub flagged: Option<bool>,
    pub q: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Serialize, ToSchema)]
pub struct CallList {
    pub calls: Vec<CallRow>,
    pub total: i64,
}

/// Calls, newest first.
#[utoipa::path(get, path = "/api/v1/calls", params(CallQuery), responses((status = 200, body = CallList)), tag = "dashboard")]
pub async fn list_calls(
    State(st): State<AppState>,
    staff: Staff,
    Query(p): Query<CallQuery>,
) -> ApiResult<CallList> {
    let (limit, offset) = page(p.limit, p.offset);
    let mut tx = tenant(&st, &staff).await?;
    let outcome = p
        .outcome
        .as_deref()
        .filter(|s| !s.is_empty() && *s != "all");
    let (calls, total) = d::list_calls(
        &mut tx,
        outcome,
        q_of(p.q.as_ref()),
        p.flagged.unwrap_or(false),
        limit,
        offset,
    )
    .await?;
    Ok(Json(CallList { calls, total }))
}

#[derive(Serialize, ToSchema)]
pub struct CallDetail {
    pub call: CallRow,
    pub turns: Vec<TurnRow>,
    /// A recording can be played from `/api/v1/calls/{id}/recording`.
    pub has_recording: bool,
}

/// One call: summary, transcript (English with the original language) and linked order.
#[utoipa::path(get, path = "/api/v1/calls/{id}", params(("id" = Uuid, Path)), responses((status = 200, body = CallDetail)), tag = "dashboard")]
pub async fn call_detail(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
) -> ApiResult<CallDetail> {
    let mut tx = tenant(&st, &staff).await?;
    let call = d::call_row(&mut tx, id)
        .await?
        .ok_or(ApiError::NotFound("call"))?;
    let turns = d::call_turns(&mut tx, id).await?;
    let has_recording = d::call_recording(&mut tx, id).await?.is_some();
    Ok(Json(CallDetail {
        call,
        turns,
        has_recording,
    }))
}

/// The call recording (audio). Local files in development; cloud storage links in production.
#[utoipa::path(get, path = "/api/v1/calls/{id}/recording", params(("id" = Uuid, Path)), responses((status = 200, content_type = "audio/ogg"), (status = 404)), tag = "dashboard")]
pub async fn call_recording(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
) -> Result<Response, ApiError> {
    let mut tx = tenant(&st, &staff).await?;
    let url = d::call_recording(&mut tx, id)
        .await?
        .ok_or(ApiError::NotFound("recording"))?;
    if url.starts_with("https://") {
        return Ok(Redirect::temporary(&url).into_response());
    }
    let name = url.strip_prefix("file:").unwrap_or(&url);
    if name.contains('/') || name.contains("..") || name.contains('\\') {
        return Err(ApiError::NotFound("recording"));
    }
    let dir = std::env::var("RECORDINGS_DIR").unwrap_or_else(|_| ".recordings".into());
    let bytes = tokio::fs::read(std::path::Path::new(&dir).join(name))
        .await
        .map_err(|_| ApiError::NotFound("recording"))?;
    let mime = match name.rsplit('.').next() {
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("m4a") => "audio/mp4",
        _ => "audio/ogg",
    };
    Ok(([(header::CONTENT_TYPE, mime)], bytes).into_response())
}

// ---------- customers ----------

#[derive(Serialize, ToSchema)]
pub struct CustomerList {
    pub customers: Vec<CustomerRow>,
    pub total: i64,
}

/// Customer accounts, A to Z. Searches name, account code, contact names and phones.
#[utoipa::path(get, path = "/api/v1/customers", params(Paging), responses((status = 200, body = CustomerList)), tag = "dashboard")]
pub async fn list_customers(
    State(st): State<AppState>,
    staff: Staff,
    Query(p): Query<Paging>,
) -> ApiResult<CustomerList> {
    let (limit, offset) = page(p.limit, p.offset);
    let mut tx = tenant(&st, &staff).await?;
    let (customers, total) = d::list_customers(&mut tx, q_of(p.q.as_ref()), limit, offset).await?;
    Ok(Json(CustomerList { customers, total }))
}

#[derive(Serialize, ToSchema)]
pub struct UsualLine {
    pub product_id: Uuid,
    pub description: String,
    pub qty: i32,
}

#[derive(Serialize, ToSchema)]
pub struct CustomerFull {
    pub customer: CustomerDetail,
    pub contacts: Vec<ContactRow>,
    pub usual: Vec<UsualLine>,
    pub orders: Vec<OrderRow>,
    pub calls: Vec<CallRow>,
}

/// Account details, contacts, usual order, and order and call history.
#[utoipa::path(get, path = "/api/v1/customers/{id}", params(("id" = Uuid, Path)), responses((status = 200, body = CustomerFull)), tag = "dashboard")]
pub async fn customer_detail(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
) -> ApiResult<CustomerFull> {
    let mut tx = tenant(&st, &staff).await?;
    let customer = d::customer(&mut tx, id)
        .await?
        .ok_or(ApiError::NotFound("customer"))?;
    let contacts = d::contacts(&mut tx, id).await?;
    let usual = db::agent::usual_order(&mut tx, id)
        .await?
        .into_iter()
        .map(|u| UsualLine {
            product_id: u.product_id,
            description: u.description,
            qty: u.typical_qty,
        })
        .collect();
    let orders = d::customer_orders(&mut tx, id, 20).await?;
    let calls = d::customer_calls(&mut tx, id, 20).await?;
    Ok(Json(CustomerFull {
        customer,
        contacts,
        usual,
        orders,
        calls,
    }))
}

#[derive(Deserialize, ToSchema)]
pub struct NewCustomerReq {
    pub account_code: String,
    pub business_name: String,
    /// account (default) or cod
    pub payment_type: Option<String>,
}

/// Adds a customer account (on the default price list).
#[utoipa::path(post, path = "/api/v1/customers", request_body = NewCustomerReq, responses((status = 200, body = CustomerFull)), tag = "dashboard")]
pub async fn create_customer(
    State(st): State<AppState>,
    staff: Staff,
    Json(req): Json<NewCustomerReq>,
) -> ApiResult<CustomerFull> {
    staff.require(&["sales", "accounts"])?;
    if req.account_code.trim().is_empty() || req.business_name.trim().is_empty() {
        return Err(ApiError::BadRequest(
            "Account code and business name are needed.".into(),
        ));
    }
    let pt = req.payment_type.as_deref().unwrap_or("account");
    let mut tx = tenant(&st, &staff).await?;
    let id = d::create_customer(
        &mut tx,
        staff.supplier_id,
        &req.account_code,
        &req.business_name,
        pt,
    )
    .await
    .map_err(bad_db)?;
    d::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "customer.create",
        "customer",
        Some(id),
    )
    .await?;
    tx.commit().await?;
    customer_detail(State(st), staff, Path(id)).await
}

#[derive(Deserialize, ToSchema)]
pub struct CustomerPatchReq {
    pub business_name: Option<String>,
    pub vat_number: Option<String>,
    pub billing_address: Option<String>,
    pub delivery_address: Option<String>,
    pub route_id: Option<Uuid>,
    pub price_list_id: Option<Uuid>,
    pub credit_limit_cents: Option<i64>,
    pub terms: Option<String>,
    /// account | cod
    pub payment_type: Option<String>,
    /// active | on_hold | closed
    pub status: Option<String>,
}

/// Changes account details. Credit limits and payment terms need the accounts or owner role.
#[utoipa::path(patch, path = "/api/v1/customers/{id}", params(("id" = Uuid, Path)), request_body = CustomerPatchReq, responses((status = 200, body = CustomerFull)), tag = "dashboard")]
pub async fn update_customer(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
    Json(r): Json<CustomerPatchReq>,
) -> ApiResult<CustomerFull> {
    staff.require(&["sales", "accounts"])?;
    if r.credit_limit_cents.is_some()
        || r.payment_type.is_some()
        || r.status.is_some()
        || r.price_list_id.is_some()
    {
        staff.require(&["accounts"])?;
    }
    if r.credit_limit_cents.is_some_and(|c| c < 0) {
        return Err(ApiError::BadRequest(
            "Credit limit can't be negative.".into(),
        ));
    }
    let mut tx = tenant(&st, &staff).await?;
    let patch = d::CustomerPatch {
        business_name: r.business_name.as_deref(),
        vat_number: r.vat_number.as_deref(),
        billing_address: r.billing_address.as_deref(),
        delivery_address: r.delivery_address.as_deref(),
        route_id: r.route_id,
        price_list_id: r.price_list_id,
        credit_limit_cents: r.credit_limit_cents,
        terms: r.terms.as_deref(),
        payment_type: r.payment_type.as_deref(),
        status: r.status.as_deref(),
    };
    if !d::update_customer(&mut tx, id, &patch)
        .await
        .map_err(bad_db)?
    {
        return Err(ApiError::NotFound("customer"));
    }
    d::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "customer.update",
        "customer",
        Some(id),
    )
    .await?;
    tx.commit().await?;
    customer_detail(State(st), staff, Path(id)).await
}

#[derive(Deserialize, ToSchema)]
pub struct ContactReq {
    pub name: String,
    /// Any South African format, e.g. 082 123 4567.
    pub phone: Option<String>,
    pub email: Option<String>,
    #[serde(default)]
    pub whatsapp_opt_in: bool,
    #[serde(default = "yes")]
    pub can_order: bool,
    #[serde(default)]
    pub can_hear_balance: bool,
    /// en-ZA | af-ZA | zu-ZA
    pub preferred_language: Option<String>,
}

const fn yes() -> bool {
    true
}

struct CleanContact {
    phone: Option<String>,
    email: Option<String>,
    language: String,
}

fn clean_contact(r: &ContactReq) -> Result<CleanContact, ApiError> {
    if r.name.trim().is_empty() {
        return Err(ApiError::BadRequest("A contact needs a name.".into()));
    }
    let phone = match r.phone.as_deref().filter(|p| !p.trim().is_empty()) {
        Some(p) => Some(domain::normalize_phone(p).ok_or_else(|| {
            ApiError::BadRequest(format!("\"{p}\" doesn't look like a phone number."))
        })?),
        None => None,
    };
    let email = r
        .email
        .as_deref()
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .map(str::to_lowercase);
    if email
        .as_deref()
        .is_some_and(|e| !e.contains('@') || e.contains(' '))
    {
        return Err(ApiError::BadRequest(
            "That email address doesn't look right.".into(),
        ));
    }
    let language = r
        .preferred_language
        .clone()
        .unwrap_or_else(|| "en-ZA".into());
    if !matches!(language.as_str(), "en-ZA" | "af-ZA" | "zu-ZA") {
        return Err(ApiError::BadRequest(
            "Language must be en-ZA, af-ZA or zu-ZA.".into(),
        ));
    }
    if r.whatsapp_opt_in && phone.is_none() {
        return Err(ApiError::BadRequest(
            "WhatsApp needs a phone number.".into(),
        ));
    }
    Ok(CleanContact {
        phone,
        email,
        language,
    })
}

/// Adds a person who may call in for this account.
#[utoipa::path(post, path = "/api/v1/customers/{id}/contacts", params(("id" = Uuid, Path)), request_body = ContactReq, responses((status = 200, body = CustomerFull)), tag = "dashboard")]
pub async fn add_contact(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
    Json(r): Json<ContactReq>,
) -> ApiResult<CustomerFull> {
    staff.require(&["sales", "accounts"])?;
    let c = clean_contact(&r)?;
    let mut tx = tenant(&st, &staff).await?;
    let input = d::ContactInput {
        name: r.name.trim(),
        phone_e164: c.phone.as_deref(),
        email: c.email.as_deref(),
        whatsapp_opt_in: r.whatsapp_opt_in,
        can_order: r.can_order,
        can_hear_balance: r.can_hear_balance,
        preferred_language: &c.language,
    };
    let cid = d::add_contact(&mut tx, staff.supplier_id, id, &input)
        .await
        .map_err(bad_db)?;
    d::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "contact.create",
        "contact",
        Some(cid),
    )
    .await?;
    tx.commit().await?;
    customer_detail(State(st), staff, Path(id)).await
}

/// Changes a contact.
#[utoipa::path(put, path = "/api/v1/contacts/{id}", params(("id" = Uuid, Path)), request_body = ContactReq, responses((status = 200)), tag = "dashboard")]
pub async fn update_contact(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
    Json(r): Json<ContactReq>,
) -> Result<(), ApiError> {
    staff.require(&["sales", "accounts"])?;
    let c = clean_contact(&r)?;
    let mut tx = tenant(&st, &staff).await?;
    let input = d::ContactInput {
        name: r.name.trim(),
        phone_e164: c.phone.as_deref(),
        email: c.email.as_deref(),
        whatsapp_opt_in: r.whatsapp_opt_in,
        can_order: r.can_order,
        can_hear_balance: r.can_hear_balance,
        preferred_language: &c.language,
    };
    if !d::update_contact(&mut tx, id, &input)
        .await
        .map_err(bad_db)?
    {
        return Err(ApiError::NotFound("contact"));
    }
    d::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "contact.update",
        "contact",
        Some(id),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Removes a contact (their past orders and calls stay).
#[utoipa::path(delete, path = "/api/v1/contacts/{id}", params(("id" = Uuid, Path)), responses((status = 200)), tag = "dashboard")]
pub async fn delete_contact(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
) -> Result<(), ApiError> {
    staff.require(&["sales", "accounts"])?;
    let mut tx = tenant(&st, &staff).await?;
    if !d::delete_contact(&mut tx, id).await? {
        return Err(ApiError::NotFound("contact"));
    }
    d::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "contact.delete",
        "contact",
        Some(id),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

// ---------- products ----------

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ProductQuery {
    pub q: Option<String>,
    /// Include products that are switched off.
    pub all: Option<bool>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Serialize, ToSchema)]
pub struct ProductList {
    pub products: Vec<ProductRow>,
    pub total: i64,
}

/// The catalogue with stock and default price. Searches code, name, brand and spoken names.
#[utoipa::path(get, path = "/api/v1/products", params(ProductQuery), responses((status = 200, body = ProductList)), tag = "dashboard")]
pub async fn list_products(
    State(st): State<AppState>,
    staff: Staff,
    Query(p): Query<ProductQuery>,
) -> ApiResult<ProductList> {
    let (limit, offset) = page(p.limit, p.offset);
    let mut tx = tenant(&st, &staff).await?;
    let (products, total) = d2::list_products(
        &mut tx,
        q_of(p.q.as_ref()),
        !p.all.unwrap_or(false),
        limit,
        offset,
    )
    .await?;
    Ok(Json(ProductList { products, total }))
}

#[derive(Serialize, ToSchema)]
pub struct ProductFull {
    pub product: ProductRow,
    pub prices: Vec<PriceRow>,
    pub price_lists: Vec<NamedRow>,
    pub stock: Vec<StockRow>,
    pub spoken_names: Vec<SpokenNameRow>,
    pub substitutes: Vec<SubstituteRow>,
}

/// One product: prices per list, stock, spoken names and substitutes.
#[utoipa::path(get, path = "/api/v1/products/{id}", params(("id" = Uuid, Path)), responses((status = 200, body = ProductFull)), tag = "dashboard")]
pub async fn product_detail(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
) -> ApiResult<ProductFull> {
    let mut tx = tenant(&st, &staff).await?;
    let product = d2::product(&mut tx, id)
        .await?
        .ok_or(ApiError::NotFound("product"))?;
    Ok(Json(ProductFull {
        product,
        prices: d2::product_prices(&mut tx, id).await?,
        price_lists: d2::price_lists(&mut tx).await?,
        stock: d2::stock(&mut tx, id).await?,
        spoken_names: d2::spoken_names(&mut tx, Some(id)).await?,
        substitutes: d2::substitutes(&mut tx, id).await?,
    }))
}

#[derive(Deserialize, ToSchema)]
pub struct NewProductReq {
    pub sku: String,
    pub description: String,
    pub pack_size: Option<String>,
    pub brand: Option<String>,
    /// Price on the default list, excl. VAT, in cents.
    pub price_excl_vat_cents: Option<i64>,
}

/// Adds a product.
#[utoipa::path(post, path = "/api/v1/products", request_body = NewProductReq, responses((status = 200, body = ProductFull)), tag = "dashboard")]
pub async fn create_product(
    State(st): State<AppState>,
    staff: Staff,
    Json(r): Json<NewProductReq>,
) -> ApiResult<ProductFull> {
    staff.require(&["sales"])?;
    if r.sku.trim().is_empty() || r.description.trim().is_empty() {
        return Err(ApiError::BadRequest(
            "A product needs a code and a description.".into(),
        ));
    }
    let mut tx = tenant(&st, &staff).await?;
    let id = d2::create_product(
        &mut tx,
        staff.supplier_id,
        &r.sku,
        &r.description,
        r.pack_size.as_deref(),
        r.brand.as_deref(),
    )
    .await
    .map_err(bad_db)?;
    if let Some(price) = r.price_excl_vat_cents {
        let list = d2::price_lists(&mut tx)
            .await?
            .into_iter()
            .find(|l| l.is_default)
            .ok_or(ApiError::NotFound("default price list"))?;
        d2::set_price(&mut tx, staff.supplier_id, id, list.id, 1, price.max(0)).await?;
    }
    d::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "product.create",
        "product",
        Some(id),
    )
    .await?;
    tx.commit().await?;
    product_detail(State(st), staff, Path(id)).await
}

#[derive(Deserialize, ToSchema)]
pub struct ProductPatch {
    pub description: Option<String>,
    pub pack_size: Option<String>,
    pub brand: Option<String>,
    /// Switched-off products can't be ordered.
    pub active: Option<bool>,
}

/// Changes a product's details or switches it on/off.
#[utoipa::path(patch, path = "/api/v1/products/{id}", params(("id" = Uuid, Path)), request_body = ProductPatch, responses((status = 200, body = ProductFull)), tag = "dashboard")]
pub async fn update_product(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
    Json(r): Json<ProductPatch>,
) -> ApiResult<ProductFull> {
    staff.require(&["sales"])?;
    let mut tx = tenant(&st, &staff).await?;
    if !d2::update_product(
        &mut tx,
        id,
        r.description.as_deref(),
        r.pack_size.as_deref(),
        r.brand.as_deref(),
        r.active,
    )
    .await?
    {
        return Err(ApiError::NotFound("product"));
    }
    d::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "product.update",
        "product",
        Some(id),
    )
    .await?;
    tx.commit().await?;
    product_detail(State(st), staff, Path(id)).await
}

#[derive(Deserialize, ToSchema)]
pub struct PriceReq {
    pub price_list_id: Uuid,
    /// Tier starts at this quantity (1 for the normal price).
    pub min_qty: i32,
    pub price_excl_vat_cents: i64,
}

/// Sets a price (excl. VAT) on a price list, for a quantity tier.
#[utoipa::path(put, path = "/api/v1/products/{id}/prices", params(("id" = Uuid, Path)), request_body = PriceReq, responses((status = 200, body = ProductFull)), tag = "dashboard")]
pub async fn set_price(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
    Json(r): Json<PriceReq>,
) -> ApiResult<ProductFull> {
    staff.require(&["accounts"])?;
    if r.min_qty < 1 || r.price_excl_vat_cents < 0 {
        return Err(ApiError::BadRequest(
            "Quantity must be 1 or more and the price can't be negative.".into(),
        ));
    }
    let mut tx = tenant(&st, &staff).await?;
    d2::set_price(
        &mut tx,
        staff.supplier_id,
        id,
        r.price_list_id,
        r.min_qty,
        r.price_excl_vat_cents,
    )
    .await
    .map_err(bad_db)?;
    d::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "product.price_set",
        "product",
        Some(id),
    )
    .await?;
    tx.commit().await?;
    product_detail(State(st), staff, Path(id)).await
}

#[derive(Deserialize, ToSchema)]
pub struct PriceKey {
    pub price_list_id: Uuid,
    pub min_qty: i32,
}

/// Removes a price tier.
#[utoipa::path(post, path = "/api/v1/products/{id}/prices/delete", params(("id" = Uuid, Path)), request_body = PriceKey, responses((status = 200, body = ProductFull)), tag = "dashboard")]
pub async fn delete_price(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
    Json(r): Json<PriceKey>,
) -> ApiResult<ProductFull> {
    staff.require(&["accounts"])?;
    let mut tx = tenant(&st, &staff).await?;
    d2::delete_price(&mut tx, id, r.price_list_id, r.min_qty).await?;
    d::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "product.price_delete",
        "product",
        Some(id),
    )
    .await?;
    tx.commit().await?;
    product_detail(State(st), staff, Path(id)).await
}

#[derive(Deserialize, ToSchema)]
pub struct StockReq {
    pub warehouse: Option<String>,
    pub on_hand: i32,
}

/// Sets stock on hand (until it syncs from accounting).
#[utoipa::path(put, path = "/api/v1/products/{id}/stock", params(("id" = Uuid, Path)), request_body = StockReq, responses((status = 200, body = ProductFull)), tag = "dashboard")]
pub async fn set_stock(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
    Json(r): Json<StockReq>,
) -> ApiResult<ProductFull> {
    staff.require(&["sales", "dispatch"])?;
    let mut tx = tenant(&st, &staff).await?;
    d2::set_stock(
        &mut tx,
        staff.supplier_id,
        id,
        r.warehouse.as_deref().unwrap_or("main"),
        r.on_hand.max(0),
    )
    .await
    .map_err(bad_db)?;
    d::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "product.stock_set",
        "product",
        Some(id),
    )
    .await?;
    tx.commit().await?;
    product_detail(State(st), staff, Path(id)).await
}

#[derive(Deserialize, ToSchema)]
pub struct SpokenNameReq {
    /// How callers say it, e.g. "coke two litre".
    pub phrase: String,
    /// en-ZA | af-ZA | zu-ZA
    pub language: String,
}

/// Adds a way callers say this product (approved straight away).
#[utoipa::path(post, path = "/api/v1/products/{id}/spoken-names", params(("id" = Uuid, Path)), request_body = SpokenNameReq, responses((status = 200, body = ProductFull)), tag = "dashboard")]
pub async fn add_spoken_name(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
    Json(r): Json<SpokenNameReq>,
) -> ApiResult<ProductFull> {
    staff.require(&["sales"])?;
    if r.phrase.trim().len() < 2 {
        return Err(ApiError::BadRequest("Type how callers say it.".into()));
    }
    let mut tx = tenant(&st, &staff).await?;
    d2::add_spoken_name(&mut tx, staff.supplier_id, id, &r.phrase, &r.language)
        .await
        .map_err(bad_db)?;
    tx.commit().await?;
    product_detail(State(st), staff, Path(id)).await
}

/// Learned names waiting for approval, across all products.
#[utoipa::path(get, path = "/api/v1/spoken-names", responses((status = 200, body = Vec<SpokenNameRow>)), tag = "dashboard")]
pub async fn pending_spoken_names(
    State(st): State<AppState>,
    staff: Staff,
) -> ApiResult<Vec<SpokenNameRow>> {
    let mut tx = tenant(&st, &staff).await?;
    Ok(Json(d2::spoken_names(&mut tx, None).await?))
}

#[derive(Deserialize, ToSchema)]
pub struct ApproveReq {
    pub approved: bool,
}

/// Approves (or un-approves) a spoken name. Only approved names are used in calls.
#[utoipa::path(patch, path = "/api/v1/spoken-names/{id}", params(("id" = Uuid, Path)), request_body = ApproveReq, responses((status = 200)), tag = "dashboard")]
pub async fn approve_spoken_name(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
    Json(r): Json<ApproveReq>,
) -> Result<(), ApiError> {
    staff.require(&["sales"])?;
    let mut tx = tenant(&st, &staff).await?;
    if !d2::approve_spoken_name(&mut tx, id, r.approved).await? {
        return Err(ApiError::NotFound("spoken name"));
    }
    tx.commit().await?;
    Ok(())
}

/// Deletes a spoken name.
#[utoipa::path(delete, path = "/api/v1/spoken-names/{id}", params(("id" = Uuid, Path)), responses((status = 200)), tag = "dashboard")]
pub async fn delete_spoken_name(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
) -> Result<(), ApiError> {
    staff.require(&["sales"])?;
    let mut tx = tenant(&st, &staff).await?;
    if !d2::delete_spoken_name(&mut tx, id).await? {
        return Err(ApiError::NotFound("spoken name"));
    }
    tx.commit().await?;
    Ok(())
}

#[derive(Deserialize, ToSchema)]
pub struct SubstituteReq {
    pub substitute_product_id: Uuid,
}

/// Adds a product the agent may offer when this one is out of stock.
#[utoipa::path(post, path = "/api/v1/products/{id}/substitutes", params(("id" = Uuid, Path)), request_body = SubstituteReq, responses((status = 200, body = ProductFull)), tag = "dashboard")]
pub async fn add_substitute(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
    Json(r): Json<SubstituteReq>,
) -> ApiResult<ProductFull> {
    staff.require(&["sales"])?;
    if r.substitute_product_id == id {
        return Err(ApiError::BadRequest(
            "A product can't replace itself.".into(),
        ));
    }
    let mut tx = tenant(&st, &staff).await?;
    d2::add_substitute(&mut tx, staff.supplier_id, id, r.substitute_product_id)
        .await
        .map_err(bad_db)?;
    tx.commit().await?;
    product_detail(State(st), staff, Path(id)).await
}

/// Removes a substitute.
#[utoipa::path(delete, path = "/api/v1/substitutes/{id}", params(("id" = Uuid, Path)), responses((status = 200)), tag = "dashboard")]
pub async fn delete_substitute(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
) -> Result<(), ApiError> {
    staff.require(&["sales"])?;
    let mut tx = tenant(&st, &staff).await?;
    if !d2::delete_substitute(&mut tx, id).await? {
        return Err(ApiError::NotFound("substitute"));
    }
    tx.commit().await?;
    Ok(())
}

// ---------- settings ----------

#[derive(Serialize, ToSchema)]
pub struct RouteOut {
    pub id: Uuid,
    pub name: String,
    pub days: Vec<RouteDayRow>,
}

#[derive(Serialize, ToSchema)]
pub struct Integrations {
    /// "meta" or "fake"
    pub whatsapp: String,
    /// "resend" or "fake"
    pub email: String,
    pub google_sign_in: bool,
    /// Accounting connections (phase 7).
    #[schema(value_type = Vec<Object>)]
    pub accounting: Vec<Value>,
}

#[derive(Serialize, ToSchema)]
pub struct SettingsOut {
    pub supplier: SupplierRow,
    pub routes: Vec<RouteOut>,
    pub price_lists: Vec<NamedRow>,
    pub specials: Vec<SpecialRow>,
    pub team: Vec<TeamMember>,
    pub integrations: Integrations,
    /// What the signed-in person may change here.
    pub can_edit: bool,
}

/// Everything on the Settings screen.
#[utoipa::path(get, path = "/api/v1/settings", responses((status = 200, body = SettingsOut)), tag = "dashboard")]
pub async fn get_settings(State(st): State<AppState>, staff: Staff) -> ApiResult<SettingsOut> {
    let mut tx = tenant(&st, &staff).await?;
    let supplier = d2::supplier(&mut tx)
        .await?
        .ok_or(ApiError::NotFound("supplier"))?;
    let (routes, days) = d2::routes(&mut tx).await?;
    let mut days_by: std::collections::HashMap<Uuid, Vec<RouteDayRow>> =
        std::collections::HashMap::new();
    for d in days {
        days_by.entry(d.route_id).or_default().push(d);
    }
    let routes = routes
        .into_iter()
        .map(|r| RouteOut {
            days: days_by.remove(&r.id).unwrap_or_default(),
            id: r.id,
            name: r.name,
        })
        .collect();
    let price_lists = d2::price_lists(&mut tx).await?;
    let specials = d2::specials(&mut tx).await?;
    let accounting = crate::accounting_hooks::connections_summary(&mut tx).await?;
    drop(tx);
    let mut conn = st.pool.acquire().await?;
    let team = d2::system_team(&mut conn, staff.supplier_id).await?;
    Ok(Json(SettingsOut {
        supplier,
        routes,
        price_lists,
        specials,
        team,
        integrations: Integrations {
            whatsapp: if st.cfg.whatsapp.is_fake() {
                "fake"
            } else {
                "meta"
            }
            .into(),
            email: if st.cfg.email.is_fake() {
                "fake"
            } else {
                "resend"
            }
            .into(),
            google_sign_in: st.cfg.google_client_id.is_some(),
            accounting,
        },
        can_edit: staff.require(&[]).is_ok(),
    }))
}

/// Settings the dashboard can change. Unknown keys are refused.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SettingsPatch {
    pub trading_name: Option<String>,
    pub vat_number: Option<String>,
    pub address: Option<String>,
    /// {"mon_fri": ["07:00","17:00"], "sat": ["08:00","13:00"], "sun": null}
    #[schema(value_type = Option<std::collections::HashMap<String, Option<Vec<String>>>>)]
    pub hours: Option<Value>,
    pub min_order_cents: Option<i64>,
    pub large_order_cents: Option<i64>,
    /// What the agent says first (the AI and recording notice is always added).
    pub greeting: Option<String>,
    pub languages: Option<Vec<String>>,
    pub transfer_number: Option<String>,
    /// Dates the business is closed, YYYY-MM-DD.
    pub closed_dates: Option<Vec<String>>,
    pub alert_emails: Option<Vec<String>>,
    pub alert_whatsapp: Option<String>,
    /// Days to keep call recordings: 30 to 365.
    pub recording_retention_days: Option<i64>,
}

fn hhmm(v: &Value) -> bool {
    v.as_str()
        .is_some_and(|s| NaiveTime::parse_from_str(s, "%H:%M").is_ok())
}

/// Changes business details and agent settings (owner only).
#[utoipa::path(patch, path = "/api/v1/settings", request_body = SettingsPatch, responses((status = 200, body = SettingsOut)), tag = "dashboard")]
pub async fn update_settings(
    State(st): State<AppState>,
    staff: Staff,
    Json(r): Json<SettingsPatch>,
) -> ApiResult<SettingsOut> {
    staff.require(&[])?;
    let mut patch = serde_json::Map::new();
    if let Some(h) = &r.hours {
        let ok = h.as_object().is_some_and(|o| {
            o.iter().all(|(k, v)| {
                matches!(k.as_str(), "mon_fri" | "sat" | "sun")
                    && (v.is_null()
                        || v.as_array()
                            .is_some_and(|a| a.len() == 2 && a.iter().all(hhmm)))
            })
        });
        if !ok {
            return Err(ApiError::BadRequest(
                "Hours must look like {\"mon_fri\": [\"07:00\", \"17:00\"], \"sat\": null}.".into(),
            ));
        }
        patch.insert("hours".into(), h.clone());
    }
    for (k, v) in [
        ("min_order_cents", r.min_order_cents),
        ("large_order_cents", r.large_order_cents),
    ] {
        if let Some(v) = v {
            if v < 0 {
                return Err(ApiError::BadRequest(format!("{k} can't be negative.")));
            }
            patch.insert(k.into(), json!(v));
        }
    }
    if let Some(g) = &r.greeting {
        if g.len() > 300 {
            return Err(ApiError::BadRequest(
                "Keep the greeting under 300 characters.".into(),
            ));
        }
        patch.insert("greeting".into(), json!(g.trim()));
    }
    if let Some(l) = &r.languages {
        if l.is_empty()
            || !l
                .iter()
                .all(|x| matches!(x.as_str(), "en-ZA" | "af-ZA" | "zu-ZA"))
        {
            return Err(ApiError::BadRequest(
                "Languages: en-ZA, af-ZA, zu-ZA.".into(),
            ));
        }
        patch.insert("languages".into(), json!(l));
    }
    if let Some(t) = &r.transfer_number {
        let n = if t.trim().is_empty() {
            None
        } else {
            Some(domain::normalize_phone(t).ok_or_else(|| {
                ApiError::BadRequest("Transfer number doesn't look like a phone number.".into())
            })?)
        };
        patch.insert("transfer_number".into(), json!(n));
    }
    if let Some(dates) = &r.closed_dates {
        if !dates
            .iter()
            .all(|x| NaiveDate::parse_from_str(x, "%Y-%m-%d").is_ok())
        {
            return Err(ApiError::BadRequest(
                "Closed dates must be YYYY-MM-DD.".into(),
            ));
        }
        patch.insert("closed_dates".into(), json!(dates));
    }
    if let Some(e) = &r.alert_emails {
        if !e.iter().all(|x| x.contains('@')) {
            return Err(ApiError::BadRequest(
                "Alert emails must be email addresses.".into(),
            ));
        }
        patch.insert("alert_emails".into(), json!(e));
    }
    if let Some(w) = &r.alert_whatsapp {
        let n = if w.trim().is_empty() {
            None
        } else {
            Some(domain::normalize_phone(w).ok_or_else(|| {
                ApiError::BadRequest("Alert WhatsApp number doesn't look right.".into())
            })?)
        };
        patch.insert("alert_whatsapp".into(), json!(n));
    }
    if let Some(d) = r.recording_retention_days {
        if !(30..=365).contains(&d) {
            return Err(ApiError::BadRequest(
                "Keep recordings for 30 to 365 days.".into(),
            ));
        }
        patch.insert("recording_retention_days".into(), json!(d));
    }
    let mut tx = tenant(&st, &staff).await?;
    d2::update_supplier(
        &mut tx,
        r.trading_name.as_deref(),
        r.vat_number.as_deref(),
        r.address.as_deref(),
        &Value::Object(patch),
    )
    .await?;
    d::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "settings.update",
        "supplier",
        Some(staff.supplier_id),
    )
    .await?;
    tx.commit().await?;
    get_settings(State(st), staff).await
}

#[derive(Deserialize, ToSchema)]
pub struct RouteDayIn {
    /// ISO weekday, 1 = Monday.
    pub weekday: i16,
    /// "14:00" on the day before delivery.
    pub cut_off_time: String,
}

#[derive(Deserialize, ToSchema)]
pub struct RouteReq {
    pub name: String,
    pub days: Vec<RouteDayIn>,
}

fn parse_days(days: &[RouteDayIn]) -> Result<Vec<(i16, NaiveTime)>, ApiError> {
    days.iter()
        .map(|d| {
            let t = NaiveTime::parse_from_str(&d.cut_off_time, "%H:%M")
                .map_err(|_| ApiError::BadRequest("Cut-off times look like 14:00.".into()))?;
            if !(1..=7).contains(&d.weekday) {
                return Err(ApiError::BadRequest(
                    "Weekday must be 1 (Monday) to 7 (Sunday).".into(),
                ));
            }
            Ok((d.weekday, t))
        })
        .collect()
}

/// Adds a delivery route with its days and cut-offs.
#[utoipa::path(post, path = "/api/v1/routes", request_body = RouteReq, responses((status = 200, body = SettingsOut)), tag = "dashboard")]
pub async fn create_route(
    State(st): State<AppState>,
    staff: Staff,
    Json(r): Json<RouteReq>,
) -> ApiResult<SettingsOut> {
    staff.require(&[])?;
    let days = parse_days(&r.days)?;
    let mut tx = tenant(&st, &staff).await?;
    let id = d2::save_route(&mut tx, staff.supplier_id, None, r.name.trim(), &days)
        .await
        .map_err(bad_db)?;
    d::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "route.create",
        "route",
        Some(id),
    )
    .await?;
    tx.commit().await?;
    get_settings(State(st), staff).await
}

/// Renames a route and replaces its days.
#[utoipa::path(put, path = "/api/v1/routes/{id}", params(("id" = Uuid, Path)), request_body = RouteReq, responses((status = 200, body = SettingsOut)), tag = "dashboard")]
pub async fn update_route(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
    Json(r): Json<RouteReq>,
) -> ApiResult<SettingsOut> {
    staff.require(&[])?;
    let days = parse_days(&r.days)?;
    let mut tx = tenant(&st, &staff).await?;
    d2::save_route(&mut tx, staff.supplier_id, Some(id), r.name.trim(), &days)
        .await
        .map_err(bad_db)?;
    d::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "route.update",
        "route",
        Some(id),
    )
    .await?;
    tx.commit().await?;
    get_settings(State(st), staff).await
}

/// Deletes a route (its customers end up with no route).
#[utoipa::path(delete, path = "/api/v1/routes/{id}", params(("id" = Uuid, Path)), responses((status = 200, body = SettingsOut)), tag = "dashboard")]
pub async fn delete_route(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
) -> ApiResult<SettingsOut> {
    staff.require(&[])?;
    let mut tx = tenant(&st, &staff).await?;
    d2::delete_route(&mut tx, id).await?;
    d::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "route.delete",
        "route",
        Some(id),
    )
    .await?;
    tx.commit().await?;
    get_settings(State(st), staff).await
}

#[derive(Deserialize, ToSchema)]
pub struct SpecialReq {
    pub product_id: Uuid,
    /// percent_off_bp (1000 = 10%) | amount_off_cents | fixed_price_cents
    pub discount_type: String,
    pub value: i64,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    /// What the agent may say, e.g. "Joko tea is R10 off a box this week".
    pub pitch_text: Option<String>,
}

/// Adds a special.
#[utoipa::path(post, path = "/api/v1/specials", request_body = SpecialReq, responses((status = 200, body = SettingsOut)), tag = "dashboard")]
pub async fn create_special(
    State(st): State<AppState>,
    staff: Staff,
    Json(r): Json<SpecialReq>,
) -> ApiResult<SettingsOut> {
    staff.require(&["sales"])?;
    if r.ends_at <= r.starts_at {
        return Err(ApiError::BadRequest(
            "A special must end after it starts.".into(),
        ));
    }
    if r.discount_type == "percent_off_bp" && !(0..=10_000).contains(&r.value) {
        return Err(ApiError::BadRequest(
            "Percent off is 0 to 10 000 basis points (10 000 = 100%).".into(),
        ));
    }
    let mut tx = tenant(&st, &staff).await?;
    let id = d2::add_special(
        &mut tx,
        staff.supplier_id,
        r.product_id,
        &r.discount_type,
        r.value,
        r.starts_at,
        r.ends_at,
        r.pitch_text.as_deref(),
    )
    .await
    .map_err(bad_db)?;
    d::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "special.create",
        "special",
        Some(id),
    )
    .await?;
    tx.commit().await?;
    get_settings(State(st), staff).await
}

/// Deletes a special.
#[utoipa::path(delete, path = "/api/v1/specials/{id}", params(("id" = Uuid, Path)), responses((status = 200, body = SettingsOut)), tag = "dashboard")]
pub async fn delete_special(
    State(st): State<AppState>,
    staff: Staff,
    Path(id): Path<Uuid>,
) -> ApiResult<SettingsOut> {
    staff.require(&["sales"])?;
    let mut tx = tenant(&st, &staff).await?;
    d2::delete_special(&mut tx, id).await?;
    d::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "special.delete",
        "special",
        Some(id),
    )
    .await?;
    tx.commit().await?;
    get_settings(State(st), staff).await
}

// ---------- team ----------

const ROLES: &[&str] = &["owner", "sales", "dispatch", "accounts"];

#[derive(Deserialize, ToSchema)]
pub struct InviteReq {
    pub email: String,
    pub name: Option<String>,
    /// owner | sales | dispatch | accounts
    pub role: String,
}

#[derive(Serialize, ToSchema)]
pub struct InviteRes {
    pub team: Vec<TeamMember>,
    /// Development only: the invite link (when email isn't set up).
    pub dev_link: Option<String>,
}

/// Adds a team member and emails them a sign-in link (valid 7 days).
#[utoipa::path(post, path = "/api/v1/team", request_body = InviteReq, responses((status = 200, body = InviteRes)), tag = "dashboard")]
pub async fn invite_member(
    State(st): State<AppState>,
    staff: Staff,
    Json(r): Json<InviteReq>,
) -> ApiResult<InviteRes> {
    staff.require(&[])?;
    if !ROLES.contains(&r.role.as_str()) {
        return Err(ApiError::BadRequest(
            "Role must be owner, sales, dispatch or accounts.".into(),
        ));
    }
    let email = r.email.trim().to_lowercase();
    if !email.contains('@') {
        return Err(ApiError::BadRequest(
            "That email address doesn't look right.".into(),
        ));
    }
    let mut conn = st.pool.acquire().await?;
    let user_id = db::auth::create_user(&mut conn, &email, r.name.as_deref()).await?;
    d2::system_set_membership(&mut conn, staff.supplier_id, user_id, &r.role).await?;
    let link =
        crate::auth::issue_login_link(&st, &mut conn, user_id, "invite", chrono::Duration::days(7))
            .await?;
    let business = d2::system_team(&mut conn, staff.supplier_id).await?;
    let mut tx = tenant(&st, &staff).await?;
    let name = d2::supplier(&mut tx)
        .await?
        .map(|s| s.trading_name.unwrap_or(s.name))
        .unwrap_or_default();
    d::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        &format!("team.invite.{}", r.role),
        "user",
        Some(user_id),
    )
    .await?;
    tx.commit().await?;
    let msg = integrations::email::EmailMessage {
        to: vec![email],
        subject: format!("You're invited to {name} on Voxen"),
        text: format!(
            "{} added you to {name} on Voxen.\n\nSign in here (link valid 7 days): {link}\n",
            staff.session.email
        ),
        html: None,
        idempotency_key: None,
    };
    if let Err(e) = st.cfg.email.send(&msg).await {
        tracing::error!(error = %e, "invite email failed");
    }
    Ok(Json(InviteRes {
        team: business,
        dev_link: st.cfg.show_dev_login_links().then_some(link),
    }))
}

#[derive(Deserialize, ToSchema)]
pub struct RoleReq {
    pub role: String,
}

async fn owners_left(st: &AppState, supplier: Uuid, without: Uuid) -> Result<usize, ApiError> {
    let mut conn = st.pool.acquire().await?;
    Ok(d2::system_team(&mut conn, supplier)
        .await?
        .iter()
        .filter(|m| m.role == "owner" && m.user_id != without)
        .count())
}

/// Changes someone's role.
#[utoipa::path(patch, path = "/api/v1/team/{user_id}", params(("user_id" = Uuid, Path)), request_body = RoleReq, responses((status = 200, body = Vec<TeamMember>)), tag = "dashboard")]
pub async fn change_role(
    State(st): State<AppState>,
    staff: Staff,
    Path(user_id): Path<Uuid>,
    Json(r): Json<RoleReq>,
) -> ApiResult<Vec<TeamMember>> {
    staff.require(&[])?;
    if !ROLES.contains(&r.role.as_str()) {
        return Err(ApiError::BadRequest(
            "Role must be owner, sales, dispatch or accounts.".into(),
        ));
    }
    if r.role != "owner" && owners_left(&st, staff.supplier_id, user_id).await? == 0 {
        return Err(ApiError::Conflict(
            "There must always be at least one owner.".into(),
        ));
    }
    let mut conn = st.pool.acquire().await?;
    d2::system_set_membership(&mut conn, staff.supplier_id, user_id, &r.role).await?;
    let team = d2::system_team(&mut conn, staff.supplier_id).await?;
    let mut tx = tenant(&st, &staff).await?;
    d::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        &format!("team.role.{}", r.role),
        "user",
        Some(user_id),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(team))
}

/// Removes someone from the team and signs them out.
#[utoipa::path(delete, path = "/api/v1/team/{user_id}", params(("user_id" = Uuid, Path)), responses((status = 200, body = Vec<TeamMember>)), tag = "dashboard")]
pub async fn remove_member(
    State(st): State<AppState>,
    staff: Staff,
    Path(user_id): Path<Uuid>,
) -> ApiResult<Vec<TeamMember>> {
    staff.require(&[])?;
    if owners_left(&st, staff.supplier_id, user_id).await? == 0 {
        return Err(ApiError::Conflict(
            "There must always be at least one owner.".into(),
        ));
    }
    let mut conn = st.pool.acquire().await?;
    d2::system_remove_membership(&mut conn, staff.supplier_id, user_id).await?;
    db::auth::delete_user_sessions(&mut conn, user_id, None).await?;
    let team = d2::system_team(&mut conn, staff.supplier_id).await?;
    let mut tx = tenant(&st, &staff).await?;
    d::audit(
        &mut tx,
        staff.supplier_id,
        &staff.actor(),
        "team.remove",
        "user",
        Some(user_id),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(team))
}

#[derive(Serialize, ToSchema)]
pub struct TestCallRes {
    pub started: bool,
    pub message: String,
}

/// "Call me now": the agent phones you so you can hear it. Needs a LiveKit SIP trunk.
#[utoipa::path(post, path = "/api/v1/test-call", responses((status = 200, body = TestCallRes)), tag = "dashboard")]
pub async fn test_call(staff: Staff) -> ApiResult<TestCallRes> {
    staff.require(&[])?;
    let configured = std::env::var("LIVEKIT_SIP_TRUNK_ID").is_ok_and(|v| !v.is_empty());
    Ok(Json(TestCallRes {
        started: false,
        message: if configured {
            "Outbound test calls arrive with the South African phone number. Until then, use the LiveKit playground (see docs/SETUP.md).".into()
        } else {
            "No phone line yet. Use the LiveKit playground to talk to the agent (see docs/SETUP.md, 'Make a test call').".into()
        },
    }))
}

// ---------- reports ----------

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ReportQuery {
    /// YYYY-MM-DD (South African time). Default: 30 days ago.
    pub from: Option<NaiveDate>,
    /// YYYY-MM-DD, inclusive. Default: today.
    pub to: Option<NaiveDate>,
}

#[derive(Serialize, ToSchema)]
pub struct Report {
    pub from: NaiveDate,
    pub to: NaiveDate,
    pub totals: ReportTotals,
    pub days: Vec<DayRow>,
    pub top_products: Vec<TopProduct>,
}

fn sast_midnight(d: NaiveDate) -> DateTime<Utc> {
    let offset = chrono::FixedOffset::east_opt(2 * 3600);
    d.and_hms_opt(0, 0, 0)
        .and_then(|t| offset.and_then(|o| t.and_local_timezone(o).single()))
        .map_or_else(Utc::now, |t| t.with_timezone(&Utc))
}

fn range(
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
) -> Result<(NaiveDate, NaiveDate), ApiError> {
    let today = (Utc::now() + chrono::Duration::hours(2)).date_naive();
    let to = to.unwrap_or(today);
    let from = from.unwrap_or(to - chrono::Duration::days(29));
    if from > to || (to - from).num_days() > 400 {
        return Err(ApiError::BadRequest(
            "Pick a range of up to 400 days.".into(),
        ));
    }
    Ok((from, to))
}

/// Calls, orders, value, suggestion take-up, lost sales and callbacks for a date range.
#[utoipa::path(get, path = "/api/v1/reports", params(ReportQuery), responses((status = 200, body = Report)), tag = "dashboard")]
pub async fn report(
    State(st): State<AppState>,
    staff: Staff,
    Query(p): Query<ReportQuery>,
) -> ApiResult<Report> {
    let (from, to) = range(p.from, p.to)?;
    let (a, b) = (
        sast_midnight(from),
        sast_midnight(to + chrono::Duration::days(1)),
    );
    let mut tx = tenant(&st, &staff).await?;
    Ok(Json(Report {
        from,
        to,
        totals: d2::report_totals(&mut tx, a, b).await?,
        days: d2::report_days(&mut tx, a, b).await?,
        top_products: d2::report_top_products(&mut tx, a, b).await?,
    }))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MonthQuery {
    /// YYYY-MM
    pub month: String,
}

fn csv_cell(s: &str) -> String {
    // Quote, and stop spreadsheet formula injection.
    let s = if s.starts_with(['=', '+', '-', '@']) {
        format!("'{s}")
    } else {
        s.to_string()
    };
    format!("\"{}\"", s.replace('"', "\"\""))
}

/// Every order line of a month as CSV, for Excel or the accountant.
#[utoipa::path(get, path = "/api/v1/reports/monthly.csv", params(MonthQuery), responses((status = 200, content_type = "text/csv")), tag = "dashboard")]
pub async fn monthly_csv(
    State(st): State<AppState>,
    staff: Staff,
    Query(p): Query<MonthQuery>,
) -> Result<Response, ApiError> {
    let first = NaiveDate::parse_from_str(&format!("{}-01", p.month), "%Y-%m-%d")
        .map_err(|_| ApiError::BadRequest("month looks like 2026-12".into()))?;
    let next = if first.month() == 12 {
        NaiveDate::from_ymd_opt(first.year() + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(first.year(), first.month() + 1, 1)
    }
    .ok_or_else(|| ApiError::BadRequest("bad month".into()))?;
    let mut tx = tenant(&st, &staff).await?;
    let rows = d2::export_lines(&mut tx, sast_midnight(first), sast_midnight(next)).await?;
    let mut out = String::from(
        "order,date,status,account,customer,code,description,qty,unit_excl_vat,line_total_excl_vat,source\n",
    );
    for r in rows {
        let line = [
            db::messaging::order_ref(r.order_number, Uuid::nil()),
            (r.created_at + chrono::Duration::hours(2))
                .format("%Y-%m-%d %H:%M")
                .to_string(),
            r.status,
            r.account_code.unwrap_or_default(),
            r.business_name.unwrap_or_default(),
            r.sku,
            r.description,
            r.qty.to_string(),
            format!("{:.2}", r.unit_price_excl_vat_cents as f64 / 100.0),
            format!("{:.2}", r.line_total_cents as f64 / 100.0),
            r.source,
        ]
        .iter()
        .map(|c| csv_cell(c))
        .collect::<Vec<_>>()
        .join(",");
        out.push_str(&line);
        out.push('\n');
    }
    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"voxen-orders-{}.csv\"", p.month),
            ),
        ],
        out,
    )
        .into_response())
}
