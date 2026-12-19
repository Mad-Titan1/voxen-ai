# Security checklist

Ticked items are built and covered by tests or CI. Unticked items need Naushad,
real accounts, or the move to Azure Johannesburg.

## Data and POPIA
- [x] Every tenant table has Postgres row-level security; the API runs tenant queries as
      `voxen_app` with the supplier set per transaction (`tests/rls.rs`).
- [x] Secrets at rest (Sage passwords, Xero tokens, 2FA secrets) are sealed with AES-256-GCM
      (`ENCRYPTION_KEY`).
- [x] Call recordings deleted after 90 days by default (supplier can choose 30 to 365);
      transcripts and summaries after 12 months (`tests/phase8.rs`).
- [x] Data-subject lookup and erase tool (owner only, typed confirmation, logged by hash).
- [x] Orders and tax invoices kept for SARS (5 years); erase removes the person from them.
- [x] Audit log is append-only for the app role (no UPDATE/DELETE grant).
- [x] Sentry sends no request bodies or personal data (`send_default_pii` off).
- [ ] All production data and backups in Azure South Africa North (infra/azure, not applied).
- [ ] Information Officer registered with the Information Regulator; privacy notice published.
- [ ] Operator agreements signed with each pilot supplier.

## Calls
- [x] The agent says it's an AI and that the call is recorded; prompt settings can't remove it.
- [x] No card numbers spoken, captured or stored: payment by Yoco/Paystack link only; the
      QA review flags any card-like number on a call.
- [x] The LLM never calculates money: prices, VAT and totals come from the API.
- [x] Agent routes need the shared `AGENT_SERVICE_TOKEN`; without it they refuse everything.

## Accounts and web
- [x] Passwordless sign-in links (single use, 15 minutes); owners and admins must use an
      authenticator app (TOTP); platform admin routes refuse sessions without it.
- [x] Session cookie is HttpOnly, SameSite=Lax, Secure in production; CSRF header on writes.
- [x] Roles (owner, sales, dispatch, accounts) checked on every staff route.
- [x] Webhooks are signed and checked: WhatsApp (SHA-256), Paystack (SHA-512), Yoco
      (Standard Webhooks with a 5-minute replay window); each event is handled once.
- [x] 500 errors never show internals to the browser or caller.
- [ ] Rate limiting at the edge (Azure Front Door or Container Apps ingress rules).
- [ ] External penetration test before the first paying customer.

## Infrastructure (infra/azure, written not applied)
- [x] Database, Redis and storage reachable only on the private network.
- [x] Secrets only in Key Vault (RBAC, purge protection), read by a managed identity.
- [x] TLS 1.2+ everywhere; storage public access off; VM disks encrypted at host.
- [x] Zone-redundant Postgres with 35-day point-in-time restore.
- [ ] `terraform plan` reviewed and applied (needs Naushad's Azure subscription).
- [ ] SIP port 5060 narrowed to the chosen SIP provider's IP ranges.
- [ ] Dependabot or Renovate turned on for the repo.
