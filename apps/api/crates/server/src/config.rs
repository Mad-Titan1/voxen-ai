//! Runtime settings read from the environment. Missing provider keys fall back
//! to fake providers so development never needs real accounts.

use std::time::Duration;

use integrations::email::Email;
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
        }
    }

    #[must_use]
    pub fn is_production(&self) -> bool {
        self.app_env == "production"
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
