"use client";

import Link from "next/link";
import { useState } from "react";

import { ProductPicker } from "@/components/product-picker";
import { Badge, Button, Card, Empty, ErrorBox, Field, Input, Loading, Notice, PageTitle, Select, Table, Td, Textarea } from "@/components/ui";
import { api, ok, type Schemas } from "@/lib/api/client";
import { dateTime, parseRand, rand } from "@/lib/format";
import { useAction, useApi } from "@/lib/use-api";

type S = Schemas["SettingsOut"];
type Hours = Record<string, [string, string] | null>;

const TABS = ["Business", "Agent", "Delivery", "Specials", "Team", "Connections", "Billing"] as const;
type Tab = (typeof TABS)[number];

function str(v: unknown, fallback = ""): string {
  return typeof v === "string" ? v : fallback;
}

function num(v: unknown): number | null {
  return typeof v === "number" ? v : null;
}

function list(v: unknown): string[] {
  return Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : [];
}

function hoursOf(v: unknown): Hours {
  const h = (v && typeof v === "object" ? v : {}) as Record<string, unknown>;
  const pair = (x: unknown): [string, string] | null =>
    Array.isArray(x) && x.length === 2 && typeof x[0] === "string" && typeof x[1] === "string" ? [x[0], x[1]] : null;
  return { mon_fri: pair(h.mon_fri) ?? ["07:00", "17:00"], sat: pair(h.sat), sun: pair(h.sun) };
}

function SaveBar({ busy, error, saved }: { busy: boolean; error?: string; saved: boolean }) {
  return (
    <div className="mt-4 flex flex-wrap items-center gap-3">
      <Button type="submit" busy={busy}>
        Save
      </Button>
      {saved && !error ? <span className="text-sm text-emerald-700">Saved.</span> : null}
      <div className="w-full">
        <ErrorBox>{error}</ErrorBox>
      </div>
    </div>
  );
}

function useSave(onSaved: (s: S) => void) {
  const action = useAction();
  const [saved, setSaved] = useState(false);
  const save = (body: Schemas["SettingsPatch"]) =>
    void action.run(async () => {
      setSaved(false);
      onSaved(await ok(api.PATCH("/api/v1/settings", { body })));
      setSaved(true);
    });
  return { ...action, saved, save };
}

function Business({ s, onSaved }: { s: S; onSaved: (s: S) => void }) {
  const st = s.supplier.settings as Record<string, unknown>;
  const [f, setF] = useState({
    trading_name: s.supplier.trading_name ?? "",
    vat_number: s.supplier.vat_number ?? "",
    address: s.supplier.address ?? "",
    min_order: num(st.min_order_cents) !== null ? ((num(st.min_order_cents) ?? 0) / 100).toFixed(2) : "",
    large_order: num(st.large_order_cents) !== null ? ((num(st.large_order_cents) ?? 0) / 100).toFixed(2) : "",
    closed: list(st.closed_dates).join("\n"),
  });
  const [hours, setHours] = useState<Hours>(hoursOf(st.hours));
  const sv = useSave(onSaved);
  const set = (k: keyof typeof f) => (e: { target: { value: string } }) => setF({ ...f, [k]: e.target.value });
  const day = (k: string, label: string) => {
    const v = hours[k];
    return (
      <div className="flex flex-wrap items-center gap-2 text-sm">
        <span className="w-28">{label}</span>
        <label className="flex items-center gap-1">
          <input type="checkbox" checked={v !== null} onChange={(e) => setHours({ ...hours, [k]: e.target.checked ? ["08:00", "13:00"] : null })} /> open
        </label>
        {v ? (
          <>
            <Input type="time" className="w-28" value={v[0]} onChange={(e) => setHours({ ...hours, [k]: [e.target.value, v[1]] })} aria-label={`${label} opens`} />
            to
            <Input type="time" className="w-28" value={v[1]} onChange={(e) => setHours({ ...hours, [k]: [v[0], e.target.value] })} aria-label={`${label} closes`} />
          </>
        ) : null}
      </div>
    );
  };

  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        const min = f.min_order.trim() ? parseRand(f.min_order) : 0;
        const large = f.large_order.trim() ? parseRand(f.large_order) : 0;
        if (min === null || large === null) {
          void sv.run(() => Promise.reject(new Error("Amounts must look like 500.00")));
          return;
        }
        sv.save({
          trading_name: f.trading_name,
          vat_number: f.vat_number,
          address: f.address,
          hours,
          min_order_cents: min,
          large_order_cents: large,
          closed_dates: f.closed
            .split(/[\s,]+/)
            .map((x) => x.trim())
            .filter(Boolean),
        });
      }}
    >
      <Card title="Business">
        <div className="grid gap-3 sm:grid-cols-2">
          <Field label="Trading name" hint="Printed on invoices and said by the agent">
            <Input value={f.trading_name} onChange={set("trading_name")} />
          </Field>
          <Field label="VAT number" hint="Needed on tax invoices">
            <Input value={f.vat_number} onChange={set("vat_number")} />
          </Field>
          <Field label="Address">
            <Textarea rows={2} value={f.address} onChange={set("address")} />
          </Field>
          <div className="grid grid-cols-2 gap-3">
            <Field label="Minimum order (R)" hint="Agent asks to add more below this">
              <Input inputMode="decimal" value={f.min_order} onChange={set("min_order")} />
            </Field>
            <Field label="Large order (R)" hint="Agent reads back every line above this">
              <Input inputMode="decimal" value={f.large_order} onChange={set("large_order")} />
            </Field>
          </div>
        </div>
        <h3 className="mt-5 mb-2 text-sm font-semibold">Trading hours</h3>
        <div className="space-y-2">
          {day("mon_fri", "Mon to Fri")}
          {day("sat", "Saturday")}
          {day("sun", "Sunday")}
        </div>
        <div className="mt-4 max-w-sm">
          <Field label="Closed dates" hint="One per line, like 2026-12-25. No deliveries are promised on these days.">
            <Textarea rows={3} value={f.closed} onChange={set("closed")} />
          </Field>
        </div>
        <SaveBar busy={sv.busy} error={sv.error} saved={sv.saved} />
      </Card>
    </form>
  );
}

