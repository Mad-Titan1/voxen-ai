# Architecture

```
Caller ──phone/SIP──▶ LiveKit (SIP + rooms)
                          │ audio
                          ▼
                 voice-agent (Python, LiveKit Agents)
                 STT (Azure) → LLM (tools) → TTS (Azure)
                          │ every tool call = HTTPS + service token
                          ▼
                 api (Rust, axum) ──▶ Postgres (RLS) / Redis
                   │      └──▶ job worker (Postgres queue)
                   │                 ├─ Sage Business Cloud / Xero
                   │                 ├─ WhatsApp Cloud API / Resend
                   │                 └─ Paystack / Yoco
                   ▼
           dashboard (Next.js)  ◀── supplier staff + founder admin
```

## Rust workspace (`apps/api`)

| Crate | Job | Built in |
| --- | --- | --- |
| `domain` | Pure rules, no IO: money and VAT rounding, price tiers and specials, order totals, credit holds, delivery days | Phase 1 ✓ |
| `db` | Migrations, `begin_tenant` (RLS-scoped transactions), queries, seed generator | Phase 1 ✓ |
| `server` | axum routes, OpenAPI (`/openapi.json`), auth | Phase 0 ✓ (health only) |
| `integrations` | `AccountingProvider`, `MessagingProvider`, `PaymentProvider` traits, real + fake | Phases 5, 7, 8 |
| `jobs` | Postgres job queue (`FOR UPDATE SKIP LOCKED`) and workers | Phase 5 |

## Tenant isolation

Every tenant table has `supplier_id` and an RLS policy
`supplier_id = current_supplier_id()`. The API connects as the schema owner, and for
every request that acts for a supplier it calls `db::begin_tenant`, which runs
`SET LOCAL ROLE voxen_app` and sets `app.supplier_id` for that transaction only.
`voxen_app` is not the table owner and has no BYPASSRLS, so:

- rows of other suppliers are invisible, even when asked for by id;
- inserts or updates that would write another supplier's id are rejected;
- with no supplier set, every tenant table looks empty;
- platform tables (`users`, `jobs`, `platform_admins`) are not granted at all.

`apps/api/crates/db/tests/rls.rs` proves each of these, and also fails if a future
migration adds a `supplier_id` table without RLS.

Issued invoices and credit notes are immutable (a trigger blocks update and delete
for every role), as SARS requires.

## Money

- Integer cents everywhere (`bigint`). VAT rate in basis points (1500 = 15%), stored on
  each order line at the time of sale.
- Line total = qty × unit price excl. VAT. VAT is rounded once per VAT rate on the
  document, half away from zero. Zero-rated lines (brown bread, maize meal) use rate 0.
- Price = highest price-list tier whose `min_qty` ≤ qty, then any active special. A
  special never raises the price or takes it below zero.

## Credit and delivery

- COD customers are never held (they pay by link). Account customers are held if any
  amount is overdue, or if balance + this order would pass the credit limit.
- Each route day has a cut-off on the previous day (e.g. "order by Monday 14:00 for
  Tuesday"). Same-day delivery is never offered; closed dates (public holidays) are
  skipped.

## Times

UTC in the database, shown in Africa/Johannesburg (UTC+2, no daylight saving).
