# Cursor build prompt: AI phone sales agent for SA wholesalers

> **How to use this:** Open an empty folder in Cursor, open Agent mode, and paste everything below the line into the chat. Cursor will build in phases and stop after each one for you to test. When a phase is done, reply "next phase". Save this file in the repo as `docs/BUILD_PROMPT.md` so Cursor can re-read it later.

---

You are the lead engineer building a production product from an empty repository. Read this whole brief before writing any code. Build it **phase by phase** (section 9). At the end of each phase, stop, list what you built, show me exactly how to run and test it, and wait for me to say "next phase". Never skip ahead, and never fake a phase as done.

## 1. Product goal

Build an **AI phone sales agent for South African wholesalers and suppliers** (working name: "OrderLine"; keep the name in one config constant so it can change).

The agent answers a supplier's trade customers on the phone (spaza shops, restaurants, contractors, salons) and works like a good sales rep:

- Recognises the customer's account from their phone number.
- Takes orders by product name, product code, or the slang "spoken name" customers use ("Coke two litre", "the green Handy Andy", "forty-two five cement").
- Uses the customer's own price list, checks stock and credit limit, offers substitutes, suggests "the usual" and this week's specials.
- Sets the delivery day from the customer's route.
- Reads back the order with the VAT-inclusive total, then sends a WhatsApp confirmation with a Confirm button.
- Pushes the confirmed order into the supplier's accounting system (Sage Business Cloud Accounting SA, or Xero) as a sales order, and the invoice is created on dispatch.
- Speaks **English (en-ZA), Afrikaans (af-ZA) and isiZulu (zu-ZA)** and switches language mid-call.
- Hands off to a human (transfer during hours, message plus callback task after hours) whenever it is unsure. It **never guesses** a product, price or quantity.

Supplier staff use a web dashboard (Orders, Calls, Customers, Products, Settings). I (the founder) use an internal admin area.

Positioning: compete with Agent Help, Jobix, Vapi, Retell and similar by being built for one vertical (SA wholesale), speaking African languages, pricing in rand, keeping data in South Africa, and being WhatsApp-first.

## 2. Non-negotiable architecture decisions

These are decided. Do not change them or suggest alternatives unless something is impossible, and if so, stop and tell me why.

| Part | Decision |
| --- | --- |
| Live call engine | **Python** on **LiveKit Agents** (latest stable 1.x). It only handles the conversation. It holds **no business logic**. Every lookup and decision is a call to the Rust API. |
| Business core | **Rust**: `axum` + `tokio` + `sqlx` (Postgres) + `serde` + `tracing`. All products, prices, stock, credit, orders, invoices, integrations and jobs live here. |
| Dashboard | **Next.js (App Router) + TypeScript + Tailwind + shadcn/ui**. Talks only to the Rust API. |
| Database | **Postgres 16** with row-level security per supplier (tenant). Redis for caching and rate limits. Postgres-backed job queue (no extra broker). |
| Telephony | LiveKit server + LiveKit SIP. During development: **LiveKit Cloud free plan** and browser/phone-app test calls, no paid phone number yet. Later: self-hosted LiveKit in Azure Johannesburg with an SA SIP trunk (Twilio ZA, Vox or Wanatel). |
| Speech | **Azure Speech** (STT and TTS) through LiveKit's Azure plugin, locales en-ZA, af-ZA, zu-ZA. ElevenLabs as an optional premium voice. Keep the speech provider swappable. |
| LLM | Swappable behind config. Candidates: Claude Haiku (latest), Gemini Flash, an OpenAI mini model. Default to the one set in env. Low temperature, tool calling. |
| Messaging | WhatsApp Cloud API (Meta) for confirmations and alerts; Resend for email. |
| Payments | Paystack (our subscriptions, plus payment links), Yoco payment links for COD customers. |
| Later only | A small C# Windows connector for desktop Sage Pastel Partner / Sage 200 Evolution (phase V2, do not build now). |

**Budget rule:** while building, everything must run on free tiers or locally (Docker Postgres/Redis, LiveKit Cloud free, Azure Speech free tier, pay-as-you-go LLM). Use **made-up test data only** until we move to Johannesburg hosting. Infrastructure-as-code for Azure South Africa North is written later (phase 8) but not applied until I say so.

