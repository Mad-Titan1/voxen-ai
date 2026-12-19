# Voxen developer commands. Run `make help` to list them.
SHELL := /bin/bash
DATABASE_URL ?= postgres://voxen:voxen@localhost:5432/voxen
export DATABASE_URL

.PHONY: help setup up down dev seed text-call sim sim-generate test test-api test-agent test-dashboard lint fmt api-types secrets

help: ## List commands
	@grep -E '^[a-z-]+:.*##' $(MAKEFILE_LIST) | awk -F':.*## ' '{printf "  make %-16s %s\n", $$1, $$2}'

setup: ## Install all dependencies (Rust, Python, Node) and create .env
	@[ -f .env ] || cp .env.example .env
	cd apps/api && cargo fetch
	cd apps/voice-agent && uv sync
	cd apps/dashboard && npm ci

up: ## Start Postgres and Redis in Docker
	docker compose -f infra/docker-compose.yml up -d --wait

down: ## Stop Postgres and Redis
	docker compose -f infra/docker-compose.yml down

dev: up ## Start everything: Postgres, Redis, API, dashboard, voice agent
	./scripts/dev.sh

seed: ## Load the fake supplier "Mzansi Traders" (safe to run again)
	cd apps/api && cargo run -q -p db --bin seed

text-call: ## Scripted 3-product English order through the agent tools (API must be running)
	cd apps/voice-agent && uv run python -m voice_agent.text_call

sim: ## Run 200+ simulated callers on a fresh copy of the test data and print the report
	./scripts/sim.sh

sim-generate: ## Rewrite the simulated caller scripts from the seed data
	./scripts/sim.sh generate

test: test-api test-agent test-dashboard ## Run every test

test-api: ## Rust tests (needs Postgres running)
	cd apps/api && cargo test --workspace

test-agent: ## Python tests
	cd apps/voice-agent && uv run pytest -q

test-dashboard: ## Dashboard type check and build
	cd apps/dashboard && npm run -s typecheck && npm run -s build

lint: ## All linters, exactly as CI runs them
	cd apps/api && cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings
	cd apps/voice-agent && uv run ruff format --check . && uv run ruff check . && uv run pyright
	cd apps/dashboard && npm run -s lint

fmt: ## Auto-format all code
	cd apps/api && cargo fmt --all
	cd apps/voice-agent && uv run ruff format . && uv run ruff check --fix .

api-types: ## Regenerate the dashboard's TypeScript API types from the Rust API
	cd apps/api && SQLX_OFFLINE=true cargo run -q -p server --bin export-openapi > ../dashboard/lib/api/openapi.json
	cd apps/dashboard && npx openapi-typescript lib/api/openapi.json -o lib/api/schema.d.ts

secrets: ## Print fresh random values for SESSION_SECRET, ENCRYPTION_KEY, AGENT_SERVICE_TOKEN
	@echo "SESSION_SECRET=$$(openssl rand -hex 32)"
	@echo "ENCRYPTION_KEY=$$(openssl rand -base64 32)"
	@echo "AGENT_SERVICE_TOKEN=$$(openssl rand -hex 32)"
