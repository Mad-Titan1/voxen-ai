//! Automatic QA review of every finished call.
//!
//! Rule checks always run (no keys needed). When ANTHROPIC_API_KEY is set, an LLM
//! also reads the transcript and lists mistakes. Anything serious flags the call:
//! it shows in the founder's review queue and makes a task for the supplier.

use anthropic::Client;
use anthropic::types::messages::{MessageCreateParams, MessageParam};
use jobs::{JobError, queues};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgConnection;
use uuid::Uuid;

use crate::AppState;

/// A call scoring under this is flagged even without a high-severity issue.
const FLAG_BELOW: i32 = 70;
/// Longest transcript we send to the model, in characters.
const MAX_TRANSCRIPT: usize = 60_000;

/// One problem found in a call.
#[derive(
    Debug, Clone, Serialize, Deserialize, schemars::JsonSchema, utoipa::ToSchema, PartialEq, Eq,
)]
pub struct Issue {
    /// wrong_price | wrong_product | wrong_quantity | missed_confirmation | rude | made_up_info |
    /// card_details | misunderstanding | unfinished_order | tool_error | handoff_missed | other
    pub kind: String,
    /// low | medium | high
    pub severity: String,
    /// One sentence a supplier can act on, quoting the call where useful.
    pub detail: String,
}

/// What the LLM returns.
#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct LlmReview {
    /// 0 (unusable) to 100 (as good as a top sales rep).
    score: i32,
    issues: Vec<Issue>,
}

/// Queues the review when a call ends.
///
/// # Errors
/// Database error.
pub async fn queue_review(
    conn: &mut PgConnection,
    supplier_id: Uuid,
    call_id: Uuid,
) -> Result<(), sqlx::Error> {
    jobs::enqueue(
        conn,
        queues::CALL_REVIEW,
        &json!({"supplier_id": supplier_id, "call_id": call_id}),
        None,
        Some(&format!("call-review:{call_id}")),
    )
    .await?;
    Ok(())
}

struct Turn {
    speaker: String,
    text: Option<String>,
    tool_name: Option<String>,
    tool_payload: Option<serde_json::Value>,
}

struct CallFacts {
    outcome: Option<String>,
    duration_s: Option<i32>,
    turns: Vec<Turn>,
    /// (status, total_cents, line count) of the call's order, if any.
    order: Option<(String, i64, i64)>,
}

async fn load(conn: &mut PgConnection, call_id: Uuid) -> Result<Option<CallFacts>, sqlx::Error> {
    let Some(call) = sqlx::query!(
        "select outcome, duration_s from calls where id = $1",
        call_id
    )
    .fetch_optional(&mut *conn)
    .await?
    else {
        return Ok(None);
    };
    let turns = sqlx::query_as!(
        Turn,
        r#"select speaker as "speaker!", coalesce(text_english, text_original) as text, tool_name, tool_payload
           from call_turns where call_id = $1 order by coalesce(started_ms, 0), created_at"#,
        call_id
    )
    .fetch_all(&mut *conn)
    .await?;
    let order = sqlx::query!(
        r#"select o.status as "status!", o.total_cents as "total_cents!",
                  (select count(*) from order_lines l where l.order_id = o.id) as "lines!"
           from orders o where o.call_id = $1 order by o.created_at desc limit 1"#,
        call_id
    )
    .fetch_optional(&mut *conn)
    .await?
    .map(|r| (r.status, r.total_cents, r.lines));
    Ok(Some(CallFacts {
        outcome: call.outcome,
        duration_s: call.duration_s,
        turns,
        order,
    }))
}

fn issue(kind: &str, severity: &str, detail: impl Into<String>) -> Issue {
    Issue {
        kind: kind.into(),
        severity: severity.into(),
        detail: detail.into(),
    }
}

/// True when text holds 13 to 19 digits in a row (spaces and dashes allowed): a card number.
#[must_use]
pub fn looks_like_card_number(text: &str) -> bool {
    let mut run = 0;
    for c in text.chars() {
        if c.is_ascii_digit() {
            run += 1;
            if run >= 13 {
                return true;
            }
        } else if c != ' ' && c != '-' {
            run = 0;
        }
    }
    false
}

/// Checks that need no model.
fn rule_issues(f: &CallFacts) -> Vec<Issue> {
    let mut out = Vec::new();
    if f.turns
        .iter()
        .any(|t| t.text.as_deref().is_some_and(looks_like_card_number))
    {
        out.push(issue(
            "card_details",
            "high",
            "A card-like number was spoken on the call. Card details must never be taken by phone.",
        ));
    }
    let misunderstood = f
        .turns
        .iter()
        .filter(|t| {
            t.tool_name.as_deref() == Some("handoff")
                && t.tool_payload
                    .as_ref()
                    .and_then(|p| p.get("reason"))
                    .and_then(|r| r.as_str())
                    == Some("misunderstood")
        })
        .count();
    if misunderstood > 0 {
        out.push(issue(
            "misunderstanding",
            "medium",
            "The agent couldn't understand the caller and handed over to a person.",
        ));
    }
    let tool_errors = f
        .turns
        .iter()
        .filter(|t| {
            t.speaker == "tool"
                && t.tool_payload
                    .as_ref()
                    .is_some_and(|p| p.get("error").is_some())
        })
        .count();
    if tool_errors > 0 {
        out.push(issue(
            "tool_error",
            if tool_errors > 2 { "high" } else { "medium" },
            format!("{tool_errors} lookups failed during the call."),
        ));
    }
    if let Some((status, _, lines)) = &f.order
        && status == "draft"
        && *lines > 0
    {
        out.push(issue(
            "unfinished_order",
            "high",
            "The caller started an order that was never submitted. Call them back.",
        ));
    }
    if f.outcome.as_deref() == Some("abandoned") && f.duration_s.unwrap_or(0) > 30 {
        out.push(issue(
            "other",
            "medium",
            "The caller hung up part-way through.",
        ));
    }
    out
}