**Look up current docs** for LiveKit Agents, the Azure plugin, WhatsApp Cloud API, Sage Business Cloud Accounting SA API and Xero API before using them. Do not rely on memory for SDK method names or versions. Pin exact versions in lockfiles.

## 3. System architecture

```
Caller ──phone/SIP──▶ LiveKit (SIP + rooms)
                          │ audio
                          ▼
                 voice-agent (Python, LiveKit Agents)
                 STT (Azure) → LLM (tools) → TTS (Azure)
                          │ every tool call = HTTPS + service token
                          ▼
                 api (Rust, axum) ──▶ Postgres (RLS) / Redis
                   │      │      └──▶ job worker (Rust, same binary or separate)
                   │      │                 ├─ Sage Business Cloud / Xero sync
                   │      │                 ├─ WhatsApp Cloud API / Resend
                   │      │                 └─ Paystack / Yoco
                   ▼
           dashboard (Next.js)  ◀── supplier staff + founder admin
```

Rules:

- The voice agent calls the API with a **service token** plus `supplier_id` and `call_id`. The API enforces tenancy, not the agent.
- The API is the **single source of truth** for prices, totals and VAT. The LLM never calculates money. It reads totals back from API responses.
- Every external provider sits behind a Rust trait (`AccountingProvider`, `MessagingProvider`, `PaymentProvider`, `SpeechConfig` in Python) with a fake implementation for tests.
- All money is stored as **integer cents (ZAR)**. VAT rate is a setting (default 15%), stored per order line at time of sale.
- All timestamps are UTC in the database, displayed in Africa/Johannesburg.

## 4. Folder structure (monorepo)

```
/
├── apps/
│   ├── voice-agent/            # Python, managed with uv
│   │   ├── src/voice_agent/
│   │   │   ├── main.py         # LiveKit worker entrypoint
│   │   │   ├── agent.py        # Agent class, instructions, session setup
│   │   │   ├── tools.py        # @function_tool wrappers → Rust API
│   │   │   ├── api_client.py   # typed httpx client for the Rust API
│   │   │   ├── prompts/        # system prompt templates per language
│   │   │   └── config.py
│   │   ├── tests/
│   │   └── pyproject.toml
│   ├── api/                    # Rust cargo workspace
│   │   ├── crates/
│   │   │   ├── domain/         # pure business logic: pricing, VAT, credit, matching. No IO.
│   │   │   ├── db/             # sqlx queries, migrations, RLS helpers
│   │   │   ├── integrations/   # sage, xero, whatsapp, resend, paystack, yoco (traits + impls + fakes)
│   │   │   ├── jobs/           # Postgres job queue + workers
│   │   │   └── server/         # axum routes, auth, OpenAPI (utoipa)
│   │   ├── migrations/
│   │   └── Cargo.toml
│   └── dashboard/              # Next.js
│       ├── app/(auth)/ app/(supplier)/orders|calls|customers|products|settings|reports/ app/admin/
│       ├── components/ lib/api/ (generated client from OpenAPI)
│       └── package.json
├── tests/
│   └── sim-calls/              # simulated caller scripts + runner + scoring
├── seed/                       # fake supplier "Mzansi Traders": 200 products, 50 customers, routes, price lists
├── infra/
│   ├── docker-compose.yml      # postgres, redis, (optional) local livekit
│   └── terraform/              # Azure South Africa North (phase 8, not applied)
├── docs/                       # BUILD_PROMPT.md, ARCHITECTURE.md, runbooks, setup guides
├── .github/workflows/          # CI: fmt, clippy, tests for all three apps
├── .env.example
├── Makefile                    # make dev, make test, make seed, make sim
└── README.md
```

## 5. Data model (Postgres)

Every tenant table has `supplier_id uuid not null` and an RLS policy `supplier_id = current_setting('app.supplier_id')::uuid`. Every table has `id uuid pk default gen_random_uuid()`, `created_at`, `updated_at`. Write these as sqlx migrations.