const LANGS = [
  ["en-ZA", "English"],
  ["af-ZA", "Afrikaans"],
  ["zu-ZA", "isiZulu"],
] as const;

function Agent({ s, onSaved }: { s: S; onSaved: (s: S) => void }) {
  const st = s.supplier.settings as Record<string, unknown>;
  const [f, setF] = useState({
    greeting: str(st.greeting),
    transfer_number: str(st.transfer_number),
    alert_whatsapp: str(st.alert_whatsapp),
    alert_emails: list(st.alert_emails).join(", "),
    retention: String(num(st.recording_retention_days) ?? 90),
  });
  const [langs, setLangs] = useState<string[]>(list(st.languages).length ? list(st.languages) : ["en-ZA"]);
  const sv = useSave(onSaved);
  const test = useAction();
  const [testMsg, setTestMsg] = useState<string>();
  const set = (k: keyof typeof f) => (e: { target: { value: string } }) => setF({ ...f, [k]: e.target.value });

  return (
    <form
      onSubmit={(e) => {
        e.preventDefault();
        sv.save({
          greeting: f.greeting,
          languages: langs,
          transfer_number: f.transfer_number,
          alert_whatsapp: f.alert_whatsapp,
          alert_emails: f.alert_emails
            .split(/[\s,;]+/)
            .map((x) => x.trim())
            .filter(Boolean),
          recording_retention_days: Number(f.retention),
        });
      }}
    >
      <Card
        title="Phone agent"
        actions={
          <Button
            type="button"
            variant="secondary"
            busy={test.busy}
            onClick={() => void test.run(async () => setTestMsg((await ok(api.POST("/api/v1/test-call"))).message))}
          >
            Call me now
          </Button>
        }
      >
        {testMsg ? <Notice>{testMsg}</Notice> : null}
        <div className="mt-2 grid gap-3 sm:grid-cols-2">
          <Field label="Greeting" hint="The agent always adds that it is an AI assistant and that calls are recorded. That notice can't be switched off.">
            <Textarea rows={3} maxLength={300} value={f.greeting} onChange={set("greeting")} placeholder="Good morning, Mzansi Traders orders." />
          </Field>
          <div className="space-y-3">
            <Field label="Languages the agent speaks">
              <div className="flex flex-wrap gap-3 text-sm">
                {LANGS.map(([code, label]) => (
                  <label key={code} className="flex items-center gap-1">
                    <input
                      type="checkbox"
                      checked={langs.includes(code)}
                      onChange={(e) => setLangs(e.target.checked ? [...langs, code] : langs.filter((l) => l !== code))}
                    />
                    {label}
                  </label>
                ))}
              </div>
            </Field>
            <Field label="Transfer calls to" hint="Your office number, for when a caller asks for a person">
              <Input value={f.transfer_number} onChange={set("transfer_number")} placeholder="+27 11 123 4567" />
            </Field>
          </div>
          <Field label="Staff alerts by WhatsApp" hint="Orders on hold, hand-offs, changes">
            <Input value={f.alert_whatsapp} onChange={set("alert_whatsapp")} placeholder="+27 82 123 4567" />
          </Field>
          <Field label="Staff alerts by email" hint="Separate several with commas">
            <Input value={f.alert_emails} onChange={set("alert_emails")} />
          </Field>
          <Field label="Keep call recordings for" hint="Transcripts are kept for 12 months.">
            <Select value={f.retention} onChange={set("retention")}>
              {[30, 60, 90, 180, 365].map((d) => (
                <option key={d} value={d}>
                  {d} days
                </option>
              ))}
            </Select>
          </Field>
        </div>
        <ErrorBox>{test.error}</ErrorBox>
        <SaveBar busy={sv.busy} error={sv.error} saved={sv.saved} />
      </Card>
    </form>
  );
}

const WEEKDAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

function RouteForm({ route, onSaved, onCancel }: { route?: Schemas["RouteOut"]; onSaved: (s: S) => void; onCancel: () => void }) {
  const [name, setName] = useState(route?.name ?? "");
  const [days, setDays] = useState<Record<number, string>>(
    Object.fromEntries((route?.days ?? []).map((d) => [d.weekday, d.cut_off_time.slice(0, 5)])),
  );
  const action = useAction();
  return (
    <form
      className="space-y-3 rounded-lg bg-zinc-50 p-3"
      onSubmit={(e) => {
        e.preventDefault();
        const body = { name, days: Object.entries(days).map(([w, t]) => ({ weekday: Number(w), cut_off_time: t })) };
        void action.run(async () => {
          onSaved(
            route
              ? await ok(api.PUT("/api/v1/routes/{id}", { params: { path: { id: route.id } }, body }))
              : await ok(api.POST("/api/v1/routes", { body })),
          );
          onCancel();
        });
      }}
    >
      <Field label="Route name">
        <Input required value={name} onChange={(e) => setName(e.target.value)} placeholder="Soweto" />
      </Field>
      <div className="text-sm font-medium">Delivery days and order cut-off the day before</div>
      <div className="grid gap-2 sm:grid-cols-2">
        {WEEKDAYS.map((label, i) => {
          const w = i + 1;
          const on = w in days;
          return (
            <div key={w} className="flex items-center gap-2 text-sm">
              <label className="flex w-20 items-center gap-1">
                <input
                  type="checkbox"
                  checked={on}
                  onChange={(e) => {
                    const next = { ...days };
                    if (e.target.checked) next[w] = "16:00";
                    else delete next[w];
                    setDays(next);
                  }}
                />
                {label}
              </label>
              {on ? <Input type="time" className="w-28" value={days[w]} onChange={(e) => setDays({ ...days, [w]: e.target.value })} aria-label={`${label} cut-off`} /> : null}
            </div>
          );
        })}
      </div>
      <ErrorBox>{action.error}</ErrorBox>
      <div className="flex gap-2">
        <Button type="submit" busy={action.busy}>
          Save route
        </Button>
        <Button type="button" variant="ghost" onClick={onCancel}>
          Cancel
        </Button>
      </div>
    </form>
  );
}

