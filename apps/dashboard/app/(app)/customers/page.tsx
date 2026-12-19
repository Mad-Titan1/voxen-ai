"use client";

import Link from "next/link";
import { useRouter, useSearchParams } from "next/navigation";
import { Suspense, useState } from "react";

import { useCan } from "@/components/shell";
import { Badge, Button, Card, Empty, ErrorBox, Field, Input, Loading, PageTitle, Select, StatusBadge, Table, Td } from "@/components/ui";
import { api, ok } from "@/lib/api/client";
import { dateTime, rand } from "@/lib/format";
import { useAction, useApi } from "@/lib/use-api";

const PAGE = 50;

function NewCustomer() {
  const router = useRouter();
  const [open, setOpen] = useState(false);
  const [code, setCode] = useState("");
  const [name, setName] = useState("");
  const [pay, setPay] = useState("account");
  const action = useAction();
  if (!open) return <Button onClick={() => setOpen(true)}>Add customer</Button>;
  return (
    <Card title="New customer" className="w-full">
      <form
        className="grid gap-3 sm:grid-cols-4"
        onSubmit={(e) => {
          e.preventDefault();
          void action.run(async () => {
            const c = await ok(api.POST("/api/v1/customers", { body: { account_code: code.trim(), business_name: name.trim(), payment_type: pay } }));
            router.push(`/customers/${c.customer.id}`);
          });
        }}
      >
        <Field label="Account code">
          <Input required value={code} onChange={(e) => setCode(e.target.value)} placeholder="SPAZ001" />
        </Field>
        <Field label="Business name">
          <Input required value={name} onChange={(e) => setName(e.target.value)} />
        </Field>
        <Field label="Pays">
          <Select value={pay} onChange={(e) => setPay(e.target.value)}>
            <option value="account">On account</option>
            <option value="cod">Cash on delivery</option>
          </Select>
        </Field>
        <div className="flex items-end gap-2">
          <Button type="submit" busy={action.busy}>
            Create
          </Button>
          <Button type="button" variant="ghost" onClick={() => setOpen(false)}>
            Cancel
          </Button>
        </div>
        <div className="sm:col-span-4">
          <ErrorBox>{action.error}</ErrorBox>
        </div>
      </form>
    </Card>
  );
}

function Customers() {
  const params = useSearchParams();
  const router = useRouter();
  const q = params.get("q") ?? "";
  const offset = Number(params.get("offset") ?? "0");
  const [search, setSearch] = useState(q);
  const canEdit = useCan("accounts");
  const list = useApi(() => ok(api.GET("/api/v1/customers", { params: { query: { q: q || undefined, limit: PAGE, offset } } })), `${q}|${offset}`);
  const go = (next: Record<string, string>) => router.push(`/customers?${new URLSearchParams({ q, offset: "0", ...next }).toString()}`);

  return (
    <>
      <PageTitle sub="Trade customers, their contacts, credit and usual orders." actions={canEdit ? <NewCustomer /> : null}>
        Customers
      </PageTitle>
      <Card>
        <form
          className="mb-4 flex gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            go({ q: search });
          }}
        >
          <Input placeholder="Name, account code or phone" value={search} onChange={(e) => setSearch(e.target.value)} />
          <Button type="submit" variant="secondary">
            Search
          </Button>
        </form>
        <ErrorBox>{list.error}</ErrorBox>
        {list.loading ? (
          <Loading />
        ) : list.data?.customers.length ? (
          <>
            <Table head={["Customer", "Status", "Balance", "Credit limit", "Route", "Last order"]}>
              {list.data.customers.map((c) => (
                <tr key={c.id}>
                  <Td>
                    <Link className="font-medium text-emerald-800 underline" href={`/customers/${c.id}`}>
                      {c.business_name}
                    </Link>
                    <div className="text-xs text-zinc-500">
                      {c.account_code} · {c.contacts} contact(s) {c.payment_type === "cod" ? <Badge>COD</Badge> : null}
                    </div>
                  </Td>
                  <Td>
                    <StatusBadge status={c.status} /> {c.overdue_cents > 0 ? <Badge tone="red">{rand(c.overdue_cents)} overdue</Badge> : null}
                  </Td>
                  <Td className="tabular-nums">{rand(c.balance_cents)}</Td>
                  <Td className="tabular-nums">{rand(c.credit_limit_cents)}</Td>
                  <Td>{c.route_name ?? "–"}</Td>
                  <Td>{dateTime(c.last_order_at)}</Td>
                </tr>
              ))}
            </Table>
            <div className="mt-4 flex items-center justify-between text-sm text-zinc-600">
              <span>
                {offset + 1}–{offset + list.data.customers.length} of {list.data.total}
              </span>
              <div className="flex gap-2">
                <Button variant="secondary" disabled={offset === 0} onClick={() => go({ offset: String(Math.max(0, offset - PAGE)) })}>
                  Previous
                </Button>
                <Button variant="secondary" disabled={offset + PAGE >= list.data.total} onClick={() => go({ offset: String(offset + PAGE) })}>
                  Next
                </Button>
              </div>
            </div>
          </>
        ) : (
          <Empty>No customers match.</Empty>
        )}
      </Card>
    </>
  );
}

export default function CustomersPage() {
  return (
    <Suspense fallback={<Loading />}>
      <Customers />
    </Suspense>
  );
}