| Table | Key columns |
| --- | --- |
| `suppliers` | name, trading_name, vat_number, address, timezone, plan, status, settings jsonb (hours, cut-off times, min order, greeting, languages, transfer_number) |
| `users` | email, name, 2fa fields; `memberships` (user_id, supplier_id, role: owner / sales / dispatch / accounts); `platform_admins` |
| `phone_numbers` | supplier_id, e164, provider, livekit_dispatch_rule, active |
| `customer_accounts` | supplier_id, account_code, business_name, vat_number, billing/delivery address, route_id, price_list_id, credit_limit_cents, balance_cents, overdue_cents, terms, payment_type (account / cod), external_ref (Sage/Xero id), status |
| `customer_contacts` | customer_account_id, name, phone_e164, whatsapp_opt_in, can_order, can_hear_balance, preferred_language |
| `products` | supplier_id, sku, description, brand, pack_size, unit, vat_applicable, active, external_ref |
| `product_spoken_names` | product_id, phrase, language, source (staff / learned), approved bool |
| `price_lists` / `price_list_items` | name; product_id, price_excl_vat_cents, min_qty |
| `stock_levels` | product_id, warehouse, on_hand, reserved, synced_at |
| `substitutions` | product_id, substitute_product_id, rank |
| `routes` / `route_days` | name; weekday, cut_off_time |
| `specials` | product_id, discount_type, value, starts_at, ends_at, pitch_text |
| `suggestion_rules` | type (usual / frequently_bought_with / special / new_line), config jsonb |
| `orders` | supplier_id, customer_account_id, contact_id, call_id, status (draft / awaiting_confirmation / confirmed / on_hold / sent_to_accounting / picked / dispatched / cancelled), hold_reason, delivery_date, delivery_type, subtotal_cents, vat_cents, total_cents, verified_caller bool, external_ref |
| `order_lines` | order_id, product_id, qty, unit_price_excl_vat_cents, vat_rate_bp, line_total_cents, spoken_text, match_confidence, source (spoken / usual / suggestion / special) |
| `holds` | order_id, reason (credit / overdue / unverified / unclear_line / accounting_down), resolved_by, resolved_at |
| `calls` | supplier_id, direction, from_e164, to_e164, customer_account_id, language_detected, started_at, ended_at, duration_s, recording_url, summary, outcome (order / enquiry / message / transfer / abandoned), qa_flagged, cost_cents |
| `call_turns` | call_id, speaker (caller / agent / tool), text_original, text_english, language, started_ms, latency_ms, tool_name, tool_payload jsonb |
| `tasks` | supplier_id, type (callback / message / quote_request / credit_request / new_lead), customer/contact refs, body, status, assigned_to |
| `messages` | channel (whatsapp / email), template, to, status, provider_id, order_id |
| `outbound_opt_outs` | phone_e164, opted_out_at (V2 use, table now) |
| `accounting_connections` | provider (sage_za / xero), encrypted tokens, tenant/company id, last_sync_at, status |
| `invoices` | only when we issue them ourselves: sequential number per supplier with no gaps, immutable after issue, credit_notes table |
| `subscriptions` / `usage_records` | Paystack plan, minutes used per month |
| `prompt_versions` | supplier_id, language, body, created_by, active |
| `audit_log` | actor, action, entity, entity_id, at, ip |
| `jobs` | queue, payload jsonb, run_at, attempts, last_error, locked_until |

## 6. Agent tools (Rust API endpoints the Python agent calls)

Expose these under `/agent/v1/*`, authenticated by the service token, documented in OpenAPI. Each returns short, speakable JSON plus machine fields.