function Delivery({ s, onSaved }: { s: S; onSaved: (s: S) => void }) {
  const [editing, setEditing] = useState<string | null>(null);
  const action = useAction();
  return (
    <Card title="Delivery routes" actions={editing === null ? <Button variant="secondary" onClick={() => setEditing("new")}>Add route</Button> : null}>
      {editing === "new" ? <RouteForm onSaved={onSaved} onCancel={() => setEditing(null)} /> : null}
      <ErrorBox>{action.error}</ErrorBox>
      {s.routes.length ? (
        <ul className="divide-y divide-zinc-100 text-sm">
          {s.routes.map((r) =>
            editing === r.id ? (
              <li key={r.id} className="py-2">
                <RouteForm route={r} onSaved={onSaved} onCancel={() => setEditing(null)} />
              </li>
            ) : (
              <li key={r.id} className="flex flex-wrap items-center justify-between gap-2 py-2">
                <span>
                  <span className="font-medium">{r.name}</span>{" "}
                  <span className="text-zinc-600">
                    {r.days
                      .slice()
                      .sort((a, b) => a.weekday - b.weekday)
                      .map((d) => `${WEEKDAYS[d.weekday - 1]} (order by ${d.cut_off_time.slice(0, 5)} the day before)`)
                      .join(", ") || "no days"}
                  </span>
                </span>
                <span className="flex gap-1">
                  <Button variant="ghost" onClick={() => setEditing(r.id)}>
                    Edit
                  </Button>
                  <Button
                    variant="ghost"
                    busy={action.busy}
                    onClick={() => {
                      if (!window.confirm(`Delete route ${r.name}? Customers on it will have no delivery days.`)) return;
                      void action.run(async () => onSaved(await ok(api.DELETE("/api/v1/routes/{id}", { params: { path: { id: r.id } } }))));
                    }}
                  >
                    Delete
                  </Button>
                </span>
              </li>
            ),
          )}
        </ul>
      ) : (
        <Empty>No routes. The agent promises delivery days from these.</Empty>
      )}
    </Card>
  );
}

function Specials({ s, onSaved }: { s: S; onSaved: (s: S) => void }) {
  const [product, setProduct] = useState<Schemas["ProductRow"]>();
  const [f, setF] = useState({ type: "percent_off_bp", value: "", starts: "", ends: "", pitch: "" });
  const action = useAction();
  return (
    <Card title="Specials the agent mentions">
      <form
        className="mb-4 grid gap-3 rounded-lg bg-zinc-50 p-3 sm:grid-cols-2"
        onSubmit={(e) => {
          e.preventDefault();
          if (!product) {
            void action.run(() => Promise.reject(new Error("Pick a product first.")));
            return;
          }
          const value = f.type === "percent_off_bp" ? Math.round(Number(f.value) * 100) : parseRand(f.value);
          if (value === null || !Number.isFinite(value) || value <= 0) {
            void action.run(() => Promise.reject(new Error(f.type === "percent_off_bp" ? "Enter a percentage like 10" : "Enter an amount like 5.00")));
            return;
          }
          void action.run(async () => {
            onSaved(
              await ok(
                api.POST("/api/v1/specials", {
                  body: {
                    product_id: product.id,
                    discount_type: f.type,
                    value,
                    starts_at: new Date(`${f.starts}T00:00:00+02:00`).toISOString(),
                    ends_at: new Date(`${f.ends}T23:59:59+02:00`).toISOString(),
                    pitch_text: f.pitch || null,
                  },
                }),
              ),
            );
            setProduct(undefined);
            setF({ ...f, value: "", pitch: "" });
          });
        }}
      >
        <div className="sm:col-span-2">
          {product ? (
            <div className="flex items-center justify-between text-sm">
              <span>
                <span className="font-medium">{product.description}</span> <span className="text-zinc-500">{rand(product.price_excl_vat_cents)}</span>
              </span>
              <Button type="button" variant="ghost" onClick={() => setProduct(undefined)}>
                Change
              </Button>
            </div>
          ) : (
            <ProductPicker onPick={setProduct} placeholder="Product on special" />
          )}
        </div>
        <div className="grid grid-cols-2 gap-2">
          <Field label="Discount">
            <Select value={f.type} onChange={(e) => setF({ ...f, type: e.target.value })}>
              <option value="percent_off_bp">Percent off</option>
              <option value="amount_off_cents">Rand off each</option>
              <option value="fixed_price_cents">Fixed price</option>
            </Select>
          </Field>
          <Field label={f.type === "percent_off_bp" ? "Percent" : "Rand"}>
            <Input required inputMode="decimal" value={f.value} onChange={(e) => setF({ ...f, value: e.target.value })} />
          </Field>
        </div>
        <div className="grid grid-cols-2 gap-2">
          <Field label="From">
            <Input type="date" required value={f.starts} onChange={(e) => setF({ ...f, starts: e.target.value })} />
          </Field>
          <Field label="To">
            <Input type="date" required value={f.ends} onChange={(e) => setF({ ...f, ends: e.target.value })} />
          </Field>
        </div>
        <div className="sm:col-span-2">
          <Field label="What the agent says (optional)">
            <Input value={f.pitch} onChange={(e) => setF({ ...f, pitch: e.target.value })} placeholder="Coke 2L is on special this week" />
          </Field>
        </div>
        <ErrorBox>{action.error}</ErrorBox>
        <div>
          <Button type="submit" busy={action.busy}>
            Add special
          </Button>
        </div>
      </form>
      {s.specials.length ? (
        <Table head={["Product", "Deal", "Runs", ""]}>
          {s.specials.map((x) => (
            <tr key={x.id}>
              <Td>
                {x.description}
                <div className="text-xs text-zinc-500">{x.sku}</div>
              </Td>
              <Td>
                {x.discount_type === "percent_off_bp" ? `${x.value / 100}% off` : x.discount_type === "amount_off_cents" ? `${rand(x.value)} off` : `now ${rand(x.value)}`}{" "}
                {x.active_now ? <Badge tone="green">running</Badge> : null}
              </Td>
              <Td>
                {dateTime(x.starts_at)} – {dateTime(x.ends_at)}
              </Td>
              <Td>
                <Button variant="ghost" busy={action.busy} onClick={() => void action.run(async () => onSaved(await ok(api.DELETE("/api/v1/specials/{id}", { params: { path: { id: x.id } } }))))}>
                  End
                </Button>
              </Td>
            </tr>
          ))}
        </Table>
      ) : (
        <Empty>No specials.</Empty>
      )}
    </Card>
  );
}

