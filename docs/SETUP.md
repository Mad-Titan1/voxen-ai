# Setup guide (for a non-developer)

This gets Voxen running on your own computer. You do it once. It takes about an hour,
mostly waiting for downloads. Everything here is free.

## 1. Install the tools

Do these in order. After each one, close and reopen your terminal.

**On Windows**, first install WSL (it gives you a Linux terminal, which this project
needs): open PowerShell as administrator, run `wsl --install`, restart, then open
"Ubuntu" from the Start menu. Run every command below inside Ubuntu.

1. **Docker Desktop**: go to https://www.docker.com/products/docker-desktop, click
   Download, install, open it, and leave it running. (Windows: in Docker Desktop
   Settings → Resources → WSL integration, switch on Ubuntu.)
2. **git**: Mac: run `xcode-select --install`. Ubuntu/WSL: `sudo apt update && sudo apt install -y git make build-essential`.
3. **Rust**: run `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh` and press Enter for the defaults.
4. **uv (Python)**: run `curl -LsSf https://astral.sh/uv/install.sh | sh`.
5. **Node.js 22**: go to https://nodejs.org, download the LTS installer, install it.
   (Ubuntu/WSL: `curl -fsSL https://deb.nodesource.com/setup_22.x | sudo -E bash - && sudo apt install -y nodejs`.)

Check them: `docker --version && cargo --version && uv --version && node --version`
should print four versions.

## 2. Get the code

1. Run `git clone https://github.com/Mad-Titan1/voxen-ai.git` (GitHub will ask you to
   sign in, because the repo is private).
2. Run `cd voxen-ai`.

## 3. Start it

```bash
make setup   # first time only: downloads everything (10-20 minutes)
make up      # starts the database
make seed    # loads the fake supplier "Mzansi Traders"
make dev     # starts the API, dashboard and voice agent
```

Open http://localhost:3000 in your browser. You should see **Voxen** and a green
"API: ok (database ok…)" badge. Press `Ctrl+C` in the terminal to stop.

The voice agent will say it is "in dev mode without call keys" until you add the
phase 2 keys below.

To check the ordering works without any keys, run `make secrets`, copy the
`AGENT_SERVICE_TOKEN=...` line into `.env`, restart `make dev`, and in a second
terminal run `make text-call`. It places a scripted 3-product order and prints the
conversation, ending with the VAT-inclusive total and the delivery day.

## 4. Look at the test data (optional)

Run `docker exec -it voxen-postgres-1 psql -U voxen` then, for example,
`select business_name, payment_type from customer_accounts limit 10;`. Type `\q` to
leave.

## Phase 2 keys: talk to the agent

You need three free accounts. Put every value in the `.env` file in the project
folder (open it with any text editor). Never paste keys into a chat. Button names
can change slightly over time; look for the closest match.

### 1. LiveKit Cloud (the phone line / call room)

1. Go to https://cloud.livekit.io and click **Sign up** (Google sign-in is fine).
2. It asks you to create a project: name it `voxen-dev`.
3. In the left menu click **Settings**, then **API Keys**, then **Create key**
   (name it `voxen-local`).
4. Copy the three values it shows into `.env`:
   - **WebSocket URL** (starts with `wss://`) → `LIVEKIT_URL=`
   - **API Key** → `LIVEKIT_API_KEY=`
   - **API Secret** (only shown once) → `LIVEKIT_API_SECRET=`

### 2. Cloudflare Workers AI (the listening and speaking voice)

1. Go to https://dash.cloudflare.com/sign-up and create a free account (no card needed).
2. After signing in, open **Account Home**. Next to your account name click the
   **⋯** menu, choose **Copy account ID**, and paste it into `.env` as
   `CLOUDFLARE_ACCOUNT_ID=`.
3. Click your profile icon (top right) → **Profile** → **API Tokens** →
   **Create Token**.
4. Find the **Workers AI** template and click **Use template**, then
   **Continue to summary** → **Create Token**.
5. Copy the token (only shown once) into `.env` as `CLOUDFLARE_API_TOKEN=`.
6. Leave `SPEECH_PROVIDER=cloudflare`. The free tier covers testing; Cloudflare
   charges about $0.009 per minute of listening past it.

Cloudflare's voices are English only, with an American accent. Afrikaans and
isiZulu move to Azure in phase 3.

### 3. An AI model key (the brain)

1. Go to https://console.anthropic.com and sign up.
2. Click **Billing** and add $5 of credit (a day of testing costs a few rand).
3. Click **API Keys** → **Create Key**, name it `voxen-local`, and copy it into `.env`
   as `ANTHROPIC_API_KEY=`. Leave `LLM_PROVIDER=anthropic`.

### 4. Make a test call

1. Run `make secrets` and copy the `AGENT_SERVICE_TOKEN=` line into `.env` (once).
2. Run `make dev`. The `[agent]` lines should say it registered with LiveKit.
3. Open https://agents-playground.livekit.io, choose **LiveKit Cloud**, sign in and
   pick the `voxen-dev` project, then click **Connect** and allow the microphone.
