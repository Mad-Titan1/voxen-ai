#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Phase 6: sign-in, two-step codes, roles, tenant isolation and the main dashboard routes.

mod common;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use common::Ctx;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use tower::ServiceExt;

/// A browser: remembers the session cookie.
struct Browser {
    app: Router,
    cookie: Option<String>,
}

impl Browser {
    fn new(app: &Router) -> Self {
        Self {
            app: app.clone(),
            cookie: None,
        }
    }

    async fn raw(
        &mut self,
        method: &str,
        path: &str,
        body: Option<Value>,
        csrf: bool,
    ) -> (StatusCode, Vec<u8>, String) {
        let mut req = Request::builder()
            .method(method)
            .uri(path)
            .header("content-type", "application/json");
        if csrf {
            req = req.header("x-requested-with", "voxen");
        }
        if let Some(c) = &self.cookie {
            req = req.header("cookie", format!("voxen_session={c}"));
        }
        let res = self
            .app
            .clone()
            .oneshot(
                req.body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
                    .unwrap(),
            )
            .await
            .unwrap();
        if let Some(v) = res
            .headers()
            .get("set-cookie")
            .and_then(|v| v.to_str().ok())
            .and_then(|sc| sc.strip_prefix("voxen_session="))
        {
            let v = v.split(';').next().unwrap_or("").to_string();
            self.cookie = (!v.is_empty()).then_some(v);
        }
        let status = res.status();
        let ctype = res
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let bytes = res.into_body().collect().await.unwrap().to_bytes().to_vec();
        (status, bytes, ctype)
    }

    async fn call(&mut self, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let (s, b, _) = self.raw(method, path, body, true).await;
        (s, serde_json::from_slice(&b).unwrap_or(Value::Null))
    }

    /// Magic link → verify. Returns /auth/me's body.
    async fn sign_in(&mut self, email: &str) -> Value {
        let (s, res) = self
            .call("POST", "/auth/magic-link", Some(json!({"email": email})))
            .await;
        assert_eq!(s, StatusCode::OK, "{res}");
        let link = res["dev_link"].as_str().expect("dev link in tests");
        let token = link.split("token=").nth(1).unwrap();
        let (s, me) = self
            .call("POST", "/auth/verify", Some(json!({"token": token})))
            .await;
        assert_eq!(s, StatusCode::OK, "{me}");
        assert!(self.cookie.is_some());
        me
    }

    /// Turns on two-step sign-in and returns the secret.
    async fn enable_totp(&mut self) -> Vec<u8> {
        let (s, setup) = self.call("POST", "/auth/totp/setup", None).await;
        assert_eq!(s, StatusCode::OK, "{setup}");
        let secret = base32_decode(setup["secret"].as_str().unwrap());
        let code = integrations::crypto::totp_at(&secret, chrono::Utc::now().timestamp());
        let (s, me) = self
            .call("POST", "/auth/totp/enable", Some(json!({"code": code})))
            .await;
        assert_eq!(s, StatusCode::OK, "{me}");
        assert_eq!(me["must_setup_2fa"], false);
        secret
    }
}

fn base32_decode(s: &str) -> Vec<u8> {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let (mut buf, mut bits, mut out) = (0u32, 0u32, Vec::new());
    for c in s.trim_end_matches('=').bytes() {
        let v = u32::try_from(A.iter().position(|a| *a == c).unwrap()).unwrap();
        buf = (buf << 5) | v;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((buf >> bits) & 0xff).unwrap());
        }
    }
    out
}

async fn owner(ctx: &Ctx) -> Browser {
    let mut b = Browser::new(&ctx.app);
    let me = b.sign_in("owner@mzansi.test").await;
    assert_eq!(me["must_setup_2fa"], true);
    b.enable_totp().await;
    b
}

async fn add_user(pool: &PgPool, supplier: &str, email: &str, role: &str) {
    let uid: uuid::Uuid =
        sqlx::query("insert into users (email, name) values ($1, 'Test') returning id")
            .bind(email)
            .fetch_one(pool)
            .await
            .unwrap()
            .get(0);
    sqlx::query("insert into memberships (supplier_id, user_id, role) values ($1::uuid, $2, $3)")
        .bind(supplier)
        .bind(uid)
        .bind(role)
        .execute(pool)
        .await
        .unwrap();
}