const ROLES = ["owner", "sales", "dispatch", "accounts"];

function Team({ s, onSaved }: { s: S; onSaved: (s: S) => void }) {
  const [f, setF] = useState({ email: "", name: "", role: "sales" });
  const [devLink, setDevLink] = useState<string>();
  const action = useAction();
  const reloadAfter = async (p: Promise<unknown>) => {
    await p;
    onSaved(await ok(api.GET("/api/v1/settings")));
  };
  return (
    <Card title="Team">
      <Table head={["Person", "Role", "Two-step sign-in", "Last sign-in", ""]}>
        {s.team.map((m) => (
          <tr key={m.user_id}>
            <Td>
              {m.name ?? m.email}
              <div className="text-xs text-zinc-500">{m.email}</div>
            </Td>
            <Td>
              <Select
                aria-label="Role"
                className="w-32"
                value={m.role}
                onChange={(e) =>
                  void action.run(() => reloadAfter(ok(api.PATCH("/api/v1/team/{user_id}", { params: { path: { user_id: m.user_id } }, body: { role: e.target.value } }))))
                }
              >
                {ROLES.map((r) => (
                  <option key={r} value={r}>
                    {r}
                  </option>
                ))}
              </Select>
            </Td>
            <Td>{m.totp_enabled ? <Badge tone="green">on</Badge> : <Badge>off</Badge>}</Td>
            <Td>{dateTime(m.last_login_at)}</Td>
            <Td>
              <Button
                variant="ghost"
                onClick={() => {
                  if (!window.confirm(`Remove ${m.email} from this business?`)) return;
                  void action.run(() => reloadAfter(ok(api.DELETE("/api/v1/team/{user_id}", { params: { path: { user_id: m.user_id } } }))));
                }}
              >
                Remove
              </Button>
            </Td>
          </tr>
        ))}
      </Table>
      <form
        className="mt-4 grid gap-2 rounded-lg bg-zinc-50 p-3 sm:grid-cols-4"
        onSubmit={(e) => {
          e.preventDefault();
          void action.run(async () => {
            const res = await ok(api.POST("/api/v1/team", { body: { email: f.email.trim(), name: f.name || null, role: f.role } }));
            setDevLink(res.dev_link ?? undefined);
            setF({ email: "", name: "", role: "sales" });
            onSaved(await ok(api.GET("/api/v1/settings")));
          });
        }}
      >
        <Field label="Email">
          <Input type="email" required value={f.email} onChange={(e) => setF({ ...f, email: e.target.value })} />
        </Field>
        <Field label="Name">
          <Input value={f.name} onChange={(e) => setF({ ...f, name: e.target.value })} />
        </Field>
        <Field label="Role" hint="Sales: orders. Dispatch: picking and stock. Accounts: customers and credit.">
          <Select value={f.role} onChange={(e) => setF({ ...f, role: e.target.value })}>
            {ROLES.map((r) => (
              <option key={r} value={r}>
                {r}
              </option>
            ))}
          </Select>
        </Field>
        <div className="flex items-end">
          <Button type="submit" busy={action.busy}>
            Invite
          </Button>
        </div>
      </form>
      {devLink ? (
        <div className="mt-2">
          <Notice>Test mode (no email set up). Their sign-in link: {devLink}</Notice>
        </div>
      ) : null}
      <ErrorBox>{action.error}</ErrorBox>
    </Card>
  );
}