| Tool | Endpoint | Behaviour |
| --- | --- | --- |
| `identify_caller` | `POST /agent/v1/identify` | From caller number (or spoken account code / business name) return account, contact, language preference, verified flag. Unknown → create `new_lead` task. |
| `search_products` | `POST /agent/v1/products/search` | Fuzzy match on spoken names, descriptions, SKU and this customer's order history (pg_trgm + phonetic). Return top 3 with confidence. Below threshold → agent must ask, never pick. |
| `get_usual_order` | `GET /agent/v1/customers/{id}/usual` | Most common basket from recent orders. |
| `add_line` / `update_line` / `remove_line` | `POST /agent/v1/orders/{id}/lines` etc. | Creates draft order if needed. Applies the customer's price list. Checks stock, returns substitutes if short. |
| `get_suggestions` | `GET /agent/v1/orders/{id}/suggestions` | Max 2 suggestions per call from rules (usual items missing, frequently bought together, active specials). |
| `check_credit` | `GET /agent/v1/orders/{id}/credit` | Over limit or overdue → order goes `on_hold`, accounts alerted. |
| `get_delivery_options` | `GET /agent/v1/orders/{id}/delivery` | Next route day respecting cut-off, or collection. |
| `get_order_summary` | `GET /agent/v1/orders/{id}/summary` | Lines, subtotal, VAT, total as cents and as a speakable string per language. |
| `submit_order` | `POST /agent/v1/orders/{id}/submit` | Status → `awaiting_confirmation`, sends WhatsApp (or email) with Confirm button. |
| `order_status` | `GET /agent/v1/customers/{id}/orders/recent` | For "where's my order?" |
| `price_and_stock` | `POST /agent/v1/products/{id}/availability` | Price for this customer and in-stock yes/no (never exact stock numbers to callers). |
| `transfer_or_message` | `POST /agent/v1/calls/{id}/handoff` | During hours return transfer number; otherwise create callback task. |
| `log_turn` / `end_call` | `POST /agent/v1/calls/{id}/turns`, `/end` | Transcript lines with latency, final outcome and summary. |

## 7. Call behaviour (voice-agent)

- Greeting within ~1 second, in the account's preferred language if known: business name, "I'm the AI order assistant", "this call is recorded". The disclosure is mandatory and must never be removed by prompt settings.
- Detect language from the first utterance and switch on request or when the caller switches. Keep product names as the caller said them.
- Order flow: identify → "same as last time?" → line by line → stock and substitutes → max 2 suggestions → credit check → delivery → full read-back with VAT-inclusive total from the API → submit → WhatsApp sent → goodbye.
- Confirm every line whose match confidence is below the threshold by offering the top 2 or 3 matches. Never guess.
- Allow interruptions (barge-in) and use LiveKit's turn detection.
- Unverified caller (number not on the account): take the order as unverified, share no balances, prices only from the default list.
- Escalate to transfer/message on: caller asks for a person, two misunderstandings in a row, price dispute or discount request, large or unusual order (quote request), complaint or return (credit request task).
- If the API or accounting system is down: keep the order locally on our order screen, apologise, never lose the order.
- Record the call (LiveKit egress to blob storage, local disk in dev). Store each turn with time-to-first-audio latency.
- Prompts live in `prompts/` as templates with supplier settings injected. Store active prompt versions in the DB.

Edge cases table to implement and test: product not recognised, out of stock, over credit limit, overdue, price dispute, large order, asks for a person, unverified caller, accounting down, two misunderstandings.

## 8. Dashboard screens

Left nav: **Orders, Calls, Customers, Products, Settings**, plus **Reports** and, for platform admins, **Admin**.

- **Orders:** live list with status chips; red/amber = needs a person (holds, unclear lines, unverified). Order detail with lines, edit, resolve hold, resend confirmation, push to accounting, print picking slip (PDF), mark picked/dispatched.
- **Calls:** list with outcome, duration, language. Detail: audio player, AI summary, transcript in English with the original language one tap away, linked order.
- **Customers:** account details, contacts and phones, route, price list, credit and balance, usual order, order and call history.
- **Products:** catalogue, stock, prices per list, and the **spoken names editor** (approve learned names, add new ones). Substitutes.
- **Settings:** business hours, cut-offs, routes and delivery days, minimum order, greeting, languages, transfer number, specials and suggestion rules, team members and roles, integrations (Sage / Xero connect via OAuth, WhatsApp, payment links), billing, "Call me now" test button.
- **Today / Reports:** calls, orders, order value, suggestion take-up, lost sales (out of stock), callbacks waiting; monthly report export.
- **Admin (founder only):** create supplier, assign number, set plan; health per supplier (calls, errors, minutes, payments); flagged calls queue; prompt and voice settings with version history.

Sign-in: email magic link (Resend) and Google sign-in, sessions stored in our Postgres. 2FA (TOTP) for owners and admins. Mobile-friendly for warehouse tablets.

## 9. Build phases (stop after each one)

**Phase 0: Repo and tooling.** Monorepo above, Makefile, docker-compose (Postgres + Redis), `.env.example`, CI (cargo fmt, clippy -D warnings, cargo test, ruff, pytest, eslint, tsc, next build), README with setup steps, `docs/ARCHITECTURE.md`.
*Done when:* `make dev` starts Postgres, Redis, API (health route), dashboard (hello page) and the voice agent in dev mode; CI passes.

