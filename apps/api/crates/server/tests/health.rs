#![allow(clippy::unwrap_used, clippy::expect_used)]
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use sqlx::PgPool;
use tower::ServiceExt;

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn health_reports_ok(pool: PgPool) {
    let app = server::router(server::AppState {
        pool,
        app_name: "Voxen".into(),
        agent_service_token: String::new(),
    });
    let res = app
        .oneshot(Request::get("/health").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = res.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(json["status"], "ok");
    assert_eq!(json["database"], "ok");
    assert_eq!(json["app"], "Voxen");
}

#[sqlx::test(migrator = "db::MIGRATOR")]
async fn openapi_lists_health(pool: PgPool) {
    let app = server::router(server::AppState {
        pool,
        app_name: "Voxen".into(),
        agent_service_token: String::new(),
    });
    let res = app
        .oneshot(Request::get("/openapi.json").body(Body::empty()).unwrap())
        .await
        .unwrap();
    let body = res.into_body().collect().await.unwrap().to_bytes();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert!(json["paths"]["/health"].is_object());
}
