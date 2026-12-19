//! Accounting systems: Sage Business Cloud Accounting (South African edition) and Xero.
//!
//! One enum with a real client per provider and an in-memory fake for tests and for
//! development without sandbox accounts. Every write is safe to repeat: Xero gets an
//! `Idempotency-Key`, and for Sage (which has none) we look the document up by our
//! reference before creating it.
//!
//! Money crosses the wire as decimal rand amounts. Inside Voxen it is always whole cents;
//! [`cents_to_decimal`] and [`decimal_to_cents`] convert exactly, without floating point maths.

use std::sync::{Arc, Mutex};

use chrono::NaiveDate;
use serde_json::{Value, json};

use crate::{ProviderError, http_client};

// ---------- shared types ----------

/// A customer as the accounting system has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtCustomer {
    pub ext_ref: String,
    /// Account code if the system has one (Xero AccountNumber).
    pub code: Option<String>,
    pub name: String,
    pub vat_number: Option<String>,
    pub email: Option<String>,
    pub phone: Option<String>,
    pub balance_cents: Option<i64>,
    pub overdue_cents: Option<i64>,
    pub credit_limit_cents: Option<i64>,
    pub active: bool,
}

/// A stock item / product.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtItem {
    pub ext_ref: String,
    pub code: String,
    pub description: String,
    pub price_excl_vat_cents: Option<i64>,
    pub on_hand: Option<i64>,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocLine {
    pub item_ref: Option<String>,
    pub code: String,
    pub description: String,
    pub qty: i32,
    pub unit_price_excl_vat_cents: i64,
    pub vat_rate_bp: i32,
}

/// An order or invoice going to the accounting system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SalesDoc {
    /// Our order reference (VX-00042). Used to find the document again.
    pub reference: String,
    pub date: NaiveDate,
    pub customer_ref: String,
    pub lines: Vec<DocLine>,
    /// Totals as Voxen calculated them, to compare with what the system calculated.
    pub total_incl_vat_cents: i64,
}

/// What a write returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    pub ext_ref: String,
    /// The document number people see in the accounting system, if it gave one.
    pub number: Option<String>,
    /// The system's own total incl. VAT, when it reports one.
    pub total_incl_vat_cents: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Company {
    pub id: String,
    pub name: String,
}

/// Exact cents → "123.45".
#[must_use]
pub fn cents_to_decimal(cents: i64) -> String {
    let sign = if cents < 0 { "-" } else { "" };
    let abs = cents.unsigned_abs();
    format!("{sign}{}.{:02}", abs / 100, abs % 100)
}

/// "123.4", "123.456", 123.45 (JSON) → cents, rounding half away from zero. `None` if not a number.
#[must_use]
pub fn decimal_to_cents(text: &str) -> Option<i64> {
    let t = text.trim();
    let (neg, t) = t.strip_prefix('-').map_or((false, t), |r| (true, r));
    let (whole, frac) = t.split_once('.').unwrap_or((t, ""));
    if whole.is_empty() && frac.is_empty() {
        return None;
    }
    if !whole.chars().all(|c| c.is_ascii_digit()) || !frac.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let w: i64 = if whole.is_empty() {
        0
    } else {
        whole.parse().ok()?
    };
    let mut digits = frac.chars().map(|c| i64::from(c.to_digit(10).unwrap_or(0)));
    let d1 = digits.next().unwrap_or(0);
    let d2 = digits.next().unwrap_or(0);
    let d3 = digits.next().unwrap_or(0);
    let mut cents = w.checked_mul(100)?.checked_add(d1 * 10 + d2)?;
    if d3 >= 5 {
        cents += 1;
    }
    Some(if neg { -cents } else { cents })
}

fn json_cents(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => decimal_to_cents(&n.to_string()),
        Value::String(s) => decimal_to_cents(s),
        _ => None,
    }
}

/// A decimal for a JSON body. Only for the wire: `f64` prints the shortest exact form
/// ("12.34"), and amounts are far below 2^53 cents.
#[allow(clippy::cast_precision_loss)]
fn wire_amount(cents: i64) -> Value {
    cents_to_decimal(cents)
        .parse::<f64>()
        .map_or(Value::Null, |f| json!(f))
}

