#![allow(clippy::unwrap_used, clippy::expect_used)]
//! End-to-end order through the agent API, against the Mzansi Traders seed.

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use tower::ServiceExt;

const TOKEN: &str = "test-token";
const CATALOGUE: &str = include_str!("../../../../../seed/catalogue.json");

async fn app(pool: &PgPool) -> Router {
    db::seed::seed_mzansi(pool, CATALOGUE, chrono::Utc::now())
        .await
        .unwrap();
    server::router(server::AppState {
        pool: pool.clone(),
        app_name: "Voxen".into(),
        agent_service_token: TOKEN.into(),
    })
}

async fn call(
    app: &Router,
    method: &str,
    path: &str,
    supplier: Option<&str>,
    body: Option<Value>,
    token: &str,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json");
    if let Some(s) = supplier {
        req = req.header("x-supplier-id", s);
    }
    let res = app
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

/// A verified contact on an account customer with no overdue amount and plenty of credit.
async fn good_customer_phone(pool: &PgPool) -> String {
    sqlx::query(
        "select c.phone_e164 from customer_contacts c join customer_accounts a on a.id = c.customer_account_id
         where a.payment_type = 'account' and a.overdue_cents = 0 and a.credit_limit_cents - a.balance_cents > 500000 and c.whatsapp_opt_in
         order by c.phone_e164 limit 1",
    )
    .fetch_one(pool)
    .await
    .unwrap()
    .get(0)
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn full_english_order(pool: PgPool) {
    let app = app(&pool).await;
    let phone = good_customer_phone(&pool).await;

    let (s, start) = call(
        &app,
        "POST",
        "/agent/v1/calls/start",
        None,
        Some(json!({"to_e164": "+27100000001", "from_e164": phone})),
        TOKEN,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{start}");
    assert!(
        start["greeting"]
            .as_str()
            .unwrap()
            .contains("AI order assistant")
    );
    assert!(start["greeting"].as_str().unwrap().contains("recorded"));
    let sid = start["supplier_id"].as_str().unwrap().to_string();
    let call_id = start["call_id"].as_str().unwrap().to_string();

    let (_, who) = call(
        &app,
        "POST",
        "/agent/v1/identify",
        Some(&sid),
        Some(json!({"call_id": call_id, "from_e164": phone})),
        TOKEN,
    )
    .await;
    assert_eq!(who["found"], true);
    assert_eq!(who["verified"], true);
    let account = who["customer_account_id"].as_str().unwrap().to_string();

    let (_, order) = call(
        &app,
        "POST",
        "/agent/v1/orders",
        Some(&sid),
        Some(json!({"call_id": call_id, "customer_account_id": account, "contact_id": who["contact_id"], "verified": true})),
        TOKEN,
    )
    .await;
    let order_id = order["order_id"].as_str().unwrap().to_string();

    let mut added = 0;
    for (spoken, qty) in [
        ("coke two litre", 2),
        ("iwisa ten kilo", 3),
        ("sunlight liquid seven fifty", 4),
    ] {
        let (_, found) = call(
            &app,
            "POST",
            "/agent/v1/products/search",
            Some(&sid),
            Some(json!({"query": spoken, "customer_account_id": account})),
            TOKEN,
        )
        .await;
        assert!(
            !found["matches"].as_array().unwrap().is_empty(),
            "no match for {spoken}: {found}"
        );
        let top = &found["matches"][0];
        let (s, line) = call(
            &app,
            "POST",
            &format!("/agent/v1/orders/{order_id}/lines"),
            Some(&sid),
            Some(json!({"product_id": top["product_id"], "qty": qty, "spoken_text": spoken, "match_confidence": top["confidence"]})),
            TOKEN,
        )
        .await;
        assert_eq!(s, StatusCode::OK, "{line}");
        if line["added"] == true {
            added += 1;
        }
    }
    assert!(added >= 2, "expected most lines in stock");

    let (_, summary) = call(
        &app,
        "GET",
        &format!("/agent/v1/orders/{order_id}/summary"),
        Some(&sid),
        None,
        TOKEN,
    )
    .await;
    let lines = summary["lines"].as_array().unwrap();
    assert_eq!(lines.len(), added);
    // The API's total must equal the domain calculation from the stored lines.
    let sub: i64 = lines
        .iter()
        .map(|l| l["line_total_excl_vat_cents"].as_i64().unwrap())
        .sum();
    assert_eq!(summary["subtotal_excl_vat_cents"].as_i64().unwrap(), sub);
    assert_eq!(
        summary["total_incl_vat_cents"].as_i64().unwrap(),
        sub + summary["vat_cents"].as_i64().unwrap()
    );
    assert!(summary["say"].as_str().unwrap().contains("including VAT"));

    let (s, submitted) = call(
        &app,
        "POST",
        &format!("/agent/v1/orders/{order_id}/submit"),
        Some(&sid),
        None,
        TOKEN,
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{submitted}");
    assert_eq!(submitted["status"], "awaiting_confirmation", "{submitted}");
    assert_eq!(submitted["confirmation_channel"], "whatsapp");
    assert!(submitted["delivery_date"].is_string());

    // A second submit is refused; the order can't be edited any more.
    let (s, _) = call(
        &app,
        "POST",
        &format!("/agent/v1/orders/{order_id}/submit"),
        Some(&sid),
        None,
        TOKEN,
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);

    let (s, _) = call(
        &app,
        "POST",
        &format!("/agent/v1/calls/{call_id}/turns"),
        Some(&sid),
        Some(json!({"speaker": "agent", "text": "Hi", "latency_ms": 640})),
        TOKEN,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = call(
        &app,
        "POST",
        &format!("/agent/v1/calls/{call_id}/end"),
        Some(&sid),
        Some(json!({"outcome": "order", "summary": "3 lines"})),
        TOKEN,
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let outcome: String = sqlx::query("select outcome from calls where id = $1::uuid")
        .bind(&call_id)
        .fetch_one(&pool)
        .await
        .unwrap()
        .get(0);
    assert_eq!(outcome, "order");
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn rejects_bad_token_and_other_suppliers(pool: PgPool) {
    let app = app(&pool).await;
    let (s, _) = call(
        &app,
        "POST",
        "/agent/v1/calls/start",
        None,
        Some(json!({"to_e164": "+27100000001"})),
        "wrong",
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    let (_, start) = call(
        &app,
        "POST",
        "/agent/v1/calls/start",
        None,
        Some(json!({"to_e164": "+27100000001"})),
        TOKEN,
    )
    .await;
    let sid = start["supplier_id"].as_str().unwrap().to_string();
    let (_, order) = call(
        &app,
        "POST",
        "/agent/v1/orders",
        Some(&sid),
        Some(json!({"verified": false})),
        TOKEN,
    )
    .await;
    let order_id = order["order_id"].as_str().unwrap().to_string();

    // Another supplier cannot see this order.
    let other = uuid::Uuid::new_v4();
    sqlx::query("insert into suppliers (id, name) values ($1, 'Other')")
        .bind(other)
        .execute(&pool)
        .await
        .unwrap();
    let (s, _) = call(
        &app,
        "GET",
        &format!("/agent/v1/orders/{order_id}/summary"),
        Some(&other.to_string()),
        None,
        TOKEN,
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn unverified_order_is_held_and_out_of_stock_offers_substitute(pool: PgPool) {
    let app = app(&pool).await;
    let (_, start) = call(
        &app,
        "POST",
        "/agent/v1/calls/start",
        None,
        Some(json!({"to_e164": "+27100000001", "from_e164": "+27999999999"})),
        TOKEN,
    )
    .await;
    let sid = start["supplier_id"].as_str().unwrap().to_string();
    let (_, who) = call(
        &app,
        "POST",
        "/agent/v1/identify",
        Some(&sid),
        Some(json!({"call_id": start["call_id"], "from_e164": "+27999999999"})),
        TOKEN,
    )
    .await;
    assert_eq!(who["found"], false);

    // Make Iwisa 10kg run out, keep White Star 10kg in stock.
    sqlx::query("update stock_levels set on_hand = 0 where product_id in (select id from products where description = 'Iwisa Super Maize Meal 10kg')").execute(&pool).await.unwrap();
    sqlx::query("update stock_levels set on_hand = 500 where product_id in (select id from products where description = 'White Star Super Maize Meal 10kg')").execute(&pool).await.unwrap();
    let iwisa: uuid::Uuid =
        sqlx::query("select id from products where description = 'Iwisa Super Maize Meal 10kg'")
            .fetch_one(&pool)
            .await
            .unwrap()
            .get(0);

    let (_, order) = call(
        &app,
        "POST",
        "/agent/v1/orders",
        Some(&sid),
        Some(json!({"call_id": start["call_id"], "verified": false})),
        TOKEN,
    )
    .await;
    let order_id = order["order_id"].as_str().unwrap().to_string();
    let (_, line) = call(
        &app,
        "POST",
        &format!("/agent/v1/orders/{order_id}/lines"),
        Some(&sid),
        Some(json!({"product_id": iwisa, "qty": 2})),
        TOKEN,
    )
    .await;
    assert_eq!(line["added"], false);
    assert_eq!(
        line["substitutes"][0]["description"],
        "White Star Super Maize Meal 10kg"
    );

    let (_, line) = call(
        &app,
        "POST",
        &format!("/agent/v1/orders/{order_id}/lines"),
        Some(&sid),
        Some(json!({"product_id": line["substitutes"][0]["product_id"], "qty": 2})),
        TOKEN,
    )
    .await;
    assert_eq!(line["added"], true);
    let (_, sub) = call(
        &app,
        "POST",
        &format!("/agent/v1/orders/{order_id}/submit"),
        Some(&sid),
        None,
        TOKEN,
    )
    .await;
    assert_eq!(sub["status"], "on_hold");
    assert_eq!(sub["hold_reason"], "unverified");
}