**Phase 1: Data and seed.** All migrations, RLS, `domain` crate (pricing, VAT rounding, credit, delivery-day logic) with unit tests, seed data for fake supplier "Mzansi Traders" (200 products with spoken names in 3 languages, 50 customers, 3 routes, 2 price lists, specials, 6 months of order history).
*Done when:* `make seed` works, RLS tests prove one supplier cannot read another's rows, VAT and pricing tests pass.

**Phase 2: First talking call.** Agent API endpoints from section 6, Python agent wired to LiveKit Cloud free plan + Azure Speech + LLM, English only. I can call from the LiveKit playground/browser, order 3 products, hear a correct total, and see the order in the DB.
*Done when:* a full English order call works end to end; tool calls are logged; latency per turn is recorded.

**Phase 3: Sales brain and languages.** Fuzzy/phonetic product search, usual order, suggestions, substitutes, credit holds, delivery days, handoff, edge cases in section 7. Afrikaans and isiZulu with mid-call switching. A config switch to A/B the LLMs and voices.
*Done when:* every edge case has a passing test; I can complete an order in all three languages.

**Phase 4: Simulated-call test harness.** `tests/sim-calls`: 200+ scripted callers (YAML) covering codes, slang names, changes, out of stock, credit holds, unknown callers, mixed languages. A runner that drives the agent text-mode (and optionally TTS audio) and scores outcomes against the expected order. `make sim` prints a report.
*Done when:* report shows pass rate, wrong prices/totals (must be 0), and latency stats.

**Phase 5: WhatsApp, email and confirmations.** WhatsApp Cloud API templates (order confirmation with Confirm button, dispatch notice, invoice), webhook for button replies, Resend email fallback, staff alerts. Use fake providers when keys are missing.
*Done when:* tapping Confirm moves the order to `confirmed`.

**Phase 6: Dashboard.** All screens in section 8 against the real API with a generated typed client.
*Done when:* staff can run a day's orders without touching the DB: resolve holds, edit lines, print picking slips, play recordings.

**Phase 7: Accounting integrations.** `AccountingProvider` trait; Sage Business Cloud Accounting (SA edition API) and Xero: OAuth connect, sync customers, products, prices, stock (scheduled jobs), write confirmed orders back as sales orders, create invoice on dispatch. Retries, idempotency keys, and "accounting down" fallback. If we issue invoices ourselves: SARS-compliant full tax invoice (words "Tax Invoice", supplier name/address/VAT no., customer name/address/VAT no. if vendor, sequential serial number, date, description, qty, value, VAT, total), abridged invoice allowed at R5,000 or less, no gaps, immutable, credit notes for returns.
*Done when:* tested against Sage and Xero sandbox accounts with fixtures; sync is idempotent.

**Phase 8: Admin, billing, security, infra.** Founder admin area, Paystack subscriptions and usage metering, Yoco/Paystack payment links for COD customers, audit log, retention jobs (recordings 90 days default, configurable 30 to 365; transcripts 12 months), data-subject lookup and delete tool, Sentry, OpenTelemetry, LLM-based QA review of every call that flags mistakes into the admin queue. Terraform for Azure South Africa North (Container Apps, Postgres Flexible Server, Redis, Blob, Key Vault, 2 VMs for LiveKit + SIP + agent). **Write but do not apply.**
*Done when:* `terraform plan` is clean, a security checklist in `docs/SECURITY.md` is ticked, backup/restore runbook written.

**Later (do not build now):** outbound re-order and win-back calls with opt-out, account balances and statements, isiXhosa and Sesotho, C# Sage Pastel/Evolution connector, quotes, Shopify B2B, multi-branch.

## 10. Environment variables and keys

Create `.env.example` with these, grouped and commented. Missing optional keys must fall back to fake providers, never crash. Never commit real secrets; in production they come from Azure Key Vault.