fn str_field(v: &Value, k: &str) -> Option<String> {
    v.get(k)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

// ---------- the enum ----------

#[derive(Debug, Clone)]
pub enum Accounting {
    Sage(SageZa),
    Xero(Xero),
    Fake(FakeAccounting),
}

impl Accounting {
    /// Checks the credentials and returns the company name.
    ///
    /// # Errors
    /// Provider failure (`Auth` for wrong credentials).
    pub async fn company_name(&self) -> Result<String, ProviderError> {
        match self {
            Self::Sage(s) => s.company_name().await,
            Self::Xero(x) => Ok(x.tenant_name.clone().unwrap_or_else(|| "Xero".into())),
            Self::Fake(f) => f.check().map(|()| "Fake Books (test)".into()),
        }
    }

    /// Every customer.
    ///
    /// # Errors
    /// Provider failure.
    pub async fn customers(&self) -> Result<Vec<ExtCustomer>, ProviderError> {
        match self {
            Self::Sage(s) => s.customers().await,
            Self::Xero(x) => x.customers().await,
            Self::Fake(f) => f.check().map(|()| f.lock().customers.clone()),
        }
    }

    /// Every stock item, with default selling price and quantity on hand where known.
    ///
    /// # Errors
    /// Provider failure.
    pub async fn items(&self) -> Result<Vec<ExtItem>, ProviderError> {
        match self {
            Self::Sage(s) => s.items().await,
            Self::Xero(x) => x.items().await,
            Self::Fake(f) => f.check().map(|()| f.lock().items.clone()),
        }
    }

    /// Writes a confirmed order: a sales order in Sage, a draft invoice in Xero (Xero has
    /// no sales orders). Safe to repeat: returns the existing document the second time.
    ///
    /// # Errors
    /// Provider failure.
    pub async fn push_order(&self, doc: &SalesDoc) -> Result<Written, ProviderError> {
        match self {
            Self::Sage(s) => s.save_document("SalesOrder", doc).await,
            Self::Xero(x) => x.save_invoice(doc, None, "DRAFT").await,
            Self::Fake(f) => f.write("order", doc),
        }
    }

    /// Creates the tax invoice when the order is dispatched. In Xero this approves the draft
    /// made by [`push_order`](Self::push_order) when there is one.
    ///
    /// # Errors
    /// Provider failure.
    pub async fn invoice(
        &self,
        doc: &SalesDoc,
        pushed_ref: Option<&str>,
    ) -> Result<Written, ProviderError> {
        match self {
            Self::Sage(s) => s.save_document("TaxInvoice", doc).await,
            Self::Xero(x) => x.save_invoice(doc, pushed_ref, "AUTHORISED").await,
            Self::Fake(f) => f.write("invoice", doc),
        }
    }
}

// ---------- fake ----------

#[derive(Debug, Default)]
pub struct FakeBook {
    pub customers: Vec<ExtCustomer>,
    pub items: Vec<ExtItem>,
    /// (kind, reference) of every document written, in order. Repeats are not added.
    pub written: Vec<(String, String)>,
    /// Fault injection: every call fails with a temporary error while true.
    pub down: bool,
}

/// In-memory accounting system shared by clones (tests look inside it).
#[derive(Debug, Clone, Default)]
pub struct FakeAccounting(pub Arc<Mutex<FakeBook>>);

impl FakeAccounting {
    /// A book with a few customers and items, for development.
    #[must_use]
    pub fn with_sample_data() -> Self {
        let f = Self::default();
        {
            let mut b = f.lock();
            b.customers = vec![ExtCustomer {
                ext_ref: "fake-cust-1".into(),
                code: Some("FAKE001".into()),
                name: "Fake Books Spaza".into(),
                vat_number: None,
                email: Some("spaza@example.test".into()),
                phone: Some("+27710009999".into()),
                balance_cents: Some(125_000),
                overdue_cents: Some(0),
                credit_limit_cents: Some(1_000_000),
                active: true,
            }];
            b.items = vec![ExtItem {
                ext_ref: "fake-item-1".into(),
                code: "FAKE-ITEM-1".into(),
                description: "Fake Books Test Item".into(),
                price_excl_vat_cents: Some(4_599),
                on_hand: Some(12),
                active: true,
            }];
        }
        f
    }

    /// Locks the book. A poisoned lock (a test panicked) is still usable.
    pub fn lock(&self) -> std::sync::MutexGuard<'_, FakeBook> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn check(&self) -> Result<(), ProviderError> {
        if self.lock().down {
            Err(ProviderError::Temporary("fake accounting is down".into()))
        } else {
            Ok(())
        }
    }

    fn write(&self, kind: &str, doc: &SalesDoc) -> Result<Written, ProviderError> {
        self.check()?;
        let mut b = self.lock();
        let key = (kind.to_string(), doc.reference.clone());
        if !b.written.contains(&key) {
            b.written.push(key);
        }
        Ok(Written {
            ext_ref: format!("fake-{kind}-{}", doc.reference),
            number: Some(format!("{}-{}", kind.to_uppercase(), doc.reference)),
            total_incl_vat_cents: Some(doc.total_incl_vat_cents),
        })
    }
}

// ---------- Sage Business Cloud Accounting, South Africa ----------

