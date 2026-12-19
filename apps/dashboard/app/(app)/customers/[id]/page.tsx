"use client";

import Link from "next/link";
import { useParams, useRouter } from "next/navigation";
import { useState } from "react";

import { useCan } from "@/components/shell";
import { Badge, Button, Card, Empty, ErrorBox, Field, Input, Loading, PageTitle, Select, StatusBadge, Table, Td } from "@/components/ui";
import { api, ok, type Schemas } from "@/lib/api/client";
import { dateTime, orderRef, parseRand, rand, words } from "@/lib/format";
import { useAction, useApi } from "@/lib/use-api";

type Full = Schemas["CustomerFull"];
type Contact = Schemas["ContactRow"];

function Account({ data, onSaved }: { data: Full; onSaved: (f: Full) => void }) {
  const c = data.customer;
  const canEdit = useCan("accounts");
  const settings = useApi(() => ok(api.GET("/api/v1/settings")), "settings");
  const [f, setF] = useState({
    business_name: c.business_name,
    vat_number: c.vat_number ?? "",
    delivery_address: c.delivery_address ?? "",
    billing_address: c.billing_address ?? "",
    credit: (c.credit_limit_cents / 100).toFixed(2),
    payment_type: c.payment_type,
    terms: c.terms ?? "",
    status: c.status,
    route_id: c.route_id ?? "",
    price_list_id: c.price_list_id ?? "",
  });
  const action = useAction();
  const set = (k: keyof typeof f) => (e: { target: { value: string } }) => setF({ ...f, [k]: e.target.value });

  const save = (e: React.FormEvent) => {
    e.preventDefault();
    const credit = parseRand(f.credit);
    if (credit === null) {
      void action.run(() => Promise.reject(new Error("Credit limit must be an amount like 25000.00")));
      return;
    }
    void action.run(async () =>
      onSaved(
        await ok(
          api.PATCH("/api/v1/customers/{id}", {
            params: { path: { id: c.id } },
            body: {
              business_name: f.business_name,
              vat_number: f.vat_number,
              delivery_address: f.delivery_address,
              billing_address: f.billing_address,
              credit_limit_cents: credit,
              payment_type: f.payment_type,
              terms: f.terms,
              status: f.status,
              route_id: f.route_id || null,
              price_list_id: f.price_list_id || null,
            },
          }),
        ),
      ),
    );
  };

  return (
    <Card title="Account">
      <form onSubmit={save} className="grid gap-3 sm:grid-cols-2">
        <Field label="Business name">
          <Input disabled={!canEdit} value={f.business_name} onChange={set("business_name")} />
        </Field>
        <Field label="VAT number">
          <Input disabled={!canEdit} value={f.vat_number} onChange={set("vat_number")} />
        </Field>
        <Field label="Delivery address">
          <Input disabled={!canEdit} value={f.delivery_address} onChange={set("delivery_address")} />
        </Field>
        <Field label="Billing address">
          <Input disabled={!canEdit} value={f.billing_address} onChange={set("billing_address")} />
        </Field>
        <Field label="Credit limit (R)" hint={`Balance ${rand(c.balance_cents)}, overdue ${rand(c.overdue_cents)}`}>
          <Input disabled={!canEdit} inputMode="decimal" value={f.credit} onChange={set("credit")} />
        </Field>
        <Field label="Pays">
          <Select disabled={!canEdit} value={f.payment_type} onChange={set("payment_type")}>
            <option value="account">On account</option>
            <option value="cod">Cash on delivery</option>
          </Select>
        </Field>
        <Field label="Terms">
          <Input disabled={!canEdit} value={f.terms} onChange={set("terms")} placeholder="30 days" />
        </Field>
        <Field label="Status" hint="On hold: the agent still takes orders but holds them for you.">
          <Select disabled={!canEdit} value={f.status} onChange={set("status")}>
            <option value="active">Active</option>
            <option value="on_hold">On hold</option>
            <option value="closed">Closed</option>
          </Select>
        </Field>
        <Field label="Delivery route">
          <Select disabled={!canEdit} value={f.route_id} onChange={set("route_id")}>
            <option value="">None</option>
            {settings.data?.routes.map((r) => (
              <option key={r.id} value={r.id}>
                {r.name}
              </option>
            ))}
          </Select>
        </Field>
        <Field label="Price list">
          <Select disabled={!canEdit} value={f.price_list_id} onChange={set("price_list_id")}>
            <option value="">Default</option>
            {settings.data?.price_lists.map((p) => (
              <option key={p.id} value={p.id}>
                {p.name}
              </option>
            ))}
          </Select>
        </Field>
        {canEdit ? (
          <div className="sm:col-span-2">
            <ErrorBox>{action.error}</ErrorBox>
            <Button type="submit" busy={action.busy} className="mt-2">
              Save account
            </Button>
          </div>
        ) : null}
      </form>
    </Card>
  );
}