```
# Core
APP_ENV=development
APP_NAME=OrderLine
APP_BASE_URL=http://localhost:3000
API_BASE_URL=http://localhost:8080
DATABASE_URL=postgres://orderline:orderline@localhost:5432/orderline
REDIS_URL=redis://localhost:6379
SESSION_SECRET=
ENCRYPTION_KEY=                 # 32-byte key for tokens at rest
AGENT_SERVICE_TOKEN=            # shared secret voice-agent → API
DEFAULT_VAT_RATE_BP=1500
TZ_DISPLAY=Africa/Johannesburg

# LiveKit
LIVEKIT_URL=
LIVEKIT_API_KEY=
LIVEKIT_API_SECRET=
LIVEKIT_SIP_TRUNK_ID=           # later

# Speech
AZURE_SPEECH_KEY=
AZURE_SPEECH_REGION=            # southafricanorth when available for your resource
ELEVENLABS_API_KEY=             # optional
LELAPA_API_KEY=                 # optional, mixed isiZulu/English

# LLM (pick one via LLM_PROVIDER)
LLM_PROVIDER=anthropic          # anthropic | google | openai
LLM_MODEL=
ANTHROPIC_API_KEY=
GOOGLE_API_KEY=
OPENAI_API_KEY=

# Messaging
WHATSAPP_PHONE_NUMBER_ID=
WHATSAPP_ACCESS_TOKEN=
WHATSAPP_VERIFY_TOKEN=
WHATSAPP_APP_SECRET=
RESEND_API_KEY=
EMAIL_FROM=

# Accounting
SAGE_ZA_CLIENT_ID=
SAGE_ZA_CLIENT_SECRET=
XERO_CLIENT_ID=
XERO_CLIENT_SECRET=
OAUTH_REDIRECT_BASE=http://localhost:8080/oauth

# Payments
PAYSTACK_SECRET_KEY=
PAYSTACK_PUBLIC_KEY=
YOCO_SECRET_KEY=

# Auth
GOOGLE_OAUTH_CLIENT_ID=
GOOGLE_OAUTH_CLIENT_SECRET=

# Telephony carrier (later)
TWILIO_ACCOUNT_SID=
TWILIO_AUTH_TOKEN=

# Observability
SENTRY_DSN=
OTEL_EXPORTER_OTLP_ENDPOINT=

# Storage
RECORDINGS_STORAGE=local        # local | azure
AZURE_STORAGE_CONNECTION_STRING=
```

## 11. Quality bar and acceptance criteria (for pilot readiness)

- All unit, integration and API tests pass in CI on every push.
- Simulated calls: **≥ 90% handled correctly, 0 wrong prices or totals.**
- Order accuracy (spoken order vs created order): **≥ 98%.**
- Latency (caller stops → agent audio starts): **p50 < 1.0 s, p95 < 1.8 s**, measured on every call.
- Native-speaker scoring: average **≥ 4/5** per language (I run this manually; build the scoring form in admin).
- Load: 20 concurrent calls on the test setup with no latency drop.
- Tenancy: automated tests prove cross-supplier reads and writes are impossible.
- No order is ever lost when the LLM, speech, WhatsApp or accounting provider fails (tested with fault injection).
- AI disclosure and recording notice are spoken on 100% of calls.
- No card numbers are ever spoken, captured or stored (payment is by link only).
- POPIA: data minimised to the LLM (text only, no audio, names/IDs masked where possible), retention jobs run, audit log records recording plays and exports, a data-subject delete tool exists.

## 12. Engineering rules

- Small commits with clear messages; one phase per branch, merged when its "done when" is met.
- Rust: no `unwrap()` in non-test code, `thiserror` for errors, `sqlx` compile-time checked queries, `clippy -D warnings`.
- Python: typed (mypy or pyright strict), ruff, pytest, `httpx` async client, no business logic.
- TypeScript: strict mode, generated API client, no `any`.
- Write tests alongside code, not after. Use fakes for every external provider.
- Keep `docs/` current: ARCHITECTURE.md, SETUP.md (for a non-technical founder, step by step), SECURITY.md, RUNBOOK.md.
- When you need an account or API key from me, stop and give me exact click-by-click steps for getting it, and tell me which `.env` variable it goes in. Never ask me to paste secrets into chat.
- If something in this brief is ambiguous, pick the most sensible option, write the assumption in `docs/DECISIONS.md`, and keep going.

Start now with **Phase 0**. First reply with a short plan for Phase 0 and the exact versions you will pin, then build it.