/// The South African Sage Business Cloud Accounting API (v2.0.0). It is a different
/// product from Sage's global API: an integrator API key plus the business's own Sage
/// login (HTTP Basic), and a company id on every call.
#[derive(Debug, Clone)]
pub struct SageZa {
    pub base_url: String,
    pub api_key: String,
    pub username: String,
    pub password: String,
    pub company_id: Option<String>,
    /// Sage's tax type id for standard-rated (15%) sales. Comes from the company setup.
    pub tax_type_id: Option<i64>,
    pub http: reqwest::Client,
}

const SAGE_PAGE: usize = 100;

impl SageZa {
    #[must_use]
    pub fn new(api_key: &str, username: &str, password: &str, company_id: Option<String>) -> Self {
        Self {
            base_url: "https://accounting.sageone.co.za/api/2.0.0".into(),
            api_key: api_key.into(),
            username: username.into(),
            password: password.into(),
            company_id,
            tax_type_id: None,
            http: http_client(),
        }
    }

    fn url(&self, path: &str, extra: &[(&str, String)]) -> Result<reqwest::Url, ProviderError> {
        let mut u = reqwest::Url::parse(&format!("{}/{path}", self.base_url.trim_end_matches('/')))
            .map_err(|e| ProviderError::Permanent(e.to_string()))?;
        {
            let mut q = u.query_pairs_mut();
            q.append_pair("apikey", &self.api_key);
            if let Some(c) = &self.company_id {
                q.append_pair("companyid", c);
            }
            for (k, v) in extra {
                q.append_pair(k, v);
            }
        }
        Ok(u)
    }

    async fn send(&self, req: reqwest::RequestBuilder) -> Result<Value, ProviderError> {
        let res = req
            .basic_auth(&self.username, Some(&self.password))
            .send()
            .await
            .map_err(|e| ProviderError::from_reqwest(&e))?;
        let status = res.status();
        let body = res.text().await.unwrap_or_default();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(ProviderError::Auth(format!(
                "Sage refused the login (HTTP {status})"
            )));
        }
        if !status.is_success() {
            return Err(ProviderError::from_status(status, &body));
        }
        if body.trim().is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_str(&body)
            .map_err(|e| ProviderError::Permanent(format!("Sage sent bad JSON: {e}")))
    }

    async fn get_all(&self, path: &str, filter: Option<&str>) -> Result<Vec<Value>, ProviderError> {
        let mut out = Vec::new();
        loop {
            let mut extra = vec![
                ("$top", SAGE_PAGE.to_string()),
                ("$skip", out.len().to_string()),
            ];
            if let Some(f) = filter {
                extra.push(("$filter", f.to_string()));
            }
            let v = self.send(self.http.get(self.url(path, &extra)?)).await?;
            let page = v
                .get("Results")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let n = page.len();
            out.extend(page);
            let total = v
                .get("TotalResults")
                .and_then(Value::as_u64)
                .and_then(|t| usize::try_from(t).ok());
            if n < SAGE_PAGE || total.is_some_and(|t| out.len() >= t) || out.len() > 100_000 {
                return Ok(out);
            }
        }
    }

    /// Lists the companies this login can see (to pick one when connecting).
    ///
    /// # Errors
    /// Provider failure.
    pub async fn companies(&self) -> Result<Vec<Company>, ProviderError> {
        let no_company = Self {
            company_id: None,
            ..self.clone()
        };
        let v = no_company
            .send(self.http.get(no_company.url("Company/Get", &[])?))
            .await?;
        Ok(v.get("Results")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|c| {
                Some(Company {
                    id: c
                        .get("ID")
                        .map(|i| i.to_string().trim_matches('"').to_string())?,
                    name: str_field(c, "Name").unwrap_or_default(),
                })
            })
            .collect())
    }

    async fn company_name(&self) -> Result<String, ProviderError> {
        let list = self.companies().await?;
        let id = self.company_id.as_deref();
        list.into_iter()
            .find(|c| Some(c.id.as_str()) == id || id.is_none())
            .map(|c| c.name)
            .ok_or_else(|| ProviderError::Auth("That Sage company isn't on this login.".into()))
    }

    async fn customers(&self) -> Result<Vec<ExtCustomer>, ProviderError> {
        Ok(self
            .get_all("Customer/Get", None)
            .await?
            .iter()
            .filter_map(|c| {
                Some(ExtCustomer {
                    ext_ref: c.get("ID")?.to_string().trim_matches('"').to_string(),
                    code: None,
                    name: str_field(c, "Name")?,
                    vat_number: str_field(c, "TaxReference"),
                    email: str_field(c, "Email"),
                    phone: str_field(c, "Mobile").or_else(|| str_field(c, "Telephone")),
                    balance_cents: c.get("Balance").and_then(json_cents),
                    overdue_cents: None,
                    credit_limit_cents: c.get("CreditLimit").and_then(json_cents),
                    active: c.get("Active").and_then(Value::as_bool).unwrap_or(true),
                })
            })
            .collect())
    }

    async fn items(&self) -> Result<Vec<ExtItem>, ProviderError> {
        Ok(self
            .get_all("Item/Get", None)
            .await?
            .iter()
            .filter_map(|i| {
                Some(ExtItem {
                    ext_ref: i.get("ID")?.to_string().trim_matches('"').to_string(),
                    code: str_field(i, "Code")?,
                    description: str_field(i, "Description").unwrap_or_default(),
                    price_excl_vat_cents: i.get("PriceExclusive").and_then(json_cents),
                    on_hand: i
                        .get("QuantityOnHand")
                        .and_then(json_cents)
                        .map(|c| c / 100),
                    active: i.get("Active").and_then(Value::as_bool).unwrap_or(true),
                })
            })
            .collect())
    }

    /// `kind` is "SalesOrder" or "TaxInvoice". Looks for our reference first, so a retry
    /// after a timeout never makes a second document.
    async fn save_document(&self, kind: &str, doc: &SalesDoc) -> Result<Written, ProviderError> {
        let reference = doc.reference.replace('\'', "");
        let existing = self
            .get_all(
                &format!("{kind}/Get"),
                Some(&format!("Reference eq '{reference}'")),
            )
            .await?;
        if let Some(found) = existing.first() {
            return Ok(sage_written(found));
        }
        let lines: Vec<Value> = doc
            .lines
            .iter()
            .map(|l| {
                let mut line = json!({
                    "LineType": 0,
                    "Description": l.description,
                    "Quantity": l.qty,
                    "UnitPriceExclusive": wire_amount(l.unit_price_excl_vat_cents),
                });
                if let Some(r) = &l.item_ref {
                    line["SelectionId"] = r.parse::<i64>().map_or_else(|_| json!(r), |n| json!(n));
                }
                if let Some(t) = self.tax_type_id.filter(|_| l.vat_rate_bp > 0) {
                    line["TaxTypeId"] = json!(t);
                }
                line
            })
            .collect();
        let customer = doc
            .customer_ref
            .parse::<i64>()
            .map_or_else(|_| json!(doc.customer_ref), |n| json!(n));
        let body = json!({
            "CustomerId": customer,
            "Date": doc.date.format("%Y-%m-%d").to_string(),
            "Reference": reference,
            "Lines": lines,
        });
        let v = self
            .send(
                self.http
                    .post(self.url(&format!("{kind}/Save"), &[])?)
                    .json(&body),
            )
            .await?;
        Ok(sage_written(&v))
    }
}

