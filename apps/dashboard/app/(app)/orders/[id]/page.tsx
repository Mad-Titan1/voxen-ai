"use client";

import Link from "next/link";
import { useParams } from "next/navigation";
import { useState } from "react";

import { ProductPicker } from "@/components/product-picker";
import { useCan } from "@/components/shell";
import { Badge, Button, Card, Empty, ErrorBox, Input, Loading, PageTitle, StatusBadge, Table, Td } from "@/components/ui";
import { api, backendUrl, ok, type Schemas } from "@/lib/api/client";
import { date, dateTime, rand, words } from "@/lib/format";
import { useAction, useApi } from "@/lib/use-api";

const ACTION_LABELS: Record<string, { label: string; variant?: "primary" | "secondary" | "danger"; confirm?: string }> = {
  confirm: { label: "Mark confirmed" },
  send_for_confirmation: { label: "Send to customer to confirm" },
  resend_confirmation: { label: "Resend confirmation", variant: "secondary" },
  release_hold: { label: "Release hold", confirm: "Release this hold? The order goes ahead as normal." },
  mark_picked: { label: "Mark picked" },
  mark_dispatched: { label: "Mark dispatched" },
  push_to_accounting: { label: "Send to accounting", variant: "secondary" },
  cancel: { label: "Cancel order", variant: "danger", confirm: "Cancel this order? This can't be undone." },
};

function LineRow({ line, id, editable, onSaved }: { line: Schemas["OrderLineRow"]; id: string; editable: boolean; onSaved: (o: Schemas["OrderDetail"]) => void }) {
  const [qty, setQty] = useState(String(line.qty));
  const action = useAction();
  const changed = Number(qty) !== line.qty;
  return (
    <tr className={line.unclear ? "bg-amber-50/60" : undefined}>
      <Td>
        <div className="font-medium">{line.description}</div>
        <div className="text-xs text-zinc-500">
          {line.sku}
          {line.pack_size ? ` · ${line.pack_size}` : ""}
          {line.spoken_text ? ` · heard "${line.spoken_text}"` : ""}
        </div>
        {line.unclear ? <Badge tone="amber">check this line</Badge> : null}
        {line.source === "suggestion" ? <Badge tone="blue">suggested by agent</Badge> : null}
        <ErrorBox>{action.error}</ErrorBox>
      </Td>
      <Td>
        {editable ? (
          <div className="flex items-center gap-1">
            <Input type="number" min={1} max={10000} className="w-20" value={qty} onChange={(e) => setQty(e.target.value)} aria-label="Quantity" />
            {changed ? (
              <Button
                variant="secondary"
                busy={action.busy}
                onClick={() =>
                  action.run(async () =>
                    onSaved(await ok(api.PATCH("/api/v1/orders/{id}/lines/{line_id}", { params: { path: { id, line_id: line.id } }, body: { qty: Number(qty) } }))),
                  )
                }
              >
                Save
              </Button>
            ) : null}
          </div>
        ) : (
          <span className="tabular-nums">{line.qty}</span>
        )}
      </Td>
      <Td className="tabular-nums">{rand(line.unit_price_excl_vat_cents)}</Td>
      <Td className="tabular-nums">{rand(line.line_total_cents)}</Td>
      <Td>
        {editable ? (
          <Button
            variant="ghost"
            busy={action.busy}
            onClick={() =>
              action.run(async () => onSaved(await ok(api.DELETE("/api/v1/orders/{id}/lines/{line_id}", { params: { path: { id, line_id: line.id } } }))))
            }
          >
            Remove
          </Button>
        ) : null}
      </Td>
    </tr>
  );
}