function Connections({ s }: { s: S }) {
  const i = s.integrations;
  const row = (label: string, on: boolean, detail: string) => (
    <li className="flex items-center justify-between gap-2 py-2">
      <span>
        <span className="font-medium">{label}</span> <span className="text-zinc-500">{detail}</span>
      </span>
      {on ? <Badge tone="green">connected</Badge> : <Badge tone="amber">test mode</Badge>}
    </li>
  );
  return (
    <Card title="Connections">
      <ul className="divide-y divide-zinc-100 text-sm">
        {row("WhatsApp", i.whatsapp === "meta", i.whatsapp === "meta" ? "Meta Cloud API" : "messages are logged, not sent")}
        {row("Email", i.email === "resend", i.email === "resend" ? "Resend" : "emails are logged, not sent")}
        {row("Google sign-in", i.google_sign_in, i.google_sign_in ? "" : "not set up")}
      </ul>
      <AccountingConnections />
    </Card>
  );
}

const PROVIDER: Record<string, string> = { sage_za: "Sage Business Cloud", xero: "Xero" };

/** Sage and Xero (phase 7). */
function AccountingConnections() {
  const acct = useApi(() => ok(api.GET("/api/v1/accounting")), "accounting");
  const act = useAction();
  const [sage, setSage] = useState({ username: "", password: "", company_id: "" });
  const [companies, setCompanies] = useState<Schemas["CompanyOut"][]>([]);
  if (acct.error) return <ErrorBox>{acct.error}</ErrorBox>;
  if (!acct.data) return <Loading />;
  const a = acct.data;
  const active = a.connections.find((c) => c.status !== "disconnected");
  const provider = active?.provider ?? "";

  const connectSage = async (e: React.FormEvent) => {
    e.preventDefault();
    const res = await act.run(() =>
      ok(api.POST("/api/v1/accounting/sage", { body: { username: sage.username, password: sage.password, company_id: sage.company_id || null } })),
    );
    if (!res) return;
    setCompanies(res.companies);
    if (res.connected) setSage({ username: "", password: "", company_id: "" });
    acct.set(res.accounting);
  };
  const startXero = async () => {
    const res = await act.run(() => ok(api.POST("/api/v1/accounting/xero/start")));
    // Xero's sign-in is a full-page redirect.
    if (res) window.location.assign(res.url);
  };
  const sync = async () => {
    const res = await act.run(() => ok(api.POST("/api/v1/accounting/{provider}/sync", { params: { path: { provider } } })));
    if (res) acct.set(res);
  };
  const disconnect = async () => {
    if (!window.confirm(`Disconnect ${PROVIDER[provider] ?? provider}? Orders stop going to it until you connect again.`)) return;
    const res = await act.run(() => ok(api.DELETE("/api/v1/accounting/{provider}", { params: { path: { provider } } })));
    if (res) acct.set(res);
  };
  const setInvoicing = async (invoicing: string) => {
    const res = await act.run(() => ok(api.PATCH("/api/v1/accounting/settings", { body: { invoicing } })));
    if (res) acct.set(res);
  };

  return (
    <div className="mt-4 border-t border-zinc-100 pt-4 text-sm">
      <h3 className="mb-2 font-semibold">Accounting</h3>
      {active ? (
        <div className="space-y-2">
          <p>
            <span className="font-medium">{PROVIDER[active.provider] ?? active.provider}</span>{" "}
            {active.company_name ? <span className="text-zinc-500">({active.company_name})</span> : null}{" "}
            <Badge tone={active.status === "connected" ? "green" : active.status === "error" ? "red" : "amber"}>{active.status}</Badge>
          </p>
          {active.last_error ? <ErrorBox>{active.last_error}</ErrorBox> : null}
          <p className="text-zinc-500">
            Last sync: {active.last_sync_at ? dateTime(active.last_sync_at) : "not yet"}. Customers, products, prices and stock come across automatically.
          </p>
          {a.can_edit ? (
            <div className="flex flex-wrap gap-2">
              <Button variant="secondary" busy={act.busy} onClick={sync}>
                Sync now
              </Button>
              <Button variant="secondary" busy={act.busy} onClick={disconnect}>
                Disconnect
              </Button>
            </div>
          ) : null}
        </div>
      ) : a.can_edit ? (
        <div className="grid gap-4 sm:grid-cols-2">
          <form onSubmit={connectSage} className="space-y-2 rounded-lg p-3 ring-1 ring-zinc-200">
            <p className="font-medium">Sage Business Cloud Accounting (South Africa)</p>
            {a.sage_available ? (
              <>
                <Field label="Sage email">
                  <Input type="email" autoComplete="off" required value={sage.username} onChange={(e) => setSage({ ...sage, username: e.target.value })} />
                </Field>
                <Field label="Sage password">
                  <Input type="password" autoComplete="new-password" required value={sage.password} onChange={(e) => setSage({ ...sage, password: e.target.value })} />
                </Field>
                {companies.length ? (
                  <Field label="Company">
                    <Select value={sage.company_id} onChange={(e) => setSage({ ...sage, company_id: e.target.value })} required>
                      <option value="">Choose…</option>
                      {companies.map((c) => (
                        <option key={c.id} value={c.id}>
                          {c.name}
                        </option>
                      ))}
                    </Select>
                  </Field>
                ) : null}
                <p className="text-xs text-zinc-500">Tip: make a separate Sage user for Voxen. The password is stored encrypted.</p>
                <Button type="submit" busy={act.busy}>
                  Connect Sage
                </Button>
              </>
            ) : (
              <p className="text-zinc-500">Not set up on this server yet (SAGE_ZA_API_KEY).</p>
            )}
          </form>
          <div className="space-y-2 rounded-lg p-3 ring-1 ring-zinc-200">
            <p className="font-medium">Xero</p>
            {a.xero_available ? (
              <Button busy={act.busy} onClick={startXero}>
                Connect Xero
              </Button>
            ) : (
              <p className="text-zinc-500">Not set up on this server yet (XERO_CLIENT_ID).</p>
            )}
          </div>
        </div>
      ) : (
        <p className="text-zinc-500">Not connected.</p>
      )}
      <div className="mt-4">
        <Field label="Who makes tax invoices?">
          <Select className="w-auto" value={a.invoicing} disabled={!a.can_edit || act.busy} onChange={(e) => void setInvoicing(e.target.value)}>
            <option value="accounting">Sage or Xero (when connected)</option>
            <option value="voxen">Voxen (SARS tax invoices INV-000001…)</option>
            <option value="none">Nobody (we invoice another way)</option>
          </Select>
        </Field>
      </div>
      <ErrorBox>{act.error}</ErrorBox>
    </div>
  );
}