fn sage_written(v: &Value) -> Written {
    Written {
        ext_ref: v
            .get("ID")
            .map(|i| i.to_string().trim_matches('"').to_string())
            .unwrap_or_default(),
        number: str_field(v, "DocumentNumber"),
        total_incl_vat_cents: v.get("Total").and_then(json_cents),
    }
}

// ---------- Xero ----------

pub const XERO_AUTHORIZE_URL: &str = "https://login.xero.com/identity/connect/authorize";
pub const XERO_TOKEN_URL: &str = "https://identity.xero.com/connect/token";
pub const XERO_API_URL: &str = "https://api.xero.com";
/// Granular scopes (apps created after 2 March 2026 can't use the old broad ones).
pub const XERO_SCOPES: &str = "openid profile email offline_access accounting.contacts accounting.settings accounting.invoices";

/// OAuth app settings (from XERO_CLIENT_ID / XERO_CLIENT_SECRET).
#[derive(Debug, Clone)]
pub struct XeroApp {
    pub client_id: String,
    pub client_secret: String,
    pub token_url: String,
    pub api_url: String,
    pub http: reqwest::Client,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XeroTokens {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in_secs: i64,
}

impl XeroApp {
    #[must_use]
    pub fn new(client_id: &str, client_secret: &str) -> Self {
        Self {
            client_id: client_id.into(),
            client_secret: client_secret.into(),
            token_url: XERO_TOKEN_URL.into(),
            api_url: XERO_API_URL.into(),
            http: http_client(),
        }
    }

    /// Where to send the browser to connect a Xero organisation.
    #[must_use]
    pub fn authorize_url(&self, redirect_uri: &str, state: &str) -> String {
        let Ok(mut u) = reqwest::Url::parse(XERO_AUTHORIZE_URL) else {
            return String::new();
        };
        u.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &self.client_id)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("scope", XERO_SCOPES)
            .append_pair("state", state);
        u.to_string()
    }

