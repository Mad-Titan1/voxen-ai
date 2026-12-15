#![allow(clippy::unwrap_used, dead_code)]

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use tower::ServiceExt;

pub const TOKEN: &str = "test-token";
pub const CATALOGUE: &str = include_str!("../../../../../../seed/catalogue.json");

pub struct Ctx {
    pub app: Router,
    pub pool: PgPool,
    pub sid: String,
}

impl Ctx {
    pub async fn new(pool: PgPool) -> Self {
        db::seed::seed_mzansi(&pool, CATALOGUE, chrono::Utc::now())
            .await
            .unwrap();
        let app = server::router(server::AppState {
            pool: pool.clone(),
            app_name: "Voxen".into(),
            agent_service_token: TOKEN.into(),
        });
        Self {
            app,
            pool,
            sid: db::seed::MZANSI_SUPPLIER_ID.to_string(),
        }
    }

    pub async fn req(&self, method: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let req = Request::builder()
            .method(method)
            .uri(path)
            .header("authorization", format!("Bearer {TOKEN}"))
            .header("content-type", "application/json")
            .header("x-supplier-id", &self.sid);
        let res = self
            .app
            .clone()
            .oneshot(
                req.body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    /// Starts a call and returns (call_id, identify response).
    pub async fn start(&self, from: &str) -> (String, Value) {
        let (_, start) = self
            .req(
                "POST",
                "/agent/v1/calls/start",
                Some(json!({"to_e164": "+27100000001", "from_e164": from})),
            )
            .await;
        let call_id = start["call_id"].as_str().unwrap().to_string();
        let (_, who) = self
            .req(
                "POST",
                "/agent/v1/identify",
                Some(json!({"call_id": call_id, "from_e164": from})),
            )
            .await;
        (call_id, who)
    }

    pub async fn new_order(&self, call_id: &str, who: &Value) -> String {
        let body = json!({"call_id": call_id, "customer_account_id": who["customer_account_id"], "contact_id": who["contact_id"], "verified": who["verified"]});
        let (_, o) = self.req("POST", "/agent/v1/orders", Some(body)).await;
        o["order_id"].as_str().unwrap().to_string()
    }

    pub async fn product(&self, description: &str) -> String {
        let id: uuid::Uuid = sqlx::query("select id from products where description = $1")
            .bind(description)
            .fetch_one(&self.pool)
            .await
            .unwrap()
            .get(0);
        id.to_string()
    }

    pub async fn add(&self, order: &str, description: &str, qty: i32) -> Value {
        let pid = self.product(description).await;
        self.req(
            "POST",
            &format!("/agent/v1/orders/{order}/lines"),
            Some(json!({"product_id": pid, "qty": qty})),
        )
        .await
        .1
    }

    /// Phone of a verified contact whose account matches the SQL condition.
    pub async fn phone_where(&self, cond: &str) -> String {
        let sql = format!(
            "select c.phone_e164 from customer_contacts c join customer_accounts a on a.id = c.customer_account_id where {cond} order by c.phone_e164 limit 1"
        );
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .fetch_one(&self.pool)
            .await
            .unwrap()
            .get(0)
    }

    pub async fn set_setting(&self, key: &str, value: Value) {
        sqlx::query("update suppliers set settings = jsonb_set(settings, array[$1], $2) where id = $3::uuid")
            .bind(key)
            .bind(value)
            .bind(&self.sid)
            .execute(&self.pool)
            .await
            .unwrap();
    }
}
