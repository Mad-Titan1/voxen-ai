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

## Phase 2 (Dec 2026)

14. **Speech: Cloudflare Workers AI while building** (Naushad's choice, Dec 14). Deepgram
    Nova-3 (listen) and Aura-2 (speak) served by Cloudflare, through LiveKit's
    Deepgram plugin pointed at Cloudflare's URL. An aiohttp middleware changes the
    plugin's `Authorization: Token` header to the `Bearer` Cloudflare expects. English
    only, no South African accent. `SPEECH_PROVIDER=azure` switches to Azure (en/af/zu),
    which phase 3 needs. To verify on the first real call: that Cloudflare accepts the
    plugin's query parameters (model, language, keyterm) unchanged.
15. **Supplier per request** is the `X-Supplier-Id` header, set from `calls/start`, which
    resolves the dialled number. The API opens an RLS tenant transaction for it, so a
    wrong id can only ever see an empty supplier.
16. **Confidence threshold** for product matches is 0.6, and the top match must lead the
    next by 0.1. Otherwise the agent reads the options and asks. Tuned in phase 3/4.
17. **Unverified callers** (number not on any account) get default-list prices, and their
    order is put `on_hold` with reason `unverified` on submit.
18. **WhatsApp in phase 2** is recorded as a `messages` row with status `fake_sent`. The
    real send comes in phase 5.
19. **Latency** is measured in the agent from the caller's final transcript to the agent
    starting to speak, and stored per agent turn in `call_turns.latency_ms`.
20. **Turn detection** is left to LiveKit's automatic choice; the old turn-detector
    plugin is deprecated in livekit-agents 1.9.
21. **Default LLM** is `claude-haiku-5-5` at temperature 0.2. `LLM_PROVIDER` and
    `LLM_MODEL` switch to Google or OpenAI without code changes.

## Phase 3 (Dec 2026)

22. **Product matching** scores the best of: trigram similarity to what was heard,
    trigram similarity to a normalised form ("2L coke" -> "two litre coke",
    `domain::normalize_query`), and Double Metaphone similarity for sound-alike
    speech-to-text errors ("eye wiser" -> Iwisa). Stored as generated columns.
23. **Learned names.** When a line is added from words that weren't an exact known
    phrase, those words are saved as an unapproved spoken name for staff to approve
    in the dashboard (phase 6). They are not used for matching until approved.
24. **Suggestions**: at most two per order, from different sources where possible
    (usual items missing, often bought together, running specials), in stock only.
25. **Hand-off** always creates a task, even when transferring, so nothing depends
    on the transfer being answered. Transfer only during business hours (supplier
    `settings.hours`, closed on `closed_dates`). Reasons map to task types: large
    order -> quote_request; complaint/return -> credit_request; others -> callback.
26. **Large orders**: above `settings.large_order_cents` (default R50 000 incl. VAT)
    the read-back tells the agent to hand off as a quote request.
27. **Two misunderstandings** (no match, or the caller rejects the offered options,
    twice in a row) make the agent hand off. A successful line resets the count.
28. **API down**: the agent keeps taking the order and writes it to
    `.fallback-orders/YYYY-MM-DD.jsonl` (fsynced), and tells the caller the team will
    confirm. A hang-up mid-order is saved the same way. The dashboard imports these
    in phase 6.
29. **Languages.** Prompts are English instructions plus a per-language rule; the LLM
    speaks Afrikaans or isiZulu and keeps numbers and product names from tool
    results. Greetings with the mandatory disclosure come from the API in all three
    languages (drafts: a native speaker must check them). Switching needs
    `SPEECH_PROVIDER=azure`; on Cloudflare the agent says it's English only.
    Known gap: amounts are spoken from English words; per-language money read-back
    from the API is a follow-up once native speakers review wording.
30. **A/B**: `AB_PERCENT` of calls use `AB_LLM_PROVIDER` / `AB_LLM_MODEL` /
    `AB_SPEECH_PROVIDER`; the variant is stored on `calls.variant`.
31. **Simulated calls (phase 4)**: the sim drives the agent's real tool code
    (`CallTools`) with a scripted policy that follows the prompt's rules, instead of
    a live LLM. That keeps `make sim` free, fast (about 10 s for 240 calls) and
    repeatable in CI. An LLM-driven mode and TTS-audio mode can be added later; they
    need keys and cost money per run.
32. **Price oracle**: the sim checks every price and total against a separate
    Python implementation of the pricing and VAT rules that reads the price list
    straight from Postgres. Any mismatch fails the run.
33. **Spoken product codes**: "M Z one double oh five" and "mz 1005" now match
    product code MZ1005 (`domain::spoken_code`).
34. **Background jobs run inside the API process** (a Postgres queue with
    `FOR UPDATE SKIP LOCKED`, retries with backoff, `failed_at` after 10 tries).
    One container to run; set `JOBS_ENABLED=false` and run more workers later if needed.
35. **Who can confirm**: a WhatsApp Confirm tap only counts when it comes from a
    phone number on the customer's account. Email links are signed with
    `SESSION_SECRET` and need a button press (mail scanners open links).
36. **One WhatsApp number for now** (from `.env`). Inbound texts are routed to the
    supplier that last messaged that number. Per-supplier numbers come with onboarding.
37. **Order numbers**: orders get a readable reference like VX-00042 from one
    global sequence (unique per supplier, may skip numbers). Invoices get their own
    gap-free numbering in phase 7.
38. **Dashboard talks to the API through `/backend`** (a Next.js rewrite), so the
    session cookie is HttpOnly, SameSite=Lax and first-party, and there is no CORS.
    State-changing requests also need the `x-requested-with: voxen` header (CSRF).
39. **Sessions** are random tokens stored as SHA-256 hashes, 30 days, signed out
    everywhere else when two-step sign-in is turned on. Sign-in links work once
    and expire after 15 minutes. TOTP secrets are encrypted with `ENCRYPTION_KEY`.
40. **Two-step sign-in is required for owners and platform admins in production**
    (`REQUIRE_TOTP`, default on only when `APP_ENV=production`).
41. **Roles**: owner (everything), sales (orders, contacts, product names),
    dispatch (picking, dispatch, stock), accounts (customers, credit). Every change
    is written to the audit log with who did it.
42. **Dashboard screens are client-rendered** against the typed API client generated
    from the API's OpenAPI document (`make api-types`; CI fails if it is stale).
    Simpler than forwarding cookies through server components, and the data is
    per-user anyway.
43. **Staff-typed draft orders show in the order list**; agent drafts (call still
    in progress or abandoned) don't.
44. **500 errors never show internal details** to the browser or caller; they go to
    the log.
45. **Sage SA uses its own API** (accounting.sageone.co.za/api/2.0.0), not the global
    Sage API. It authenticates with HTTP Basic (the supplier's Sage login, stored
    encrypted) plus Voxen's API key. Field names were written from Sage's docs and
    must be checked against a Sage sandbox before the first pilot.
46. **Xero has no sales orders.** A confirmed order becomes a DRAFT sales invoice;
    dispatch makes it AUTHORISED. Writes send an `Idempotency-Key`, and refresh
    tokens rotate on every refresh, so each refresh is committed straight away.
47. **One accounting system per supplier at a time.** Connecting a second is refused
    until the first is disconnected.
48. **Voxen always issues full tax invoices** (never abridged), even under R5,000,
    so customers can always claim input VAT.
49. **Invoice and credit note numbers are gap-free** per supplier: a counter row is
    locked inside the issuing transaction, so a rolled-back issue gives the number back.
    Invoices and credit notes can't be updated or deleted (database trigger).
50. **Totals check:** after writing to Sage/Xero we compare their total with ours;
    a difference of more than 1 cent makes a task for staff instead of silently passing.
51. **Accounting failures:** temporary errors retry quietly; after 3 tries, or at once
    for something only a person can fix (wrong password, unlinked customer), staff get
    one task and one alert per order, never one per retry.
52. **Sync pulls, never pushes master data:** customers, products, default prices and
    stock come from the accounting system every 30 minutes (ACCOUNTING_SYNC_MINUTES).
    Voxen-only fields (spoken names, contacts' languages) are never overwritten.
53. **Plans:** Starter R1,499 (500 minutes), Growth R2,999 (1,500), Scale R6,999 (5,000),
    incl. VAT, from the go-to-market plan. Minutes round up per call. Easy to change in
    `billing.rs` once real costs are known.
54. **Payment links:** Yoco when `YOCO_SECRET_KEY` is set, otherwise Paystack, otherwise a
    pretend page. Cash-on-delivery customers get one automatically on confirmation
    (switch off with the `auto_payment_links` setting). Links expire after 14 days.
55. **Call QA reviews** always run rule checks (card numbers, failed lookups, unfinished
    orders, hand-offs). With `ANTHROPIC_API_KEY` set, Claude also reads the transcript;
    the model defaults to `claude-opus-5-5` (`QA_LLM_MODEL` to change, e.g.
    `claude-haiku-5-5` costs far less per call). A refused or cut-off review falls back
    to the rule checks; no fallback model is configured.
56. **Retention:** recordings 90 days by default (30 to 365), transcripts and summaries 12
    months, run daily at 02:00. The storage account also deletes recordings after 365 days
    as a safety net.
57. **Erase keeps orders and invoices** (SARS: 5 years) but removes the person's name,
    number, email, recordings, transcripts and message addresses. The request log stores a
    hash, not the number.
58. **Observability:** Sentry for errors (API and voice agent), OpenTelemetry traces over
    OTLP/HTTP for the API. The dashboard has no Sentry yet (adds a build plugin; revisit
    before launch).
59. **Azure:** one region (South Africa North), zone-redundant where offered; no geo-backup
    (no paired region for Flexible Server), so a weekly export goes to blob storage.