    async fn token(&self, form: &[(&str, &str)]) -> Result<XeroTokens, ProviderError> {
        let res = self
            .http
            .post(&self.token_url)
            .basic_auth(&self.client_id, Some(&self.client_secret))
            .form(form)
            .send()
            .await
            .map_err(|e| ProviderError::from_reqwest(&e))?;
        let status = res.status();
        let body = res.text().await.unwrap_or_default();
        if status == reqwest::StatusCode::BAD_REQUEST || status == reqwest::StatusCode::UNAUTHORIZED
        {
            return Err(ProviderError::Auth(format!(
                "Xero refused the connection: {}",
                body.chars().take(200).collect::<String>()
            )));
        }
        if !status.is_success() {
            return Err(ProviderError::from_status(status, &body));
        }
        let v: Value =
            serde_json::from_str(&body).map_err(|e| ProviderError::Permanent(e.to_string()))?;
        Ok(XeroTokens {
            access_token: str_field(&v, "access_token")
                .ok_or_else(|| ProviderError::Permanent("no access_token".into()))?,
            refresh_token: str_field(&v, "refresh_token")
                .ok_or_else(|| ProviderError::Permanent("no refresh_token".into()))?,
            expires_in_secs: v.get("expires_in").and_then(Value::as_i64).unwrap_or(1800),
        })
    }

    /// Swaps the code from the redirect for tokens.
    ///
    /// # Errors
    /// Provider failure.
    pub async fn exchange_code(
        &self,
        code: &str,
        redirect_uri: &str,
    ) -> Result<XeroTokens, ProviderError> {
        self.token(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", redirect_uri),
        ])
        .await
    }

    /// New access token. Xero rotates the refresh token: save the new one straight away.
    ///
    /// # Errors
    /// Provider failure (`Auth` when the business must connect again).
    pub async fn refresh(&self, refresh_token: &str) -> Result<XeroTokens, ProviderError> {
        self.token(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
        ])
        .await
    }

    /// The organisations the token can reach: (tenant id, name).
    ///
    /// # Errors
    /// Provider failure.
    pub async fn connections(
        &self,
        access_token: &str,
    ) -> Result<Vec<(String, String)>, ProviderError> {
        let res = self
            .http
            .get(format!("{}/connections", self.api_url))
            .bearer_auth(access_token)
            .send()
            .await
            .map_err(|e| ProviderError::from_reqwest(&e))?;
        let status = res.status();
        let body = res.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(ProviderError::from_status(status, &body));
        }
        let v: Value =
            serde_json::from_str(&body).map_err(|e| ProviderError::Permanent(e.to_string()))?;
        Ok(v.as_array()
            .into_iter()
            .flatten()
            .filter(|c| {
                c.get("tenantType")
                    .and_then(Value::as_str)
                    .is_none_or(|t| t == "ORGANISATION")
            })
            .filter_map(|c| {
                Some((
                    str_field(c, "tenantId")?,
                    str_field(c, "tenantName").unwrap_or_default(),
                ))
            })
            .collect())
    }
}

/// A connected Xero organisation.
#[derive(Debug, Clone)]
pub struct Xero {
    pub api_url: String,
    pub access_token: String,
    pub tenant_id: String,
    pub tenant_name: Option<String>,
    /// Xero tax type for 15% sales (South African organisations: OUTPUT).
    pub tax_type: String,
    /// Revenue account for invoice lines.
    pub sales_account: String,
    pub http: reqwest::Client,
}

impl Xero {
    fn api(&self, path: &str) -> String {
        format!("{}/api.xro/2.0/{path}", self.api_url.trim_end_matches('/'))
    }

