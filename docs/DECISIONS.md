# Decisions and assumptions

Where the build brief was open, this is what we chose and why. Newest at the bottom.

## Phase 0 and 1 (Dec 2026)

1. **Name.** Product is **Voxen** (the brief's "OrderLine" was a placeholder). Set in
   `APP_NAME` / `NEXT_PUBLIC_APP_NAME`, Rust reads `APP_NAME`.
2. **Pinned versions.** Rust 1.97.0 (`rust-toolchain.toml`), axum 0.8.9, tokio 1.54.2,
   sqlx 0.9.1, utoipa 6.0.0; Python 3.13 with livekit-agents 1.9.2 (azure, silero,
   turn-detector plugins) and httpx 0.28.1 via `uv.lock`; Next.js 16.5.1, React
   19.3.1, Tailwind 4.3.3, TypeScript 5.9.3 via `package-lock.json`. Docker images
   `postgres:16-alpine`, `redis:7-alpine`.
3. **VAT rounding.** VAT is calculated per VAT rate on the order total, not per line,
   rounded half away from zero. This matches how Sage and Xero total a document and
   avoids cents drifting on long orders. Lines keep their own rate so mixed
   zero-rated and standard orders work.
4. **Delivery cut-off.** A route day's cut-off time is on the calendar day before
   delivery. No same-day delivery.
5. **Credit.** Overdue beats over-limit as the hold reason. COD customers are never
   credit-held.
6. **RLS mechanism.** One login role (schema owner) plus a `NOLOGIN` role `voxen_app`
   that every tenant transaction switches to with `SET LOCAL ROLE`. Simpler to run
   than two connection pools, and the owner connection stays available for
   migrations, seed and platform-admin work.
7. **`supplier_id` on child tables too** (order lines, contacts, call turns, etc.), so
   every policy is the same one-line check and no policy needs a join.
8. **SQL checking.** sqlx `query!` compile-time checked macros start in phase 2, when
   the API gets real queries (with `.sqlx` offline data committed so CI and builds
   need no database). Phase 1 code (seed, tests) uses runtime-bound queries.
9. **Seed data.** Deterministic generator in Rust (`cargo run -p db --bin seed`), using
   the same `domain` pricing and VAT code as production so historical totals are
   correct by construction. The catalogue lives in `seed/catalogue.json` so it can be
   edited without code. 200 products = 126 catalogue items as sold plus "case of 6"
   versions. All phone numbers use the fake range `+2771000xxxx`.
10. **Afrikaans and isiZulu spoken names** in the seed are first drafts and must be
    checked by native speakers before any pilot.
11. **shadcn/ui** is added in phase 6 with the real screens; phase 0 ships Tailwind only.
12. **Next.js 16 Cache Components** is on (the new default). Pages render dynamic data
    inside `<Suspense>` instead of `dynamic = "force-dynamic"`.
13. **Local without Docker.** `make dev` runs `make up` (Docker) first. If you already
    run Postgres 16 and Redis yourself, `./scripts/dev.sh` starts just the three apps.
