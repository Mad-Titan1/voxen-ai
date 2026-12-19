//! Runtime settings read from the environment. Missing provider keys fall back
//! to fake providers so development never needs real accounts.

use std::time::Duration;

use integrations::accounting::{FakeAccounting, XeroApp};
use integrations::crypto::Sealer;
use integrations::email::Email;
use integrations::payments::{FakePayments, PaymentLinks, Paystack, Yoco};
use integrations::whatsapp::WhatsApp;

#[derive(Debug, Clone)]
pub struct Config {
    /// development | staging | production
    pub app_env: String,
    /// Public URL of this API, used in links we send (email confirm links).
    pub public_api_url: String,
    /// Public URL of the dashboard.
    pub app_base_url: String,
    /// Signs confirm links and dashboard sessions.
    pub session_secret: String,
    pub whatsapp: WhatsApp,
    pub whatsapp_app_secret: String,
    pub whatsapp_verify_token: String,
    pub email: Email,
    /// How long after the WhatsApp an unconfirmed order becomes a staff task.
    pub confirmation_check_after: Duration,
    /// Encrypts secrets at rest. `None` when ENCRYPTION_KEY is missing or bad.
    pub sealer: Option<Sealer>,
    pub google_client_id: Option<String>,
    pub google_client_secret: Option<String>,
    /// Owners and platform admins must use an authenticator app.
    pub require_totp: bool,
    /// Integrator key for Sage Business Cloud Accounting (South Africa).
    pub sage_api_key: Option<String>,
    /// Xero OAuth app.
    pub xero: Option<XeroApp>,
    /// OAuth providers send people back to `{oauth_redirect_base}/{provider}/callback`.
    pub oauth_redirect_base: String,
    /// When set, every accounting connection talks to this in-memory book instead
    /// (tests, and development with ACCOUNTING_FAKE=true).
    pub accounting_fake: Option<FakeAccounting>,
    /// How often to pull customers, products, prices and stock.
    pub accounting_sync_minutes: i32,
    /// Paystack for Voxen's own subscriptions. `None` = billing in test mode.
    pub paystack: Option<Paystack>,
    /// Paystack plan codes by Voxen plan (starter, growth, scale).
    pub paystack_plans: Vec<(String, String)>,
    /// Makes payment links for customers: Yoco if set, else Paystack, else fake.
    pub payment_links: PaymentLinks,
    /// Yoco webhook signing secret (`whsec_...`).
    pub yoco_webhook_secret: Option<String>,
    /// LLM review of finished calls. `None` = rule checks only.
    pub qa_llm: Option<QaLlm>,
    /// Daily housekeeping (retention, usage) runs at this SAST hour.
    pub maintenance_hour: u32,
}