    async fn send(&self, req: reqwest::RequestBuilder) -> Result<Value, ProviderError> {
        let res = req
            .bearer_auth(&self.access_token)
            .header("xero-tenant-id", &self.tenant_id)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|e| ProviderError::from_reqwest(&e))?;
        let status = res.status();
        let body = res.text().await.unwrap_or_default();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(ProviderError::Auth(format!(
                "Xero refused the request (HTTP {status})"
            )));
        }
        if !status.is_success() {
            return Err(ProviderError::from_status(status, &body));
        }
        serde_json::from_str(&body)
            .map_err(|e| ProviderError::Permanent(format!("Xero sent bad JSON: {e}")))
    }

    async fn customers(&self) -> Result<Vec<ExtCustomer>, ProviderError> {
        let mut out = Vec::new();
        for page in 1..=1000 {
            let v = self
                .send(self.http.get(self.api("Contacts")).query(&[
                    ("where", "IsCustomer==true".to_string()),
                    ("page", page.to_string()),
                    ("pageSize", "100".to_string()),
                ]))
                .await?;
            let list = v
                .get("Contacts")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let n = list.len();
            out.extend(list.iter().filter_map(xero_customer));
            if n < 100 {
                break;
            }
        }
        Ok(out)
    }

    async fn items(&self) -> Result<Vec<ExtItem>, ProviderError> {
        let v = self.send(self.http.get(self.api("Items"))).await?;
        Ok(v.get("Items")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|i| i.get("IsSold").and_then(Value::as_bool).unwrap_or(true))
            .filter_map(|i| {
                Some(ExtItem {
                    ext_ref: str_field(i, "ItemID")?,
                    code: str_field(i, "Code")?,
                    description: str_field(i, "Name")
                        .or_else(|| str_field(i, "Description"))
                        .unwrap_or_default(),
                    price_excl_vat_cents: i
                        .get("SalesDetails")
                        .and_then(|s| s.get("UnitPrice"))
                        .and_then(json_cents),
                    on_hand: i
                        .get("QuantityOnHand")
                        .and_then(json_cents)
                        .map(|c| c / 100),
                    active: true,
                })
            })
            .collect())
    }

    /// Creates the invoice (or moves `existing` to `status`). The idempotency key is derived
    /// from our reference and the status, so a retry never makes a second invoice.
    async fn save_invoice(
        &self,
        doc: &SalesDoc,
        existing: Option<&str>,
        status: &str,
    ) -> Result<Written, ProviderError> {
        let mut invoice = json!({
            "Type": "ACCREC",
            "Contact": { "ContactID": doc.customer_ref },
            "Date": doc.date.format("%Y-%m-%d").to_string(),
            "DueDate": doc.date.format("%Y-%m-%d").to_string(),
            "Reference": doc.reference,
            "Status": status,
            "LineAmountTypes": "Exclusive",
            "LineItems": doc.lines.iter().map(|l| {
                let mut line = json!({
                    "Description": l.description,
                    "Quantity": l.qty,
                    "UnitAmount": wire_amount(l.unit_price_excl_vat_cents),
                    "TaxType": if l.vat_rate_bp > 0 { self.tax_type.as_str() } else { "ZERORATEDOUTPUT" },
                    "AccountCode": self.sales_account,
                });
                if !l.code.is_empty() {
                    line["ItemCode"] = json!(l.code);
                }
                line
            }).collect::<Vec<_>>(),
        });
        if let Some(id) = existing {
            invoice["InvoiceID"] = json!(id);
        }
        let key = format!("voxen-{}-{}", doc.reference, status.to_lowercase());
        let v = self
            .send(
                self.http
                    .post(self.api("Invoices"))
                    .header("Idempotency-Key", key)
                    .json(&json!({ "Invoices": [invoice] })),
            )
            .await?;
        let inv = v
            .get("Invoices")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .ok_or_else(|| ProviderError::Permanent("Xero returned no invoice".into()))?;
        if inv.get("HasErrors").and_then(Value::as_bool) == Some(true) {
            let msgs: Vec<String> = inv
                .get("ValidationErrors")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|e| str_field(e, "Message"))
                .collect();
            return Err(ProviderError::Permanent(format!(
                "Xero: {}",
                msgs.join("; ")
            )));
        }
        Ok(Written {
            ext_ref: str_field(inv, "InvoiceID").unwrap_or_default(),
            number: str_field(inv, "InvoiceNumber"),
            total_incl_vat_cents: inv.get("Total").and_then(json_cents),
        })
    }
}