/** Voxen subscription and this month's usage (phase 8). */
function Billing() {
  const b = useApi(() => ok(api.GET("/api/v1/billing")), "billing");
  const act = useAction();
  if (b.error) return <ErrorBox>{b.error}</ErrorBox>;
  if (!b.data) return <Loading />;
  const d = b.data;
  const subscribe = async (plan: string) => {
    const res = await act.run(() => ok(api.POST("/api/v1/billing/subscribe", { body: { plan } })));
    // Paystack's page is a full-page redirect.
    if (res) window.location.assign(res.url);
  };
  return (
    <div className="space-y-4">
      <Card title="This month">
        <div className="grid grid-cols-3 gap-4 text-sm">
          <div>
            <div className="text-2xl font-semibold tabular-nums">{d.usage.calls}</div>
            calls
          </div>
          <div>
            <div className="text-2xl font-semibold tabular-nums">
              {d.usage.minutes}
              {d.included_minutes ? <span className="text-base text-zinc-500"> / {d.included_minutes}</span> : null}
            </div>
            minutes
          </div>
          <div>
            <div className="text-2xl font-semibold tabular-nums">{d.usage.orders}</div>
            phone orders
          </div>
        </div>
      </Card>
      <Card title="Plan">
        <p className="mb-3 text-sm">
          Current: <span className="font-medium capitalize">{d.plan}</span> <Badge tone={d.status === "active" ? "green" : d.status === "past_due" ? "red" : "grey"}>{d.status.replace("_", " ")}</Badge>
          {d.current_period_end ? <span className="text-zinc-500"> · renews {dateTime(d.current_period_end)}</span> : null}
        </p>
        {!d.live ? <Notice>Billing is in test mode (no Paystack key): choosing a plan changes it without payment.</Notice> : null}
        <div className="mt-3 grid gap-3 sm:grid-cols-3">
          {d.plans.map((p) => (
            <div key={p.code} className="rounded-lg p-3 ring-1 ring-zinc-200">
              <div className="font-medium">{p.name}</div>
              <div className="text-lg tabular-nums">{rand(p.price_cents)}/month</div>
              <div className="text-sm text-zinc-500">{p.minutes.toLocaleString("en-ZA")} call minutes</div>
              {d.can_edit ? (
                <Button className="mt-2" variant={p.code === d.plan ? "secondary" : "primary"} disabled={p.code === d.plan} busy={act.busy} onClick={() => void subscribe(p.code)}>
                  {p.code === d.plan ? "Current plan" : "Choose"}
                </Button>
              ) : null}
            </div>
          ))}
        </div>
        <ErrorBox>{act.error}</ErrorBox>
      </Card>
      <Card title="Customer payment links">
        <p className="text-sm text-zinc-600">
          Cash-on-delivery customers get a secure payment link by WhatsApp when their order is confirmed. Links are made by{" "}
          <span className="font-medium">{d.payment_links === "fake" ? "a test page (no keys yet)" : d.payment_links === "yoco" ? "Yoco" : "Paystack"}</span>. Voxen never takes
          card details by phone.
        </p>
      </Card>
    </div>
  );
}