/// The model that reviews finished calls.
#[derive(Debug, Clone)]
pub struct QaLlm {
    pub api_key: String,
    pub model: String,
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

impl Config {
    #[must_use]
    pub fn from_env() -> Self {
        Self {
            app_env: env("APP_ENV").unwrap_or_else(|| "development".into()),
            public_api_url: env("API_PUBLIC_URL")
                .or_else(|| env("API_BASE_URL"))
                .unwrap_or_else(|| "http://localhost:8080".into()),
            app_base_url: env("APP_BASE_URL").unwrap_or_else(|| "http://localhost:3000".into()),
            session_secret: env("SESSION_SECRET").unwrap_or_default(),
            whatsapp: WhatsApp::from_env_values(
                env("WHATSAPP_PHONE_NUMBER_ID"),
                env("WHATSAPP_ACCESS_TOKEN"),
                env("WHATSAPP_API_VERSION"),
            ),
            whatsapp_app_secret: env("WHATSAPP_APP_SECRET").unwrap_or_default(),
            whatsapp_verify_token: env("WHATSAPP_VERIFY_TOKEN").unwrap_or_default(),
            email: Email::from_env_values(env("RESEND_API_KEY"), env("EMAIL_FROM")),
            confirmation_check_after: Duration::from_secs(
                env("CONFIRMATION_CHECK_MINUTES")
                    .and_then(|m| m.parse::<u64>().ok())
                    .unwrap_or(120)
                    * 60,
            ),
            sealer: env("ENCRYPTION_KEY").and_then(|k| match Sealer::from_base64(&k) {
                Ok(s) => Some(s),
                Err(e) => {
                    tracing::error!("{e}");
                    None
                }
            }),
            google_client_id: env("GOOGLE_OAUTH_CLIENT_ID").or_else(|| env("GOOGLE_CLIENT_ID")),
            google_client_secret: env("GOOGLE_OAUTH_CLIENT_SECRET")
                .or_else(|| env("GOOGLE_CLIENT_SECRET")),
            require_totp: env("REQUIRE_TOTP").map_or_else(
                || env("APP_ENV").as_deref() == Some("production"),
                |v| v == "true",
            ),
            sage_api_key: env("SAGE_ZA_API_KEY"),
            xero: match (env("XERO_CLIENT_ID"), env("XERO_CLIENT_SECRET")) {
                (Some(id), Some(secret)) => Some(XeroApp::new(&id, &secret)),
                _ => None,
            },
            oauth_redirect_base: env("OAUTH_REDIRECT_BASE").unwrap_or_else(|| {
                format!(
                    "{}/oauth",
                    env("API_PUBLIC_URL")
                        .or_else(|| env("API_BASE_URL"))
                        .unwrap_or_else(|| "http://localhost:8080".into())
                )
            }),
            accounting_fake: (env("ACCOUNTING_FAKE").as_deref() == Some("true"))
                .then(FakeAccounting::with_sample_data),
            accounting_sync_minutes: env("ACCOUNTING_SYNC_MINUTES")
                .and_then(|m| m.parse().ok())
                .unwrap_or(30),
            paystack: env("PAYSTACK_SECRET_KEY").map(|k| Paystack::new(&k)),
            paystack_plans: ["starter", "growth", "scale"]
                .iter()
                .filter_map(|p| {
                    env(&format!("PAYSTACK_PLAN_{}", p.to_uppercase()))
                        .map(|code| ((*p).to_string(), code))
                })
                .collect(),
            payment_links: match (env("YOCO_SECRET_KEY"), env("PAYSTACK_SECRET_KEY")) {
                (Some(k), _) => PaymentLinks::Yoco(Yoco::new(&k)),
                (None, Some(k)) => PaymentLinks::Paystack(Paystack::new(&k)),
                (None, None) => PaymentLinks::Fake(
                    FakePayments::default(),
                    env("API_PUBLIC_URL")
                        .or_else(|| env("API_BASE_URL"))
                        .unwrap_or_else(|| "http://localhost:8080".into()),
                ),
            },
            yoco_webhook_secret: env("YOCO_WEBHOOK_SECRET"),
            qa_llm: env("ANTHROPIC_API_KEY").map(|api_key| QaLlm {
                api_key,
                model: env("QA_LLM_MODEL").unwrap_or_else(|| "claude-opus-5-5".into()),
            }),
            maintenance_hour: env("MAINTENANCE_HOUR_SAST")
                .and_then(|h| h.parse().ok())
                .filter(|h| *h < 24)
                .unwrap_or(2),
        }
    }

    /// Fake providers and fixed secrets, for tests.
    #[must_use]
    pub fn for_tests() -> Self {
        Self {
            app_env: "test".into(),
            public_api_url: "http://api.test".into(),
            app_base_url: "http://app.test".into(),
            session_secret: "test-session-secret-0123456789abcdef".into(),
            whatsapp: WhatsApp::Fake,
            whatsapp_app_secret: "test-app-secret".into(),
            whatsapp_verify_token: "test-verify".into(),
            email: Email::Fake,
            confirmation_check_after: Duration::from_secs(7200),
            sealer: Sealer::from_base64("AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=").ok(),
            google_client_id: None,
            google_client_secret: None,
            require_totp: true,
            sage_api_key: None,
            xero: None,
            oauth_redirect_base: "http://api.test/oauth".into(),
            accounting_fake: Some(FakeAccounting::default()),
            accounting_sync_minutes: 30,
            paystack: None,
            paystack_plans: vec![],
            payment_links: PaymentLinks::Fake(FakePayments::default(), "http://api.test".into()),
            yoco_webhook_secret: Some("whsec_c2VjcmV0LWtleS1mb3ItdGVzdHM=".into()),
            qa_llm: None,
            maintenance_hour: 2,
        }
    }

    #[must_use]
    pub fn is_production(&self) -> bool {
        self.app_env == "production"
    }

    /// Sign-in links are shown on screen instead of emailed (development without email keys).
    #[must_use]
    pub fn show_dev_login_links(&self) -> bool {
        self.email.is_fake() && matches!(self.app_env.as_str(), "development" | "test")
    }

    /// Cookies are marked Secure everywhere except local development.
    #[must_use]
    pub fn secure_cookies(&self) -> bool {
        !matches!(self.app_env.as_str(), "development" | "test")
    }

    /// Lines for the startup log: which providers are real and which are fake.
    #[must_use]
    pub fn provider_summary(&self) -> String {
        format!(
            "WhatsApp: {}, email: {}",
            if self.whatsapp.is_fake() {
                "fake (no keys)"
            } else {
                "Meta Cloud API"
            },
            if self.email.is_fake() {
                "fake (no keys)"
            } else {
                "Resend"
            },
        )
    }
}