fn xero_customer(c: &Value) -> Option<ExtCustomer> {
    let phone = c
        .get("Phones")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|p| {
            matches!(
                p.get("PhoneType").and_then(Value::as_str),
                Some("MOBILE" | "DEFAULT")
            )
        })
        .find_map(|p| {
            let number = str_field(p, "PhoneNumber")?;
            let area = str_field(p, "PhoneAreaCode").unwrap_or_default();
            let country = str_field(p, "PhoneCountryCode").unwrap_or_default();
            Some(if country.is_empty() {
                format!("{area}{number}")
            } else {
                format!("+{}{area}{number}", country.trim_start_matches('+'))
            })
        });
    let ar = c.get("Balances").and_then(|b| b.get("AccountsReceivable"));
    Some(ExtCustomer {
        ext_ref: str_field(c, "ContactID")?,
        code: str_field(c, "AccountNumber"),
        name: str_field(c, "Name")?,
        vat_number: str_field(c, "TaxNumber"),
        email: str_field(c, "EmailAddress"),
        phone,
        balance_cents: ar.and_then(|a| a.get("Outstanding")).and_then(json_cents),
        overdue_cents: ar.and_then(|a| a.get("Overdue")).and_then(json_cents),
        credit_limit_cents: None,
        active: c.get("ContactStatus").and_then(Value::as_str) != Some("ARCHIVED"),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use wiremock::matchers::{body_partial_json, header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn decimals_round_trip_exactly() {
        assert_eq!(cents_to_decimal(123_456), "1234.56");
        assert_eq!(cents_to_decimal(-5), "-0.05");
        assert_eq!(decimal_to_cents("1234.56"), Some(123_456));
        assert_eq!(decimal_to_cents("12.3"), Some(1230));
        assert_eq!(decimal_to_cents("12"), Some(1200));
        assert_eq!(decimal_to_cents("0.005"), Some(1));
        assert_eq!(decimal_to_cents("0.0049"), Some(0));
        assert_eq!(decimal_to_cents("-2.345"), Some(-235));
        assert_eq!(decimal_to_cents("abc"), None);
        assert_eq!(decimal_to_cents(""), None);
        assert_eq!(json_cents(&json!(45.99)), Some(4599));
        assert_eq!(wire_amount(4599), json!(45.99));
        for c in [0_i64, 1, 99, 4599, 123_456_789] {
            assert_eq!(json_cents(&wire_amount(c)), Some(c));
        }
    }

    fn doc() -> SalesDoc {
        SalesDoc {
            reference: "VX-00042".into(),
            date: NaiveDate::from_ymd_opt(2026, 12, 19).unwrap(),
            customer_ref: "cust-1".into(),
            lines: vec![DocLine {
                item_ref: Some("item-1".into()),
                code: "MZ1001".into(),
                description: "Coca-Cola 2L".into(),
                qty: 3,
                unit_price_excl_vat_cents: 1_999,
                vat_rate_bp: 1500,
            }],
            total_incl_vat_cents: 6_897,
        }
    }

    fn xero(server: &MockServer) -> Xero {
        Xero {
            api_url: server.uri(),
            access_token: "tok".into(),
            tenant_id: "tenant-1".into(),
            tenant_name: Some("Demo Company (ZA)".into()),
            tax_type: "OUTPUT".into(),
            sales_account: "200".into(),
            http: http_client(),
        }
    }

    #[tokio::test]
    async fn xero_reads_customers_and_items() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api.xro/2.0/Contacts"))
            .and(header("xero-tenant-id", "tenant-1"))
            .and(query_param("page", "1"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(include_str!("../tests/fixtures/xero_contacts.json")),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api.xro/2.0/Items"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(include_str!("../tests/fixtures/xero_items.json")),
            )
            .mount(&server)
            .await;
        let x = Accounting::Xero(xero(&server));
        let customers = x.customers().await.unwrap();
        assert_eq!(customers.len(), 2);
        assert_eq!(customers[0].code.as_deref(), Some("SPAZ001"));
        assert_eq!(customers[0].phone.as_deref(), Some("+27821234567"));
        assert_eq!(customers[0].balance_cents, Some(1_250_050));
        assert_eq!(customers[0].overdue_cents, Some(20_000));
        assert!(!customers[1].active);
        let items = x.items().await.unwrap();
        assert_eq!(items.len(), 1, "items not sold are skipped");
        assert_eq!(items[0].price_excl_vat_cents, Some(1_999));
        assert_eq!(items[0].on_hand, Some(48));
    }

    #[tokio::test]
    async fn xero_invoice_sends_idempotency_key_and_reads_errors() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api.xro/2.0/Invoices"))
            .and(header("Idempotency-Key", "voxen-VX-00042-draft"))
            .and(body_partial_json(json!({"Invoices": [{"Type": "ACCREC", "Status": "DRAFT", "Reference": "VX-00042", "LineAmountTypes": "Exclusive",
                "LineItems": [{"ItemCode": "MZ1001", "Quantity": 3, "UnitAmount": 19.99, "TaxType": "OUTPUT", "AccountCode": "200"}]}]})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"Invoices": [{"InvoiceID": "inv-1", "InvoiceNumber": "INV-0007", "Total": 68.97, "HasErrors": false}]})))
            .mount(&server)
            .await;
        let w = Accounting::Xero(xero(&server))
            .push_order(&doc())
            .await
            .unwrap();
        assert_eq!(w.ext_ref, "inv-1");
        assert_eq!(w.number.as_deref(), Some("INV-0007"));
        assert_eq!(w.total_incl_vat_cents, Some(6_897));

        let server2 = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api.xro/2.0/Invoices"))
            .and(body_partial_json(json!({"Invoices": [{"InvoiceID": "inv-1", "Status": "AUTHORISED"}]})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"Invoices": [{"HasErrors": true, "ValidationErrors": [{"Message": "Account code '200' is not a valid code"}]}]})))
            .mount(&server2)
            .await;
        let err = Accounting::Xero(xero(&server2))
            .invoice(&doc(), Some("inv-1"))
            .await
            .unwrap_err();
        assert!(
            matches!(err, ProviderError::Permanent(ref m) if m.contains("Account code")),
            "{err}"
        );
    }

    #[tokio::test]
    async fn xero_errors_are_classified() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api.xro/2.0/Items"))
            .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "30"))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api.xro/2.0/Contacts"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        let x = Accounting::Xero(xero(&server));
        assert!(x.items().await.unwrap_err().is_temporary());
        assert!(matches!(
            x.customers().await.unwrap_err(),
            ProviderError::Auth(_)
        ));
    }

    #[tokio::test]
    async fn xero_oauth_token_and_connections() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/connect/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({"access_token": "a1", "refresh_token": "r2", "expires_in": 1800}),
            ))
            .mount(&server)
            .await;
        Mock::given(method("GET")).and(path("/connections"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!([{"tenantId": "t-1", "tenantName": "Demo Company (ZA)", "tenantType": "ORGANISATION"}])))
            .mount(&server).await;
        let app = XeroApp {
            token_url: format!("{}/connect/token", server.uri()),
            api_url: server.uri(),
            ..XeroApp::new("id", "secret")
        };
        let t = app.refresh("r1").await.unwrap();
        assert_eq!(t.refresh_token, "r2");
        let c = app.connections(&t.access_token).await.unwrap();
        assert_eq!(
            c,
            vec![("t-1".to_string(), "Demo Company (ZA)".to_string())]
        );
        let url = app.authorize_url("http://localhost:8080/oauth/xero/callback", "st8");
        assert!(
            url.contains("state=st8")
                && url.contains("offline_access")
                && url.contains("accounting.invoices")
        );
    }

    fn sage(server: &MockServer) -> SageZa {
        SageZa {
            base_url: server.uri(),
            tax_type_id: Some(1),
            ..SageZa::new("key", "owner@biz.co.za", "pw", Some("123".into()))
        }
    }

    #[tokio::test]
    async fn sage_reads_and_pages() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/Customer/Get"))
            .and(query_param("apikey", "key"))
            .and(query_param("companyid", "123"))
            .and(header("authorization", "Basic b3duZXJAYml6LmNvLnphOnB3"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(include_str!("../tests/fixtures/sage_customers.json")),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/Item/Get"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_string(include_str!("../tests/fixtures/sage_items.json")),
            )
            .mount(&server)
            .await;
        let s = Accounting::Sage(sage(&server));
        let c = s.customers().await.unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].ext_ref, "5001");
        assert_eq!(c[0].credit_limit_cents, Some(2_500_000));
        assert_eq!(c[0].phone.as_deref(), Some("0821234567"));
        let i = s.items().await.unwrap();
        assert_eq!(i[0].code, "MZ1001");
        assert_eq!(i[0].price_excl_vat_cents, Some(1_999));
        assert_eq!(i[0].on_hand, Some(48));
    }

    #[tokio::test]
    async fn sage_does_not_save_twice() {
        let server = MockServer::start().await;
        // Already there: found by reference, no Save call.
        Mock::given(method("GET")).and(path("/SalesOrder/Get"))
            .and(query_param("$filter", "Reference eq 'VX-00042'"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"TotalResults": 1, "ReturnedResults": 1, "Results": [{"ID": 77, "DocumentNumber": "SO0001", "Total": 68.97}]})))
            .mount(&server).await;
        Mock::given(method("POST"))
            .and(path("/SalesOrder/Save"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&server)
            .await;
        let w = Accounting::Sage(sage(&server))
            .push_order(&doc())
            .await
            .unwrap();
        assert_eq!(w.ext_ref, "77");
        assert_eq!(w.number.as_deref(), Some("SO0001"));

        let server2 = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/TaxInvoice/Get"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"TotalResults": 0, "ReturnedResults": 0, "Results": []})),
            )
            .mount(&server2)
            .await;
        Mock::given(method("POST")).and(path("/TaxInvoice/Save"))
            .and(body_partial_json(json!({"CustomerId": "cust-1", "Reference": "VX-00042", "Lines": [{"Quantity": 3, "UnitPriceExclusive": 19.99, "TaxTypeId": 1, "SelectionId": "item-1"}]})))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"ID": 900, "DocumentNumber": "INV0042", "Total": 68.97})))
            .expect(1)
            .mount(&server2).await;
        let w = Accounting::Sage(sage(&server2))
            .invoice(&doc(), None)
            .await
            .unwrap();
        assert_eq!(w.number.as_deref(), Some("INV0042"));
    }

    #[tokio::test]
    async fn sage_wrong_login_is_auth_error() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/Company/Get"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        let err = Accounting::Sage(sage(&server))
            .company_name()
            .await
            .unwrap_err();
        assert!(matches!(err, ProviderError::Auth(_)));
    }

    #[test]
    fn fake_records_each_document_once_and_can_go_down() {
        let f = FakeAccounting::with_sample_data();
        let a = Accounting::Fake(f.clone());
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        rt.block_on(async {
            a.push_order(&doc()).await.unwrap();
            a.push_order(&doc()).await.unwrap();
            assert_eq!(f.lock().written.len(), 1);
            f.lock().down = true;
            assert!(a.items().await.unwrap_err().is_temporary());
        });
    }
}