export default function SettingsPage() {
  const settings = useApi(() => ok(api.GET("/api/v1/settings")), "settings");
  const [tab, setTab] = useState<Tab>("Business");
  if (settings.error) return <ErrorBox>{settings.error}</ErrorBox>;
  if (!settings.data) return <Loading />;
  const s = settings.data;
  if (!s.can_edit) {
    return (
      <>
        <PageTitle>Settings</PageTitle>
        <Notice>Only the account owner can change settings.</Notice>
      </>
    );
  }
  return (
    <>
      <PageTitle
        sub={s.supplier.name}
        actions={
          <span className="flex gap-3 text-sm">
            <Link className="text-emerald-800 underline" href="/audit">
              Audit log
            </Link>
            <Link className="text-emerald-800 underline" href="/privacy">
              Privacy requests
            </Link>
          </span>
        }
      >
        Settings
      </PageTitle>
      <div className="mb-4 flex flex-wrap gap-1" role="tablist">
        {TABS.map((t) => (
          <button
            key={t}
            role="tab"
            aria-selected={tab === t}
            onClick={() => setTab(t)}
            className={`rounded-lg px-3 py-2 text-sm font-medium ${tab === t ? "bg-emerald-700 text-white" : "bg-white text-zinc-700 ring-1 ring-zinc-200 hover:bg-zinc-50"}`}
          >
            {t}
          </button>
        ))}
      </div>
      {tab === "Business" ? <Business s={s} onSaved={settings.set} /> : null}
      {tab === "Agent" ? <Agent s={s} onSaved={settings.set} /> : null}
      {tab === "Delivery" ? <Delivery s={s} onSaved={settings.set} /> : null}
      {tab === "Specials" ? <Specials s={s} onSaved={settings.set} /> : null}
      {tab === "Team" ? <Team s={s} onSaved={settings.set} /> : null}
      {tab === "Connections" ? <Connections s={s} /> : null}
      {tab === "Billing" ? <Billing /> : null}
    </>
  );
}