fn transcript(f: &CallFacts) -> String {
    let mut s = String::new();
    for t in &f.turns {
        let line = match (&t.tool_name, &t.text) {
            (Some(tool), _) => format!(
                "[tool {tool}] {}\n",
                t.tool_payload
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_default()
            ),
            (None, Some(text)) => format!("{}: {text}\n", t.speaker),
            (None, None) => continue,
        };
        if s.len() + line.len() > MAX_TRANSCRIPT {
            s.push_str("[transcript cut short]\n");
            break;
        }
        s.push_str(&line);
    }
    s
}

const SYSTEM: &str = "You review phone calls handled by Voxen, an AI sales agent that takes trade orders \
for a South African wholesaler. Read the transcript (tool results show the real prices, stock and \
totals the agent was given) and list the agent's mistakes: prices or totals that differ from the tool \
results, wrong products or quantities, orders not read back before submitting, invented facts, \
rudeness, missed requests to speak to a person, and any card details being asked for or taken \
(payment is by link only). Judge the agent, not the caller. If the call went well, return no issues. \
Severity: high = the customer could be charged or sent the wrong thing, or a rule was broken; \
medium = a poor experience; low = polish. Score 0-100 against a top human sales rep.";

async fn llm_review(st: &AppState, f: &CallFacts) -> Result<Option<(String, LlmReview)>, String> {
    let Some(cfg) = &st.cfg.qa_llm else {
        return Ok(None);
    };
    if f.turns.is_empty() {
        return Ok(None);
    }
    let client = Client::new(&cfg.api_key).map_err(|e| e.to_string())?;
    let params = MessageCreateParams::new(
        cfg.model.as_str(),
        [MessageParam::user(format!(
            "<transcript>\n{}</transcript>",
            transcript(f)
        ))],
        16_000,
    )
    .system(SYSTEM);
    let reply = client
        .messages()
        .parse::<LlmReview>(params)
        .await
        .map_err(|e| e.to_string())?;
    match reply.parsed_output {
        Ok(r) => Ok(Some((cfg.model.clone(), r))),
        // Refused or cut off: fall back to the rule checks alone.
        Err(e) => {
            tracing::warn!(error = %e, "QA review had no usable output");
            Ok(None)
        }
    }
}

/// Reviews one finished call. Safe to run twice.
///
/// # Errors
/// Retry when the database or the model is unreachable.
pub async fn review_call(st: &AppState, sid: Uuid, call_id: Uuid) -> Result<(), JobError> {
    let retry = |e: String| JobError::Retry(e);
    let mut tx = db::begin_tenant(&st.pool, sid)
        .await
        .map_err(|e| retry(e.to_string()))?;
    let Some(facts) = load(&mut tx, call_id).await? else {
        return Ok(());
    };
    tx.commit().await?;

    let mut issues = rule_issues(&facts);
    let mut reviewer = "rules".to_string();
    let mut score: i32 = 100;
    match llm_review(st, &facts).await {
        Ok(Some((model, r))) => {
            reviewer = model;
            score = r.score.clamp(0, 100);
            for i in r.issues {
                if !issues
                    .iter()
                    .any(|x| x.kind == i.kind && x.kind == "card_details")
                {
                    issues.push(i);
                }
            }
        }
        Ok(None) => {}
        Err(e) => return Err(retry(format!("QA model: {e}"))),
    }
    if reviewer == "rules" {
        let penalty: i32 = issues
            .iter()
            .map(|i| match i.severity.as_str() {
                "high" => 35,
                "medium" => 15,
                _ => 5,
            })
            .sum();
        score = (100 - penalty).max(0);
    }
    let flagged = score < FLAG_BELOW || issues.iter().any(|i| i.severity == "high");

    let mut tx = db::begin_tenant(&st.pool, sid)
        .await
        .map_err(|e| retry(e.to_string()))?;
    let inserted = sqlx::query!(
        "insert into call_reviews (supplier_id, call_id, reviewer, score, issues, flagged)
         values ($1, $2, $3, $4, $5, $6) on conflict (call_id) do nothing",
        sid,
        call_id,
        reviewer,
        score,
        json!(issues),
        flagged
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if inserted == 1 && flagged {
        sqlx::query!("update calls set qa_flagged = true where id = $1", call_id)
            .execute(&mut *tx)
            .await?;
        let body = format!(
            "A call needs a look (score {score}/100):\n{}",
            issues
                .iter()
                .map(|i| format!("- {}", i.detail))
                .collect::<Vec<_>>()
                .join("\n")
        );
        let account: Option<Uuid> = sqlx::query_scalar!(
            "select customer_account_id from calls where id = $1",
            call_id
        )
        .fetch_one(&mut *tx)
        .await?;
        let task =
            db::messaging::create_task(&mut tx, sid, "qa_review", account, None, &body).await?;
        sqlx::query!("update tasks set call_id = $2 where id = $1", task, call_id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_numbers() {
        assert!(looks_like_card_number("it's 4111 1111 1111 1111 expiry"));
        assert!(looks_like_card_number("4111-1111-1111-1111"));
        assert!(!looks_like_card_number(
            "order 12 cases of 2 litre, account MZ0042"
        ));
        assert!(!looks_like_card_number("phone 082 123 4567"));
    }
}
