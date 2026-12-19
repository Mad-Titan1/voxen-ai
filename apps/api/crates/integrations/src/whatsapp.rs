//! WhatsApp Cloud API (Meta): approved templates out, button taps and delivery
//! statuses in through a signed webhook.

use hmac::{Hmac, KeyInit, Mac};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::Sha256;

use crate::{ProviderError, http_client};

/// Template names. Each one must be created and approved in WhatsApp Manager
/// with the same name, language and placeholders (see docs/WHATSAPP_TEMPLATES.md).
pub mod templates {
    /// Body: {{1}} business name, {{2}} order ref, {{3}} items, {{4}} total, {{5}} delivery day.
    /// Quick-reply buttons: 0 "Confirm", 1 "Change something".
    pub const ORDER_CONFIRMATION: &str = "voxen_order_confirmation";
    /// Body: {{1}} business name, {{2}} order ref, {{3}} delivery day.
    pub const DISPATCH_NOTICE: &str = "voxen_dispatch_notice";
    /// Body: {{1}} business name, {{2}} invoice number, {{3}} total, {{4}} link.
    pub const INVOICE: &str = "voxen_invoice";
    /// Body: {{1}} staff alert text. Sent to the supplier's own alert number.
    pub const STAFF_ALERT: &str = "voxen_staff_alert";
    /// Body: {{1}} business name, {{2}} order ref, {{3}} amount, {{4}} payment link.
    pub const PAYMENT_LINK: &str = "voxen_payment_link";
}

#[derive(Debug, Clone)]
pub struct WhatsAppConfig {
    pub phone_number_id: String,
    pub access_token: String,
    pub api_version: String,
    pub base_url: String,
}

/// One template message to send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateMessage {
    pub to_e164: String,
    pub template: &'static str,
    /// WhatsApp language code, e.g. "en", "af", "zu".
    pub language: String,
    pub body_params: Vec<String>,
    /// Payload returned in the webhook when quick-reply button `index` is tapped.
    pub button_payloads: Vec<String>,
}

#[derive(Debug, Clone)]
pub enum WhatsApp {
    Meta(WhatsAppConfig, reqwest::Client),
    /// No keys: messages are logged and given a fake id.
    Fake,
}

impl WhatsApp {
    /// Real client when every key is present, otherwise the fake.
    #[must_use]
    pub fn from_env_values(
        phone_number_id: Option<String>,
        access_token: Option<String>,
        api_version: Option<String>,
    ) -> Self {
        match (phone_number_id, access_token) {
            (Some(id), Some(token)) if !id.is_empty() && !token.is_empty() => Self::Meta(
                WhatsAppConfig {
                    phone_number_id: id,
                    access_token: token,
                    api_version: api_version
                        .filter(|v| !v.is_empty())
                        .unwrap_or_else(|| "v23.0".into()),
                    base_url: "https://graph.facebook.com".into(),
                },
                http_client(),
            ),
            _ => Self::Fake,
        }
    }

    #[must_use]
    pub fn is_fake(&self) -> bool {
        matches!(self, Self::Fake)
    }

    /// Request body for the Cloud API `messages` endpoint.
    #[must_use]
    pub fn template_body(msg: &TemplateMessage) -> Value {
        let mut components = vec![json!({
            "type": "body",
            "parameters": msg.body_params.iter().map(|p| json!({"type": "text", "text": p})).collect::<Vec<_>>(),
        })];
        for (i, payload) in msg.button_payloads.iter().enumerate() {
            components.push(json!({
                "type": "button",
                "sub_type": "quick_reply",
                "index": i.to_string(),
                "parameters": [{"type": "payload", "payload": payload}],
            }));
        }
        json!({
            "messaging_product": "whatsapp",
            "to": msg.to_e164.trim_start_matches('+'),
            "type": "template",
            "template": {
                "name": msg.template,
                "language": {"code": msg.language},
                "components": components,
            }
        })
    }

