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

The voice agent will say it is "in dev mode without call keys". That is expected
until phase 2.

## 4. Look at the test data (optional)

Run `docker exec -it voxen-postgres-1 psql -U voxen` then, for example,
`select business_name, payment_type from customer_accounts limit 10;`. Type `\q` to
leave.

## Keys you will need later

You don't need any yet. When we reach each phase, this guide will get the exact
click-by-click steps and the `.env` line each key goes in:

| Phase | Account | Cost while building |
| --- | --- | --- |
| 2 | LiveKit Cloud (calls) | Free plan |
| 2 | Microsoft Azure Speech (voices, en/af/zu) | Free tier |
| 2 | One LLM API key (Anthropic, Google or OpenAI) | Pay as you go, a few rand a day of testing |
| 5 | Meta WhatsApp Cloud API, Resend (email) | Free test numbers / free tier |
| 7 | Sage Business Cloud and Xero developer accounts | Free sandboxes |
| 8 | Paystack, Yoco test keys | Free test mode |

Never paste a key into a chat. Put it in the `.env` file in the project folder.