const emptyContact: Schemas["ContactReq"] = { name: "", phone: "", email: "", preferred_language: "en-ZA", can_order: true, can_hear_balance: false, whatsapp_opt_in: true };

function ContactForm({ initial, onSubmit, onCancel, busy }: { initial: Schemas["ContactReq"]; onSubmit: (c: Schemas["ContactReq"]) => void; onCancel: () => void; busy: boolean }) {
  const [c, setC] = useState(initial);
  return (
    <form
      className="grid gap-2 rounded-lg bg-zinc-50 p-3 sm:grid-cols-3"
      onSubmit={(e) => {
        e.preventDefault();
        onSubmit(c);
      }}
    >
      <Field label="Name">
        <Input required value={c.name} onChange={(e) => setC({ ...c, name: e.target.value })} />
      </Field>
      <Field label="Phone" hint="0821234567 or +27821234567">
        <Input value={c.phone ?? ""} onChange={(e) => setC({ ...c, phone: e.target.value })} />
      </Field>
      <Field label="Email">
        <Input type="email" value={c.email ?? ""} onChange={(e) => setC({ ...c, email: e.target.value })} />
      </Field>
      <Field label="Language">
        <Select value={c.preferred_language ?? "en-ZA"} onChange={(e) => setC({ ...c, preferred_language: e.target.value })}>
          <option value="en-ZA">English</option>
          <option value="af-ZA">Afrikaans</option>
          <option value="zu-ZA">isiZulu</option>
        </Select>
      </Field>
      <div className="flex flex-col justify-end gap-1 text-sm sm:col-span-2">
        <label className="flex items-center gap-2">
          <input type="checkbox" checked={c.can_order ?? true} onChange={(e) => setC({ ...c, can_order: e.target.checked })} /> Can place orders
        </label>
        <label className="flex items-center gap-2">
          <input type="checkbox" checked={c.can_hear_balance ?? false} onChange={(e) => setC({ ...c, can_hear_balance: e.target.checked })} /> Can hear the account balance
        </label>
        <label className="flex items-center gap-2">
          <input type="checkbox" checked={c.whatsapp_opt_in ?? false} onChange={(e) => setC({ ...c, whatsapp_opt_in: e.target.checked })} /> Agreed to WhatsApp messages
        </label>
      </div>
      <div className="flex gap-2 sm:col-span-3">
        <Button type="submit" busy={busy}>
          Save contact
        </Button>
        <Button type="button" variant="ghost" onClick={onCancel}>
          Cancel
        </Button>
      </div>
    </form>
  );
}

function Contacts({ data, onChanged }: { data: Full; onChanged: (f?: Full) => void }) {
  const canEdit = useCan("accounts", "sales");
  const [editing, setEditing] = useState<string | "new" | null>(null);
  const action = useAction();
  const toReq = (c: Contact): Schemas["ContactReq"] => ({
    name: c.name,
    phone: c.phone_e164 ?? "",
    email: c.email ?? "",
    preferred_language: c.preferred_language,
    can_order: c.can_order,
    can_hear_balance: c.can_hear_balance,
    whatsapp_opt_in: c.whatsapp_opt_in,
  });
  return (
    <Card title="Contacts" actions={canEdit && editing === null ? <Button variant="secondary" onClick={() => setEditing("new")}>Add contact</Button> : null}>
      <ErrorBox>{action.error}</ErrorBox>
      {editing === "new" ? (
        <ContactForm
          initial={emptyContact}
          busy={action.busy}
          onCancel={() => setEditing(null)}
          onSubmit={(c) =>
            void action.run(async () => {
              onChanged(await ok(api.POST("/api/v1/customers/{id}/contacts", { params: { path: { id: data.customer.id } }, body: c })));
              setEditing(null);
            })
          }
        />
      ) : null}
      {data.contacts.length ? (
        <ul className="divide-y divide-zinc-100 text-sm">
          {data.contacts.map((c) =>
            editing === c.id ? (
              <li key={c.id} className="py-2">
                <ContactForm
                  initial={toReq(c)}
                  busy={action.busy}
                  onCancel={() => setEditing(null)}
                  onSubmit={(body) =>
                    void action.run(async () => {
                      await ok(api.PUT("/api/v1/contacts/{id}", { params: { path: { id: c.id } }, body }));
                      setEditing(null);
                      onChanged();
                    })
                  }
                />
              </li>
            ) : (
              <li key={c.id} className="flex flex-wrap items-center justify-between gap-2 py-2">
                <span>
                  <span className="font-medium">{c.name}</span> <span className="text-zinc-500">{c.phone_e164}</span> <span className="text-zinc-500">{c.email}</span>{" "}
                  <Badge>{c.preferred_language}</Badge> {c.can_order ? null : <Badge tone="amber">can&apos;t order</Badge>}{" "}
                  {c.whatsapp_opt_in ? <Badge tone="green">WhatsApp</Badge> : null}
                </span>
                {canEdit ? (
                  <span className="flex gap-1">
                    <Button variant="ghost" onClick={() => setEditing(c.id)}>
                      Edit
                    </Button>
                    <Button
                      variant="ghost"
                      onClick={() => {
                        if (!window.confirm(`Remove ${c.name}?`)) return;
                        void action.run(async () => {
                          await ok(api.DELETE("/api/v1/contacts/{id}", { params: { path: { id: c.id } } }));
                          onChanged();
                        });
                      }}
                    >
                      Remove
                    </Button>
                  </span>
                ) : null}
              </li>
            ),
          )}
        </ul>
      ) : (
        <Empty>No contacts. The agent recognises callers by these phone numbers.</Empty>
      )}
    </Card>
  );
}