export default function OrderPage() {
  const { id } = useParams<{ id: string }>();
  const order = useApi(() => ok(api.GET("/api/v1/orders/{id}", { params: { path: { id } } })), id);
  const action = useAction();
  const canSell = useCan("sales");

  if (order.error) return <ErrorBox>{order.error}</ErrorBox>;
  if (!order.data) return <Loading />;
  const o = order.data;
  const h = o.order;

  const doAction = (name: string) => {
    const meta = ACTION_LABELS[name];
    if (meta?.confirm && !window.confirm(meta.confirm)) return;
    void action.run(async () => order.set(await ok(api.POST("/api/v1/orders/{id}/actions", { params: { path: { id } }, body: { action: name } }))));
  };

  const sendPayLink = () =>
    void action.run(async () => {
      const link = await ok(api.POST("/api/v1/orders/{id}/payment-link", { params: { path: { id } } }));
      window.alert(`Payment link sent to the customer:\n${link.url}`);
      order.reload();
    });

  return (
    <>
      <PageTitle
        sub={
          <>
            {h.customer_name ?? "Unknown caller"}
            {h.account_code ? ` (${h.account_code})` : ""} · created {dateTime(h.created_at)}
          </>
        }
        actions={
          <span className="flex flex-wrap gap-2">
            {!h.paid_at && !["draft", "cancelled"].includes(h.status) && canSell ? (
              <Button variant="secondary" busy={action.busy} onClick={sendPayLink}>
                Send payment link
              </Button>
            ) : null}
            <a className="inline-flex min-h-10 items-center rounded-lg px-4 text-sm font-medium ring-1 ring-zinc-300 hover:bg-zinc-50" href={backendUrl(`/api/v1/orders/${id}/picking-slip.pdf`)} target="_blank" rel="noreferrer">
              Picking slip (PDF)
            </a>
          </span>
        }
      >
        {o.reference} <StatusBadge status={h.status} />
      </PageTitle>
      <div className="grid gap-4 lg:grid-cols-3">
        <div className="space-y-4 lg:col-span-2">
          <Card title="Lines">
            {o.lines.length ? (
              <Table head={["Product", "Qty", "Unit excl. VAT", "Line excl. VAT", ""]}>
                {o.lines.map((l) => (
                  <LineRow key={`${l.id}-${l.qty}`} line={l} id={id} editable={o.editable && canSell} onSaved={order.set} />
                ))}
              </Table>
            ) : (
              <Empty>No lines yet.</Empty>
            )}
            {o.editable && canSell ? (
              <div className="mt-4">
                <ProductPicker
                  placeholder="Add a product: type a name or code"
                  onPick={(p) =>
                    void action.run(async () =>
                      order.set(await ok(api.POST("/api/v1/orders/{id}/lines", { params: { path: { id } }, body: { product_id: p.id, qty: 1 } }))),
                    )
                  }
                />
              </div>
            ) : null}
            <dl className="mt-4 ml-auto grid max-w-xs grid-cols-2 gap-1 text-sm tabular-nums">
              <dt className="text-zinc-600">Subtotal excl. VAT</dt>
              <dd className="text-right">{rand(h.subtotal_cents)}</dd>
              <dt className="text-zinc-600">VAT</dt>
              <dd className="text-right">{rand(h.vat_cents)}</dd>
              <dt className="font-semibold">Total</dt>
              <dd className="text-right font-semibold">{rand(h.total_cents)}</dd>
            </dl>
          </Card>
          {o.messages.length ? (
            <Card title="Messages to the customer">
              <ul className="space-y-2 text-sm">
                {o.messages.map((m) => (
                  <li key={m.id} className="flex flex-wrap justify-between gap-2">
                    <span>
                      <Badge tone={m.direction === "inbound" ? "blue" : "grey"}>{m.channel}</Badge> {m.direction === "inbound" ? "from" : "to"} {m.to}
                      {m.template ? <span className="text-zinc-500"> · {words(m.template)}</span> : null}
                      {m.body ? <span className="block text-zinc-600">{m.body}</span> : null}
                      {m.error ? <span className="block text-red-700">{m.error}</span> : null}
                    </span>
                    <span className="text-xs text-zinc-500">
                      {m.status} · {dateTime(m.created_at)}
                    </span>
                  </li>
                ))}
              </ul>
            </Card>
          ) : null}
        </div>
        <div className="space-y-4">
          <Card title="Next step">
            <ErrorBox>{action.error}</ErrorBox>
            <div className="mt-2 flex flex-col gap-2">
              {o.actions.length ? (
                o.actions.map((a) => (
                  <Button key={a} variant={ACTION_LABELS[a]?.variant ?? "primary"} busy={action.busy} onClick={() => doAction(a)}>
                    {ACTION_LABELS[a]?.label ?? words(a)}
                  </Button>
                ))
              ) : (
                <p className="text-sm text-zinc-500">Nothing to do on this order.</p>
              )}
            </div>
          </Card>
          <Card title="Details">
            <dl className="space-y-2 text-sm">
              <div>
                <dt className="text-zinc-500">Contact</dt>
                <dd>
                  {h.contact_name ?? "–"} {h.contact_phone ? <span className="text-zinc-500">{h.contact_phone}</span> : null}
                  {!h.verified_caller ? <Badge tone="amber">caller not verified</Badge> : null}
                </dd>
              </div>
              <div>
                <dt className="text-zinc-500">Delivery</dt>
                <dd>
                  {date(h.delivery_date)}
                  {h.delivery_address ? <span className="block text-zinc-600">{h.delivery_address}</span> : null}
                </dd>
              </div>
              <div>
                <dt className="text-zinc-500">Confirmed</dt>
                <dd>{h.confirmed_at ? `${dateTime(h.confirmed_at)} by ${words(h.confirmed_via)}` : "Not yet"}</dd>
              </div>
              {h.dispatched_at ? (
                <div>
                  <dt className="text-zinc-500">Dispatched</dt>
                  <dd>{dateTime(h.dispatched_at)}</dd>
                </div>
              ) : null}
              <div>
                <dt className="text-zinc-500">Payment</dt>
                <dd>{h.paid_at ? `Paid ${dateTime(h.paid_at)}` : "Not paid online"}</dd>
              </div>
              <div>
                <dt className="text-zinc-500">Accounting</dt>
                <dd>
                  {words(h.accounting_status)}
                  {h.external_ref ? ` · ${h.external_ref}` : ""}
                  {h.accounting_invoice_ref ? ` · invoice ${h.accounting_invoice_ref}` : ""}
                  {h.accounting_error ? <span className="mt-1 block text-red-700">{h.accounting_error}</span> : null}
                </dd>
              </div>
              {h.invoice_id ? (
                <Link className="block text-emerald-800 underline" href={`/invoices/${h.invoice_id}`}>
                  Tax invoice
                </Link>
              ) : null}
              {h.customer_account_id ? (
                <Link className="block text-emerald-800 underline" href={`/customers/${h.customer_account_id}`}>
                  Customer page
                </Link>
              ) : null}
              {h.call_id ? (
                <Link className="block text-emerald-800 underline" href={`/calls/${h.call_id}`}>
                  Listen to the call
                </Link>
              ) : null}
            </dl>
          </Card>
          {o.holds.length ? (
            <Card title="Holds">
              <ul className="space-y-1 text-sm">
                {o.holds.map((x) => (
                  <li key={x.id}>
                    {words(x.reason)} <span className="text-xs text-zinc-500">{x.resolved_at ? `released ${dateTime(x.resolved_at)}` : "open"}</span>
                  </li>
                ))}
              </ul>
            </Card>
          ) : null}
        </div>
      </div>
    </>
  );
}
