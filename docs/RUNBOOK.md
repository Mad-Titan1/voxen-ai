# Runbook

For whoever is on call (for now, Naushad). Times are South African (SAST).

## Where to look
- **Is it up?** `GET /health` on the API says `{"status":"ok","database":"ok"}`.
  In Azure, the Application Insights health test emails the alert address after 2 failed checks.
- **Errors:** Sentry (if `SENTRY_DSN` is set), otherwise Log Analytics → Container Apps logs.
- **Traces:** whatever `OTEL_EXPORTER_OTLP_ENDPOINT` points at.
- **Founder admin** (`/admin` in the dashboard): every supplier's usage and the queue of
  flagged calls.

## Common problems

| Symptom | Likely cause | Fix |
|---|---|---|
| Calls ring but nobody answers | Voice agent VM down, or LiveKit keys wrong | SSH to the agent VM, `docker ps`, restart the container; check LIVEKIT_* |
| Agent says "I'm having trouble with our system" | API down or AGENT_SERVICE_TOKEN mismatch | Check `/health`; make sure both sides have the same token |
| Orders stuck "pending" for accounting | Sage/Xero down or login changed | Settings → Connections shows the error; reconnect; press "Send to accounting" on the order |
| WhatsApp confirmations not arriving | Template not approved, or token expired | Meta Business Manager → WhatsApp templates; renew `WHATSAPP_ACCESS_TOKEN` |
| Payment links not marked paid | Webhook secret wrong or URL not registered | Yoco/Paystack dashboard → webhooks → point at `/webhooks/yoco` or `/webhooks/paystack` |
| Jobs piling up | Worker crashed | `select queue, count(*) from jobs where done_at is null group by 1;` then restart the API |

## Daily jobs
- 02:00: retention (recordings, transcripts), expiring old payment links, usage totals
  (`MAINTENANCE_HOUR_SAST`).
- Every 30 minutes: accounting sync (`ACCOUNTING_SYNC_MINUTES`).

## Deploying
1. CI must be green on `main`.
2. Build and push images (`voxen-api`, `voxen-dashboard`, `voxen-agent`).
3. Container Apps: update the image tag (new revision; old one stays until healthy).
4. Migrations run automatically when the API starts. They only add; never edit an
   applied migration.
5. Voice agent: on the agent VM, `docker pull` and restart. Calls in progress finish first.

## Incidents
1. Note the time and what customers see.
2. If calls are failing, set the supplier's phone forwarding back to their own number
   (they keep their landline as the fallback).
3. Fix, then write three lines in `docs/incidents/YYYY-MM-DD.md`: what happened, why, what changes.
4. If personal data may have leaked: POPIA section 22 requires telling the Information
   Regulator and the people affected as soon as reasonably possible. See BACKUP_RESTORE.md
   for restoring data.