    /// Sends a template. Returns the provider message id (`wamid...`).
    ///
    /// # Errors
    /// Temporary or permanent provider failure.
    pub async fn send_template(&self, msg: &TemplateMessage) -> Result<String, ProviderError> {
        match self {
            Self::Fake => {
                tracing::info!(to = %msg.to_e164, template = msg.template, params = ?msg.body_params, "fake WhatsApp send");
                Ok(format!("fake-wamid-{}", uuid::Uuid::new_v4()))
            }
            Self::Meta(cfg, http) => {
                let url = format!(
                    "{}/{}/{}/messages",
                    cfg.base_url, cfg.api_version, cfg.phone_number_id
                );
                let res = http
                    .post(url)
                    .bearer_auth(&cfg.access_token)
                    .json(&Self::template_body(msg))
                    .send()
                    .await
                    .map_err(|e| ProviderError::from_reqwest(&e))?;
                let status = res.status();
                let text = res.text().await.unwrap_or_default();
                if !status.is_success() {
                    return Err(ProviderError::from_status(status, &text));
                }
                let v: Value = serde_json::from_str(&text)
                    .map_err(|e| ProviderError::Permanent(format!("bad response: {e}")))?;
                v.pointer("/messages/0/id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .ok_or_else(|| ProviderError::Permanent("no message id in response".into()))
            }
        }
    }
}

/// Checks Meta's `X-Hub-Signature-256: sha256=<hex>` header against the raw body.
#[must_use]
pub fn verify_signature(app_secret: &str, body: &[u8], header: Option<&str>) -> bool {
    let Some(hex_sig) = header.and_then(|h| h.strip_prefix("sha256=")) else {
        return false;
    };
    let Ok(sig) = hex::decode(hex_sig) else {
        return false;
    };
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(app_secret.as_bytes()) else {
        return false;
    };
    mac.update(body);
    mac.verify_slice(&sig).is_ok()
}

/// Signs a body the way Meta does. Used by tests and the dev "fake tap" script.
#[must_use]
pub fn sign(app_secret: &str, body: &[u8]) -> String {
    let mut mac = match Hmac::<Sha256>::new_from_slice(app_secret.as_bytes()) {
        Ok(m) => m,
        Err(_) => return String::new(),
    };
    mac.update(body);
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

/// Something that happened on WhatsApp, pulled out of a webhook payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InboundEvent {
    /// A quick-reply button was tapped.
    Button {
        from: String,
        payload: String,
        text: String,
        /// Our message the button belonged to.
        context_id: Option<String>,
    },
    /// Free text from a customer.
    Text { from: String, body: String },
    /// Delivery status of a message we sent: sent, delivered, read, failed.
    Status { provider_id: String, status: String },
}

#[derive(Deserialize)]
struct Envelope {
    #[serde(default)]
    entry: Vec<Entry>,
}
#[derive(Deserialize)]
struct Entry {
    #[serde(default)]
    changes: Vec<Change>,
}
#[derive(Deserialize)]
struct Change {
    value: Value,
}

/// Pulls every event out of a webhook body. Unknown shapes are skipped.
#[must_use]
pub fn parse_webhook(body: &[u8]) -> Vec<InboundEvent> {
    let Ok(env) = serde_json::from_slice::<Envelope>(body) else {
        return vec![];
    };
    let mut out = Vec::new();
    for change in env.entry.into_iter().flat_map(|e| e.changes) {
        let v = change.value;
        for m in v
            .get("messages")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let from = format!(
                "+{}",
                m.get("from").and_then(Value::as_str).unwrap_or_default()
            );
            let context_id = m
                .pointer("/context/id")
                .and_then(Value::as_str)
                .map(str::to_string);
            match m.get("type").and_then(Value::as_str) {
                Some("button") => out.push(InboundEvent::Button {
                    from,
                    payload: str_at(m, "/button/payload"),
                    text: str_at(m, "/button/text"),
                    context_id,
                }),
                Some("interactive") => out.push(InboundEvent::Button {
                    from,
                    payload: str_at(m, "/interactive/button_reply/id"),
                    text: str_at(m, "/interactive/button_reply/title"),
                    context_id,
                }),
                Some("text") => out.push(InboundEvent::Text {
                    from,
                    body: str_at(m, "/text/body"),
                }),
                _ => {}
            }
        }
        for s in v
            .get("statuses")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            out.push(InboundEvent::Status {
                provider_id: str_at(s, "/id"),
                status: str_at(s, "/status"),
            });
        }
    }
    out
}

