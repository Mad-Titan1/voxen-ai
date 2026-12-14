# Voxen

AI phone sales agent for South African wholesalers and suppliers. It answers trade
customers' calls (spaza shops, restaurants, contractors, salons), takes orders
against their own price list, stock and credit, reads back the VAT-inclusive total,
and confirms on WhatsApp. English, Afrikaans and isiZulu.

> Status: **phase 0 (repo and tooling) and phase 1 (data and seed) done.** See
> [docs/BUILD_PROMPT.md](docs/BUILD_PROMPT.md) for the full plan and phases.

## What's in here

| Folder | What it is | Language |
| --- | --- | --- |
| `apps/api` | Business core: prices, VAT, stock, credit, orders, integrations | Rust (axum, sqlx) |
| `apps/voice-agent` | Live call engine. Talks only; asks the API for everything | Python (LiveKit Agents) |
| `apps/dashboard` | Web app for supplier staff and the founder admin | Next.js, TypeScript |
| `seed/` | Made-up test catalogue for the fake supplier "Mzansi Traders" | JSON |
| `infra/` | Local Postgres and Redis (Docker); Azure Terraform later | |
| `docs/` | Architecture, decisions, setup guide | |

## Quick start

You need Docker, Rust, uv (Python), Node 22 and git. Step-by-step install help for
non-developers is in [docs/SETUP.md](docs/SETUP.md).

```bash
make setup   # install dependencies, create .env
make up      # start Postgres and Redis
make seed    # load Mzansi Traders test data
make dev     # API on :8080, dashboard on :3000, voice agent in dev mode
make test    # run every test
```

Open http://localhost:3000: the page shows the API and database status.
http://localhost:8080/health returns `{"status":"ok", ...}`.

`make help` lists every command.

## Rules that never bend

- Money is integer cents (ZAR). The API calculates every price and total; the voice
  agent only reads them back.
- Every supplier's data is isolated by Postgres row-level security, and tests prove it.
- Test data only until we move to Johannesburg hosting.