export default function CustomerPage() {
  const { id } = useParams<{ id: string }>();
  const router = useRouter();
  const full = useApi(() => ok(api.GET("/api/v1/customers/{id}", { params: { path: { id } } })), id);
  const canSell = useCan("sales");
  const action = useAction();
  if (full.error) return <ErrorBox>{full.error}</ErrorBox>;
  if (!full.data) return <Loading />;
  const d = full.data;
  const startOrder = () =>
    void action.run(async () => {
      const o = await ok(api.POST("/api/v1/orders", { body: { customer_account_id: id, contact_id: d.contacts[0]?.id ?? null } }));
      router.push(`/orders/${o.order.id}`);
    });

  return (
    <>
      <PageTitle
        sub={
          <>
            {d.customer.account_code} · <StatusBadge status={d.customer.status} /> {d.customer.payment_type === "cod" ? <Badge>COD</Badge> : null}
          </>
        }
        actions={
          canSell ? (
            <Button onClick={startOrder} busy={action.busy}>
              Start an order
            </Button>
          ) : null
        }
      >
        {d.customer.business_name}
      </PageTitle>
      <ErrorBox>{action.error}</ErrorBox>
      <div className="grid gap-4 lg:grid-cols-3">
        <div className="space-y-4 lg:col-span-2">
          <Account key={JSON.stringify(d.customer)} data={d} onSaved={full.set} />
          <Contacts data={d} onChanged={(f) => (f ? full.set(f) : full.reload())} />
        </div>
        <div className="space-y-4">
          <Card title="Usual order">
            {d.usual.length ? (
              <ul className="space-y-1 text-sm">
                {d.usual.map((u) => (
                  <li key={u.product_id} className="flex justify-between gap-2">
                    <span>{u.description}</span>
                    <span className="tabular-nums text-zinc-600">× {u.qty}</span>
                  </li>
                ))}
              </ul>
            ) : (
              <Empty>Not enough orders yet.</Empty>
            )}
          </Card>
          <Card title="Recent orders">
            {d.orders.length ? (
              <Table head={["Order", "Status", "Total"]}>
                {d.orders.map((o) => (
                  <tr key={o.id}>
                    <Td>
                      <Link className="text-emerald-800 underline" href={`/orders/${o.id}`}>
                        {orderRef(o.order_number)}
                      </Link>
                      <div className="text-xs text-zinc-500">{dateTime(o.created_at)}</div>
                    </Td>
                    <Td>
                      <StatusBadge status={o.status} />
                    </Td>
                    <Td className="tabular-nums">{rand(o.total_cents)}</Td>
                  </tr>
                ))}
              </Table>
            ) : (
              <Empty>No orders yet.</Empty>
            )}
          </Card>
          <Card title="Recent calls">
            {d.calls.length ? (
              <ul className="space-y-1 text-sm">
                {d.calls.map((c) => (
                  <li key={c.id}>
                    <Link className="text-emerald-800 underline" href={`/calls/${c.id}`}>
                      {dateTime(c.started_at)}
                    </Link>{" "}
                    <span className="text-zinc-500">{words(c.outcome)}</span>
                  </li>
                ))}
              </ul>
            ) : (
              <Empty>No calls yet.</Empty>
            )}
          </Card>
        </div>
      </div>
    </>
  );
}