4. The agent greets you as Mzansi Traders. Because a browser has no phone number,
   it will ask for your account number: say "SPA 001", then order, for example,
   "two Coke two litre, three Iwisa ten kilo, and four Sunlight liquid".
5. After the call, the order, every transcript line and its response time are in
   the database (`orders`, `calls`, `call_turns` tables). The dashboard shows them
   from phase 6.

## Phase 3 key: Afrikaans and isiZulu (Azure Speech)

1. Go to https://portal.azure.com and sign in with a Microsoft account. If it's your
   first time, click **Start free** (Microsoft asks for a card to check identity;
   the free Speech tier costs nothing).
2. In the search bar at the top type **Speech service** and open it, then click
   **Create**.
3. Fill in: **Resource group** → *Create new* → `voxen-dev`; **Region** → *South
   Africa North* (if it isn't listed, pick *West Europe*); **Name** → `voxen-speech`;
   **Pricing tier** → *Free F0*. Click **Review + create**, then **Create**.
4. When it says the deployment is complete, click **Go to resource**, then **Keys and
   Endpoint** in the left menu.
5. Copy **KEY 1** into `.env` as `AZURE_SPEECH_KEY=` and **Location/Region** (for
   example `southafricanorth`) as `AZURE_SPEECH_REGION=`.
6. Set `SPEECH_PROVIDER=azure` in `.env` and restart `make dev`. Now the agent greets
   callers in their preferred language and switches when they do.

To compare Cloudflare and Azure on real calls, keep `SPEECH_PROVIDER=cloudflare` and
add `AB_PERCENT=50` and `AB_SPEECH_PROVIDER=azure`: half the calls use each.

## Phase 5 keys: WhatsApp and email confirmations

Without these keys everything still works: messages are "fake sent" and written
to the log, and you can pretend to tap Confirm with
`scripts/whatsapp-tap.sh <order id>`.

### 1. WhatsApp Cloud API (Meta), free test number

1. Go to https://developers.facebook.com and log in with Facebook. Click **My Apps**
   > **Create app** > choose **Other** > **Business** > give it a name like "Voxen dev".
2. On the app page, find **WhatsApp** and click **Set up**. Pick or create a business portfolio.
3. Open **WhatsApp > API Setup**. You'll see a free **test phone number**.
   - Copy **Phone number ID** into `.env` as `WHATSAPP_PHONE_NUMBER_ID=`.
   - Click **Generate access token** and copy it as `WHATSAPP_ACCESS_TOKEN=`.
     (This one expires after 24 hours; for longer, create a System User token in
     Business Settings > Users > System users with `whatsapp_business_messaging` permission.)
   - Under **To**, add your own cell number and verify it with the code WhatsApp sends.
     The test number can only message numbers on this list.
4. Open **App settings > Basic**, click **Show** next to **App secret**, and copy it as
   `WHATSAPP_APP_SECRET=`.
5. Make up a long random word for `WHATSAPP_VERIFY_TOKEN=` (any text; you'll type it once more below).
6. Create the four message templates in `docs/WHATSAPP_TEMPLATES.md`
   (WhatsApp Manager > Message templates). Approval usually takes minutes.
7. Meta must be able to reach your computer for button taps. Install Cloudflare's free
   tunnel (`brew install cloudflared` on Mac, or see
   https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads/),
   run `cloudflared tunnel --url http://localhost:8080`, and copy the
   `https://...trycloudflare.com` address it prints. Put it in `.env` as `API_PUBLIC_URL=`.
8. Back in **WhatsApp > Configuration** > **Webhook** > **Edit**: Callback URL is your
   tunnel address plus `/webhooks/whatsapp`, Verify token is the word from step 5.
   Click **Verify and save**, then **Manage** and subscribe to **messages**.
9. Restart `make dev`. In the test data, make your own number a contact with WhatsApp
   turned on (dashboard > Customers, from phase 6), place an order, and tap Confirm.

### 2. Resend (email fallback and staff alerts)

1. Sign up at https://resend.com (free tier: 3 000 emails a month).
2. **API Keys** > **Create API key** (Sending access). Copy it as `RESEND_API_KEY=`.
3. While testing, set `EMAIL_FROM=Voxen <onboarding@resend.dev>`. Resend's test sender
   only delivers to the email you signed up with. Later, add your own domain under
   **Domains** and use an address on it.

## Phase 6: the dashboard

Open http://localhost:3000 after `make dev`. Sign in with `owner@mzansi.test` (the
test owner). Without email keys the sign-in link is shown on the screen instead of
emailed. Owners are asked to turn on two-step sign-in with an authenticator app
(Google Authenticator, Microsoft Authenticator); in development you can skip that
by putting `REQUIRE_TOTP=false` in `.env`. In production it is always on for owners.

### Optional: "Sign in with Google"

1. Go to https://console.cloud.google.com and create a project called Voxen.
2. **APIs & Services → OAuth consent screen**: choose **External**, fill in the app
   name and your email, save. Add your own Google address under **Test users**.
3. **APIs & Services → Credentials → Create credentials → OAuth client ID**:
   type **Web application**. Under **Authorised redirect URIs** add
   `http://localhost:3000/auth/google/callback`.
4. Copy the **Client ID** into `GOOGLE_OAUTH_CLIENT_ID=` and the **Client secret** into
   `GOOGLE_OAUTH_CLIENT_SECRET=` in `.env`, then restart `make dev`.

Google sign-in only works for emails that already have a Voxen account (invite people
from **Settings → Team**).

## Phase 7: Sage or Xero (optional, for testing with a real accounting system)

You can try everything without keys: set `ACCOUNTING_FAKE=true` in `.env` and
Voxen uses a pretend accounting system. For the real thing:

**Sage Business Cloud Accounting (South Africa)**
1. Go to https://www.sage.com/en-za/ and start a free 30-day trial of Sage
   Business Cloud Accounting (use made-up test data only).
2. Ask Sage for an API key: in Sage, open **Help** (the ? icon) → **Contact us**
   and request "an API key for an integration" (Sage SA issues these by email).
3. Put it in `.env` as `SAGE_ZA_API_KEY=...`.
4. In the Voxen dashboard: **Settings → Connections → Connect Sage**, and sign in
   with the Sage trial's email and password.

**Xero**
1. Sign up for a free Xero account at https://www.xero.com/za/ and choose the
   **Demo Company** (it's free and full of fake data).
2. Go to https://developer.xero.com/app/manage → **New app**.
   - Integration type: **Web app**
   - Company or application URL: `http://localhost:3000`
   - Redirect URI: `http://localhost:8080/oauth/xero/callback`
3. Open the app → **Configuration** → **Generate a secret**.
4. Put the **Client id** in `XERO_CLIENT_ID` and the secret in `XERO_CLIENT_SECRET`.
5. Restart the API, then **Settings → Connections → Connect Xero** and pick the
   Demo Company.

Customers and products sync within a minute and then every 30 minutes. Confirmed
orders go across as sales orders (Sage) or draft invoices (Xero); dispatch turns them
into tax invoices. If you'd rather Voxen issue SARS tax invoices itself, choose
"Voxen" under **Who makes tax invoices?** (your VAT number and address must be set
under Settings → Business).

## Phase 8: billing, payment links, call reviews, monitoring (all optional)

Everything works without these keys: billing runs in test mode, payment links open a
pretend page, and call reviews use rule checks only.

**Yoco (payment links for cash-on-delivery customers)**
1. Sign up at https://www.yoco.com/za/ and open the **Yoco portal** → **Sales** → **Payment gateway**.
2. Copy the **test secret key** (starts `sk_test_`) into `YOCO_SECRET_KEY`.
3. Webhooks: in the same area add `https://<your API address>/webhooks/yoco` and copy the
   signing secret (starts `whsec_`) into `YOCO_WEBHOOK_SECRET`. (Needs a public address,
   so do this once Voxen is hosted.)

**Paystack (Voxen's own subscriptions)**
1. Sign up at https://paystack.com/za and stay in **Test mode**.
2. **Settings → API Keys & Webhooks**: copy the test secret key into `PAYSTACK_SECRET_KEY`,
   and set the webhook URL to `https://<your API address>/webhooks/paystack`.
3. **Products → Plans → Create plan** three times (Starter R1,499, Growth R2,999, Scale
   R6,999, monthly). Put each plan code (starts `PLN_`) in `PAYSTACK_PLAN_STARTER`,
   `PAYSTACK_PLAN_GROWTH`, `PAYSTACK_PLAN_SCALE`.

**Call reviews by Claude** use the same `ANTHROPIC_API_KEY` as the agent. Set
`QA_LLM_MODEL=claude-haiku-5-5` for a much cheaper review per call.

**Sentry (error alerts)**
1. Sign up at https://sentry.io (free plan), create a project of type **Rust**.
2. Copy the DSN into `SENTRY_DSN`. The voice agent uses the same variable.

**Becoming the founder admin:** after you sign in once, run
`psql "$DATABASE_URL" -c "insert into platform_admins (user_id) select id from users where email = 'you@example.com'"`
and turn on the authenticator app. **Founder admin** then appears in the menu.

## Keys for later phases

When we reach each phase, this guide gets the exact steps and the `.env` line each
key goes in:

| Phase | Account | Cost while building |
| --- | --- | --- |
| 7 | Sage Business Cloud and Xero developer accounts | Free sandboxes |
| 8 | Paystack, Yoco test keys | Free test mode |

Never paste a key into a chat. Put it in the `.env` file in the project folder.
