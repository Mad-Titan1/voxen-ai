# WhatsApp message templates

WhatsApp only lets a business start a conversation with an **approved template**.
Create these four in WhatsApp Manager (Meta Business Suite > WhatsApp Manager >
Message templates > Create template). Use the **exact names** below; the
placeholders `{{1}}`, `{{2}}`... must be in the same order. Category: **Utility**.

Create each one in English (`en`). Add Afrikaans (`af`) and isiZulu (`zu`)
versions of the customer templates once a native speaker has checked the wording;
until then Voxen sends English to everyone whose language version is missing.

## voxen_order_confirmation (Utility)

Body:

> Hi, this is {{1}}. We've got your order {{2}}: {{3}}. Total {{4}} incl. VAT, delivery {{5}}. Please tap Confirm, or Change something if it's not right.

Buttons (Quick reply), in this order:
1. `Confirm`
2. `Change something`

Sample values for review: `Mzansi Traders`, `VX-00042`, `2 x Coca-Cola 2L, 3 x Iwisa 10kg`, `R518,79`, `Thursday 17 December`.

## voxen_dispatch_notice (Utility)

> {{1}}: your order {{2}} is on its way for delivery {{3}}.

## voxen_invoice (Utility)

> {{1}}: tax invoice {{2}} for {{3}} is ready: {{4}}

## voxen_staff_alert (Utility)

Sent to the supplier's own staff number (Settings > Alerts), not to customers.

> Voxen alert: {{1}}

## What happens when someone taps

- **Confirm**: the order moves from *awaiting confirmation* to *confirmed* (only
  if the tap comes from a phone number on that customer's account).
- **Change something**: a task appears for staff and they get an alert.
- Any other reply: saved on the order and shown to staff as a task.
- Not confirmed after 2 hours (`CONFIRMATION_CHECK_MINUTES`): a task reminds staff
  to phone the customer.

Customers without WhatsApp get an email (Resend) with a Confirm link instead.
Customers with neither go straight to a staff task.

Test it locally without Meta: `scripts/whatsapp-tap.sh <order_id>`.
