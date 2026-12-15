#!/usr/bin/env bash
# Pretends a customer tapped a WhatsApp button, for testing without Meta.
#   scripts/whatsapp-tap.sh <order_id> [confirm|change]
# Sends a correctly signed webhook to the local API (uses WHATSAPP_APP_SECRET from .env).
set -euo pipefail
cd "$(dirname "$0")/.."
port_from_env="${API_PORT:-}"
[ -f .env ] && { set -a; . ./.env; set +a; }
API_PORT="${port_from_env:-${API_PORT:-8080}}"
order="${1:?usage: whatsapp-tap.sh <order_id> [confirm|change]}"
action="${2:-confirm}"
db="${DATABASE_URL:-postgres://voxen:voxen@localhost:5432/voxen}"
phone=$(psql -qAt "$db" -c "select c.phone_e164 from orders o join customer_contacts c on c.id = o.contact_id where o.id = '${order}'")
[ -n "$phone" ] || { echo "No contact phone for order $order"; exit 1; }
body=$(printf '{"object":"whatsapp_business_account","entry":[{"id":"dev","changes":[{"field":"messages","value":{"messages":[{"from":"%s","id":"wamid.dev%s","type":"button","button":{"payload":"%s:%s","text":"%s"}}]}}]}]}' \
  "${phone#+}" "$RANDOM" "$action" "$order" "$action")
headers=(-H "content-type: application/json")
if [ -n "${WHATSAPP_APP_SECRET:-}" ]; then
  sig=$(printf '%s' "$body" | openssl dgst -sha256 -hmac "$WHATSAPP_APP_SECRET" -hex | sed 's/^.* //')
  headers+=(-H "x-hub-signature-256: sha256=${sig}")
fi
curl -s -o /dev/null -w "Webhook answered %{http_code}\n" "${headers[@]}" -d "$body" "http://localhost:${API_PORT:-8080}/webhooks/whatsapp"
psql -qAt "$db" -c "select 'Order is now: ' || status from orders where id = '${order}'"
