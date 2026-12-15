#![allow(clippy::unwrap_used, clippy::expect_used)]
//! The edge cases from the build brief (section 7), against the API.
//! Agent-side cases (two misunderstandings, API down) are tested in Python.

mod common;

use common::Ctx;
use serde_json::json;
use sqlx::{PgPool, Row};

const GOOD: &str = "a.payment_type = 'account' and a.overdue_cents = 0 and a.credit_limit_cents - a.balance_cents > 500000";

async fn top_match(ctx: &Ctx, query: &str) -> serde_json::Value {
    ctx.req(
        "POST",
        "/agent/v1/products/search",
        Some(json!({"query": query})),
    )
    .await
    .1
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn product_not_recognised_is_never_guessed(pool: PgPool) {
    let ctx = Ctx::new(pool).await;
    let res = top_match(&ctx, "flux capacitor").await;
    assert_eq!(res["confident"], false);
    let say = res["say"].as_str().unwrap();
    assert!(
        say.contains("couldn't find") || say.contains("Did you mean"),
        "{say}"
    );
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn slang_numbers_codes_and_sound_alikes_match(pool: PgPool) {
    let ctx = Ctx::new(pool).await;
    for (heard, expected) in [
        ("coke two litre", "Coca-Cola Original 2L"),
        ("2L coke", "Coca-Cola Original 2L"),
        (
            "the green handy andy seven fifty",
            "Handy Andy Cream Cleaner Ammonia 750ml",
        ),
        ("forty-two five cement", "PPC Surebuild Cement 42.5N 50kg"),
        ("eye wiser ten kilo", "Iwisa Super Maize Meal 10kg"),
    ] {
        let res = top_match(&ctx, heard).await;
        assert_eq!(
            res["matches"][0]["description"], expected,
            "heard {heard:?}: {res}"
        );
    }
    let sku: String =
        sqlx::query("select sku from products where description = 'Joko Tagless Tea Bags box'")
            .fetch_one(&ctx.pool)
            .await
            .unwrap()
            .get(0);
    let res = top_match(&ctx, &sku).await;
    assert_eq!(res["confident"], true);
    assert_eq!(res["matches"][0]["sku"], sku);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn over_credit_limit_is_taken_but_held(pool: PgPool) {
    let ctx = Ctx::new(pool).await;
    let phone = ctx.phone_where(GOOD).await;
    sqlx::query("update customer_accounts set credit_limit_cents = balance_cents + 100 where id = (select customer_account_id from customer_contacts where phone_e164 = $1)")
        .bind(&phone)
        .execute(&ctx.pool)
        .await
        .unwrap();
    let (call, who) = ctx.start(&phone).await;
    let order = ctx.new_order(&call, &who).await;
    assert_eq!(
        ctx.add(&order, "Coca-Cola Original 2L", 2).await["added"],
        true
    );
    let (_, credit) = ctx
        .req("GET", &format!("/agent/v1/orders/{order}/credit"), None)
        .await;
    assert_eq!(credit["hold_reason"], "credit");
    assert!(
        !credit["say"].as_str().unwrap().contains('R'),
        "never speak balances"
    );
    let (_, sub) = ctx
        .req("POST", &format!("/agent/v1/orders/{order}/submit"), None)
        .await;
    assert_eq!(sub["status"], "on_hold");
    assert_eq!(sub["hold_reason"], "credit");
    let holds: i64 =
        sqlx::query("select count(*) from holds where order_id = $1::uuid and reason = 'credit'")
            .bind(&order)
            .fetch_one(&ctx.pool)
            .await
            .unwrap()
            .get(0);
    assert_eq!(holds, 1);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn overdue_account_is_held(pool: PgPool) {
    let ctx = Ctx::new(pool).await;
    let phone = ctx
        .phone_where("a.payment_type = 'account' and a.overdue_cents > 0")
        .await;
    let (call, who) = ctx.start(&phone).await;
    let order = ctx.new_order(&call, &who).await;
    ctx.add(&order, "Sprite 2L", 1).await;
    let (_, sub) = ctx
        .req("POST", &format!("/agent/v1/orders/{order}/submit"), None)
        .await;
    assert_eq!(sub["hold_reason"], "overdue");
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn hand_off_transfers_when_open_and_takes_message_when_closed(pool: PgPool) {
    let ctx = Ctx::new(pool).await;
    let phone = ctx.phone_where(GOOD).await;
    let (call, _) = ctx.start(&phone).await;

    let all_day = json!({"mon_fri": ["00:00", "23:59"], "sat": ["00:00", "23:59"], "sun": ["00:00", "23:59"]});
    ctx.set_setting("hours", all_day).await;
    ctx.set_setting("closed_dates", json!([])).await;
    for reason in [
        "asked_for_person",
        "price_dispute",
        "discount_request",
        "misunderstood",
    ] {
        let (s, res) = ctx
            .req(
                "POST",
                &format!("/agent/v1/calls/{call}/handoff"),
                Some(json!({"reason": reason, "details": "test"})),
            )
            .await;
        assert_eq!(s, axum::http::StatusCode::OK);
        assert_eq!(res["action"], "transfer", "{reason}");
        assert_eq!(res["transfer_number"], "+27110000000");
    }

    ctx.set_setting("hours", json!({"mon_fri": null, "sat": null, "sun": null}))
        .await;
    let (_, res) = ctx
        .req(
            "POST",
            &format!("/agent/v1/calls/{call}/handoff"),
            Some(json!({"reason": "complaint", "details": "dented tins"})),
        )
        .await;
    assert_eq!(res["action"], "callback");
    let kinds: Vec<String> =
        sqlx::query("select type from tasks where call_id = $1::uuid order by created_at")
            .bind(&call)
            .fetch_all(&ctx.pool)
            .await
            .unwrap()
            .iter()
            .map(|r| r.get(0))
            .collect();
    assert_eq!(
        kinds,
        [
            "callback",
            "callback",
            "callback",
            "callback",
            "credit_request"
        ]
    );

    let (s, _) = ctx
        .req(
            "POST",
            &format!("/agent/v1/calls/{call}/handoff"),
            Some(json!({"reason": "bogus"})),
        )
        .await;
    assert_eq!(s, axum::http::StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn large_order_is_flagged_for_a_quote(pool: PgPool) {
    let ctx = Ctx::new(pool).await;
    ctx.set_setting("large_order_cents", json!(100_000)).await; // R1 000
    let phone = ctx.phone_where(GOOD).await;
    let (call, who) = ctx.start(&phone).await;
    let order = ctx.new_order(&call, &who).await;
    ctx.add(&order, "Coca-Cola Original 2L", 1).await;
    let (_, small) = ctx
        .req("GET", &format!("/agent/v1/orders/{order}/summary"), None)
        .await;
    assert_eq!(small["large_order"], false);
    sqlx::query("update stock_levels set on_hand = 1000")
        .execute(&ctx.pool)
        .await
        .unwrap();
    ctx.add(&order, "Sunfoil Sunflower Oil 20L", 5).await;
    let (_, big) = ctx
        .req("GET", &format!("/agent/v1/orders/{order}/summary"), None)
        .await;
    assert_eq!(big["large_order"], true);
    let (_, res) = ctx
        .req(
            "POST",
            &format!("/agent/v1/calls/{call}/handoff"),
            Some(json!({"reason": "large_order"})),
        )
        .await;
    assert!(res["task_id"].is_string());
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn unverified_caller_gets_default_prices(pool: PgPool) {
    let ctx = Ctx::new(pool).await;
    // A Trade-list customer calling from an unknown number but giving their code.
    let code: String = sqlx::query("select a.account_code from customer_accounts a join price_lists p on p.id = a.price_list_id where p.name = 'Trade' order by 1 limit 1")
        .fetch_one(&ctx.pool)
        .await
        .unwrap()
        .get(0);
    let (call, _) = ctx.start("+27999990000").await;
    let (_, who) = ctx
        .req(
            "POST",
            "/agent/v1/identify",
            Some(json!({"call_id": call, "account_code": code})),
        )
        .await;
    assert_eq!(who["found"], true);
    assert_eq!(who["verified"], false);
    let pid = ctx.product("Coca-Cola Original 2L").await;
    let (_, unverified) = ctx
        .req(
            "POST",
            &format!("/agent/v1/products/{pid}/availability"),
            Some(json!({"customer_account_id": who["customer_account_id"], "verified": false})),
        )
        .await;
    let (_, verified) = ctx
        .req(
            "POST",
            &format!("/agent/v1/products/{pid}/availability"),
            Some(json!({"customer_account_id": who["customer_account_id"], "verified": true})),
        )
        .await;
    assert!(
        unverified["unit_price_incl_vat_cents"].as_i64().unwrap()
            > verified["unit_price_incl_vat_cents"].as_i64().unwrap()
    );
    let say = unverified["say"].as_str().unwrap();
    assert!(say.contains("rand") && say.contains("in stock"), "{say}");
    assert!(
        unverified.get("available").is_none(),
        "never expose stock numbers"
    );
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn at_most_two_suggestions_never_already_on_the_order(pool: PgPool) {
    let ctx = Ctx::new(pool).await;
    sqlx::query("update stock_levels set on_hand = 1000")
        .execute(&ctx.pool)
        .await
        .unwrap();
    let phone = ctx.phone_where(GOOD).await;
    let (call, who) = ctx.start(&phone).await;
    let order = ctx.new_order(&call, &who).await;
    let (_, usual) = ctx
        .req(
            "GET",
            &format!(
                "/agent/v1/customers/{}/usual",
                who["customer_account_id"].as_str().unwrap()
            ),
            None,
        )
        .await;
    let first = usual["lines"][0]["product_id"]
        .as_str()
        .unwrap()
        .to_string();
    ctx.req(
        "POST",
        &format!("/agent/v1/orders/{order}/lines"),
        Some(json!({"product_id": first, "qty": 1})),
    )
    .await;
    let (_, sugg) = ctx
        .req(
            "GET",
            &format!("/agent/v1/orders/{order}/suggestions"),
            None,
        )
        .await;
    let list = sugg["suggestions"].as_array().unwrap();
    assert!(!list.is_empty() && list.len() <= 2, "{sugg}");
    assert!(list.iter().all(|s| s["product_id"] != first.as_str()));
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn where_is_my_order(pool: PgPool) {
    let ctx = Ctx::new(pool).await;
    let phone = ctx.phone_where(GOOD).await;
    let (_, who) = ctx.start(&phone).await;
    let (_, res) = ctx
        .req(
            "GET",
            &format!(
                "/agent/v1/customers/{}/orders/recent",
                who["customer_account_id"].as_str().unwrap()
            ),
            None,
        )
        .await;
    assert!(
        res["say"].as_str().unwrap().starts_with("Your last order"),
        "{res}"
    );
    assert!(res["orders"].as_array().unwrap().len() <= 3);
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn new_ways_of_saying_products_are_learned_for_approval(pool: PgPool) {
    let ctx = Ctx::new(pool).await;
    let phone = ctx.phone_where(GOOD).await;
    let (call, who) = ctx.start(&phone).await;
    let order = ctx.new_order(&call, &who).await;
    let pid = ctx.product("Coca-Cola Original 2L").await;
    ctx.req("POST", &format!("/agent/v1/orders/{order}/lines"), Some(json!({"product_id": pid, "qty": 1, "spoken_text": "big red coke", "match_confidence": 0.7}))).await;
    let approved: bool =
        sqlx::query("select approved from product_spoken_names where phrase = 'big red coke'")
            .fetch_one(&ctx.pool)
            .await
            .unwrap()
            .get(0);
    assert!(!approved, "learned names wait for staff approval");
}