fn str_at(v: &Value, ptr: &str) -> String {
    v.pointer(ptr)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn signature_round_trip() {
        let body = br#"{"entry":[]}"#;
        let sig = sign("s3cret", body);
        assert!(verify_signature("s3cret", body, Some(&sig)));
        assert!(!verify_signature("other", body, Some(&sig)));
        assert!(!verify_signature("s3cret", b"tampered", Some(&sig)));
        assert!(!verify_signature("s3cret", body, None));
        assert!(!verify_signature("s3cret", body, Some("sha256=zz")));
    }

    #[test]
    fn parses_button_text_and_status() {
        let body = br#"{"object":"whatsapp_business_account","entry":[{"id":"1","changes":[{"field":"messages","value":{
          "messages":[
            {"from":"27710000003","id":"wamid.in1","type":"button","context":{"id":"wamid.out1"},
             "button":{"payload":"confirm:00000000-0000-4000-8000-000000000009","text":"Confirm"}},
            {"from":"27710000003","id":"wamid.in2","type":"text","text":{"body":"Please add 2 Coke"}}
          ],
          "statuses":[{"id":"wamid.out1","status":"read"}]}}]}]}"#;
        let ev = parse_webhook(body);
        assert_eq!(ev.len(), 3);
        assert_eq!(
            ev[0],
            InboundEvent::Button {
                from: "+27710000003".into(),
                payload: "confirm:00000000-0000-4000-8000-000000000009".into(),
                text: "Confirm".into(),
                context_id: Some("wamid.out1".into()),
            }
        );
        assert!(matches!(&ev[1], InboundEvent::Text { body, .. } if body == "Please add 2 Coke"));
        assert!(matches!(&ev[2], InboundEvent::Status { status, .. } if status == "read"));
        assert!(parse_webhook(b"not json").is_empty());
    }

    #[test]
    fn template_body_has_params_and_buttons() {
        let msg = TemplateMessage {
            to_e164: "+27710000003".into(),
            template: templates::ORDER_CONFIRMATION,
            language: "en".into(),
            body_params: vec!["Mzansi".into(), "AB12".into()],
            button_payloads: vec!["confirm:x".into(), "change:x".into()],
        };
        let b = WhatsApp::template_body(&msg);
        assert_eq!(b["to"], "27710000003");
        assert_eq!(
            b["template"]["components"][0]["parameters"][1]["text"],
            "AB12"
        );
        assert_eq!(b["template"]["components"][2]["index"], "1");
        assert_eq!(
            b["template"]["components"][2]["parameters"][0]["payload"],
            "change:x"
        );
    }

    #[tokio::test]
    async fn meta_send_and_errors() {
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v23.0/123/messages"))
            .and(header("authorization", "Bearer tok"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"messages":[{"id":"wamid.ok"}]})),
            )
            .mount(&server)
            .await;
        let cfg = WhatsAppConfig {
            phone_number_id: "123".into(),
            access_token: "tok".into(),
            api_version: "v23.0".into(),
            base_url: server.uri(),
        };
        let wa = WhatsApp::Meta(cfg.clone(), reqwest::Client::new());
        let msg = TemplateMessage {
            to_e164: "+27710000003".into(),
            template: templates::DISPATCH_NOTICE,
            language: "en".into(),
            body_params: vec![],
            button_payloads: vec![],
        };
        assert_eq!(wa.send_template(&msg).await.unwrap(), "wamid.ok");

        let bad = WhatsApp::Meta(
            WhatsAppConfig {
                phone_number_id: "999".into(),
                ..cfg
            },
            reqwest::Client::new(),
        );
        let err = bad.send_template(&msg).await.unwrap_err();
        assert!(!err.is_temporary(), "404 is permanent");
    }
}