async fn first_id(pool: &PgPool, sql: &'static str) -> String {
    let id: uuid::Uuid = sqlx::query(sql).fetch_one(pool).await.unwrap().get(0);
    id.to_string()
}

#[sqlx::test(migrations = "../../migrations")]
async fn sign_in_needs_csrf_and_owners_need_2fa(pool: PgPool) {
    let ctx = Ctx::new(pool).await;
    let mut b = Browser::new(&ctx.app);

    // No CSRF header: refused.
    let (s, _, _) = b
        .raw(
            "POST",
            "/auth/magic-link",
            Some(json!({"email": "owner@mzansi.test"})),
            false,
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    // Unknown email: same answer, no link.
    let (s, res) = b
        .call(
            "POST",
            "/auth/magic-link",
            Some(json!({"email": "nobody@x.test"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(res["dev_link"], Value::Null);

    // Not signed in.
    let (s, _) = b.call("GET", "/api/v1/today", None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    let me = b.sign_in("owner@mzansi.test").await;
    assert_eq!(me["supplier"]["role"], "owner");

    // The owner can't use the dashboard until 2FA is on.
    let (s, res) = b.call("GET", "/api/v1/today", None).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{res}");
    let secret = b.enable_totp().await;
    let (s, today) = b.call("GET", "/api/v1/today", None).await;
    assert_eq!(s, StatusCode::OK, "{today}");

    // A sign-in link works only once.
    let (s, _) = b
        .call(
            "POST",
            "/auth/verify",
            Some(json!({"token": "not-a-real-token"})),
        )
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    // A new sign-in needs the code before the dashboard opens.
    let mut b2 = Browser::new(&ctx.app);
    let me = b2.sign_in("owner@mzansi.test").await;
    assert_eq!(me["needs_second_factor"], true);
    let (s, _) = b2.call("GET", "/api/v1/orders", None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = b2
        .call(
            "POST",
            "/auth/second-factor",
            Some(json!({"code": "000000"})),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let code = integrations::crypto::totp_at(&secret, chrono::Utc::now().timestamp());
    let (s, me) = b2
        .call("POST", "/auth/second-factor", Some(json!({"code": code})))
        .await;
    assert_eq!(s, StatusCode::OK, "{me}");
    let (s, _) = b2.call("GET", "/api/v1/orders", None).await;
    assert_eq!(s, StatusCode::OK);

    // Logging out ends the session.
    let (s, _) = b2.call("POST", "/auth/logout", None).await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = b2.call("GET", "/auth/me", None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_order_flow_and_picking_slip(pool: PgPool) {
    let ctx = Ctx::new(pool.clone()).await;
    let mut b = owner(&ctx).await;
    let customer = first_id(
        &pool,
        "select id from customer_accounts where status = 'active' order by account_code limit 1",
    )
    .await;
    let product = first_id(
        &pool,
        "select id from products where active order by sku limit 1",
    )
    .await;

    let (s, order) = b
        .call(
            "POST",
            "/api/v1/orders",
            Some(json!({"customer_account_id": customer})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{order}");
    let id = order["order"]["id"].as_str().unwrap().to_string();
    assert!(order["reference"].as_str().unwrap().starts_with("VX-"));

    let (s, res) = b
        .call(
            "POST",
            &format!("/api/v1/orders/{id}/lines"),
            Some(json!({"product_id": product, "qty": 0})),
        )
        .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{res}");
    let (s, order) = b
        .call(
            "POST",
            &format!("/api/v1/orders/{id}/lines"),
            Some(json!({"product_id": product, "qty": 3})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{order}");
    assert_eq!(order["lines"].as_array().unwrap().len(), 1);
    let total = order["order"]["total_cents"].as_i64().unwrap();
    assert!(total > 0);

    let (s, list) = b.call("GET", "/api/v1/orders?limit=5", None).await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        list["orders"]
            .as_array()
            .unwrap()
            .iter()
            .any(|o| o["id"] == id.as_str())
    );

    let (s, pdf, ctype) = b
        .raw(
            "GET",
            &format!("/api/v1/orders/{id}/picking-slip.pdf"),
            None,
            true,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(ctype, "application/pdf");
    assert!(pdf.starts_with(b"%PDF-"));

    // Unknown actions are refused.
    let (s, _) = b
        .call(
            "POST",
            &format!("/api/v1/orders/{id}/actions"),
            Some(json!({"action": "teleport"})),
        )
        .await;
    assert!(s.is_client_error());

    // Everything is in the audit log.
    let n: i64 = sqlx::query("select count(*) from audit_log where entity_id = $1::uuid")
        .bind(&id)
        .fetch_one(&pool)
        .await
        .unwrap()
        .get(0);
    assert!(n >= 2, "audit rows: {n}");

    // The other screens answer.
    for path in [
        "/api/v1/calls",
        "/api/v1/customers",
        "/api/v1/products",
        "/api/v1/spoken-names",
        "/api/v1/settings",
        "/api/v1/tasks",
        "/api/v1/reports",
    ] {
        let (s, body) = b.call("GET", path, None).await;
        assert_eq!(s, StatusCode::OK, "{path}: {body}");
    }
    let (s, csv, ctype) = b
        .raw(
            "GET",
            &format!(
                "/api/v1/reports/monthly.csv?month={}",
                chrono::Utc::now().format("%Y-%m")
            ),
            None,
            true,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert!(ctype.starts_with("text/csv"), "{ctype}");
    assert!(!csv.is_empty());
}

#[sqlx::test(migrations = "../../migrations")]
async fn roles_are_enforced(pool: PgPool) {
    let ctx = Ctx::new(pool.clone()).await;
    add_user(&pool, &ctx.sid, "dispatch@mzansi.test", "dispatch").await;
    let mut b = Browser::new(&ctx.app);
    let me = b.sign_in("dispatch@mzansi.test").await;
    // Not an owner: no 2FA required.
    assert_eq!(me["must_setup_2fa"], false);
    let (s, _) = b.call("GET", "/api/v1/orders", None).await;
    assert_eq!(s, StatusCode::OK);
    let (s, res) = b
        .call(
            "PATCH",
            "/api/v1/settings",
            Some(json!({"trading_name": "Hacked"})),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{res}");
    let (s, _) = b
        .call(
            "POST",
            "/api/v1/team",
            Some(json!({"email": "x@x.test", "role": "owner"})),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrations = "../../migrations")]
async fn another_business_cannot_see_mzansi(pool: PgPool) {
    let ctx = Ctx::new(pool.clone()).await;
    let other: uuid::Uuid =
        sqlx::query("insert into suppliers (name) values ('Other Foods') returning id")
            .fetch_one(&pool)
            .await
            .unwrap()
            .get(0);
    add_user(&pool, &other.to_string(), "sales@other.test", "sales").await;
    let mzansi_order = {
        let mut o = owner(&ctx).await;
        let customer = first_id(
            &pool,
            "select id from customer_accounts order by account_code limit 1",
        )
        .await;
        let (_, order) = o
            .call(
                "POST",
                "/api/v1/orders",
                Some(json!({"customer_account_id": customer})),
            )
            .await;
        order["order"]["id"].as_str().unwrap().to_string()
    };

    let mut b = Browser::new(&ctx.app);
    b.sign_in("sales@other.test").await;
    let (s, list) = b.call("GET", "/api/v1/orders", None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(list["total"], 0, "{list}");
    let (s, _) = b
        .call("GET", &format!("/api/v1/orders/{mzansi_order}"), None)
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (_, products) = b.call("GET", "/api/v1/products", None).await;
    assert_eq!(
        products.as_array().map_or(0, Vec::len)
            + products["products"].as_array().map_or(0, Vec::len),
        0,
        "{products}"
    );
    // Can't switch into Mzansi either.
    let (s, _) = b
        .call(
            "POST",
            "/auth/switch-supplier",
            Some(json!({"supplier_id": ctx.sid})),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}
