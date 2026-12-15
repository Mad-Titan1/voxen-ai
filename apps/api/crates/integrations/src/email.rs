//! Email through Resend, used when a customer has no WhatsApp and for staff alerts.

use serde_json::{Value, json};

use crate::{ProviderError, http_client};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmailMessage {
    pub to: Vec<String>,
    pub subject: String,
    pub text: String,
    pub html: Option<String>,
    /// Same key = Resend sends it once, even if we retry.
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone)]
pub enum Email {
    Resend {
        api_key: String,
        from: String,
        base_url: String,
        http: reqwest::Client,
    },
    Fake,
}

impl Email {
    #[must_use]
    pub fn from_env_values(api_key: Option<String>, from: Option<String>) -> Self {
        match (api_key, from) {
            (Some(k), Some(f)) if !k.is_empty() && !f.is_empty() => Self::Resend {
                api_key: k,
                from: f,
                base_url: "https://api.resend.com".into(),
                http: http_client(),
            },
            _ => Self::Fake,
        }
    }

    #[must_use]
    pub fn is_fake(&self) -> bool {
        matches!(self, Self::Fake)
    }

    /// Sends one email. Returns the provider id.
    ///
    /// # Errors
    /// Temporary or permanent provider failure.
    pub async fn send(&self, msg: &EmailMessage) -> Result<String, ProviderError> {
        match self {
            Self::Fake => {
                tracing::info!(to = ?msg.to, subject = %msg.subject, "fake email send");
                Ok(format!("fake-email-{}", uuid::Uuid::new_v4()))
            }
            Self::Resend {
                api_key,
                from,
                base_url,
                http,
            } => {
                let mut body = json!({
                    "from": from, "to": msg.to, "subject": msg.subject, "text": msg.text,
                });
                if let Some(h) = &msg.html {
                    body["html"] = json!(h);
                }
                let mut req = http
                    .post(format!("{base_url}/emails"))
                    .bearer_auth(api_key)
                    .json(&body);
                if let Some(k) = &msg.idempotency_key {
                    req = req.header("Idempotency-Key", k);
                }
                let res = req
                    .send()
                    .await
                    .map_err(|e| ProviderError::from_reqwest(&e))?;
                let status = res.status();
                let text = res.text().await.unwrap_or_default();
                if !status.is_success() {
                    return Err(ProviderError::from_status(status, &text));
                }
                let v: Value = serde_json::from_str(&text).unwrap_or_default();
                Ok(v.get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string())
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn resend_send_and_retryable_errors() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/emails"))
            .and(header("idempotency-key", "k1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"id":"em_1"})))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/emails"))
            .respond_with(ResponseTemplate::new(503))
            .mount(&server)
            .await;
        let email = Email::Resend {
            api_key: "re_x".into(),
            from: "Voxen <orders@example.test>".into(),
            base_url: server.uri(),
            http: reqwest::Client::new(),
        };
        let mut msg = EmailMessage {
            to: vec!["a@example.test".into()],
            subject: "s".into(),
            text: "t".into(),
            html: None,
            idempotency_key: Some("k1".into()),
        };
        assert_eq!(email.send(&msg).await.unwrap(), "em_1");
        msg.idempotency_key = Some("k2".into());
        assert!(email.send(&msg).await.unwrap_err().is_temporary());
        assert!(Email::from_env_values(None, Some("x".into())).is_fake());
    }
}
