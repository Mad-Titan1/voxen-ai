"use client";

import Link from "next/link";
import { useRouter, useSearchParams } from "next/navigation";
import { Suspense, useState } from "react";

import { useCan } from "@/components/shell";
import { Badge, Button, Card, Empty, ErrorBox, Input, LinkButton, Loading, PageTitle, Select, StatusBadge, Table, Td } from "@/components/ui";
import { api, ok } from "@/lib/api/client";
import { date, dateTime, orderRef, rand } from "@/lib/format";
import { useApi } from "@/lib/use-api";

const STATUSES = ["all", "attention", "draft", "awaiting_confirmation", "on_hold", "confirmed", "picked", "dispatched", "invoiced", "cancelled"];
const PAGE = 50;

function Orders() {
  const params = useSearchParams();
  const router = useRouter();
  const status = params.get("status") ?? "all";
  const q = params.get("q") ?? "";
  const offset = Number(params.get("offset") ?? "0");
  const [search, setSearch] = useState(q);
  const canImport = useCan();
  const list = useApi(
    () => ok(api.GET("/api/v1/orders", { params: { query: { status, q: q || undefined, limit: PAGE, offset } } })),
    `${status}|${q}|${offset}`,
  );

  const go = (next: Record<string, string>) => {
    const p = new URLSearchParams({ status, q, offset: "0", ...next });
    router.push(`/orders?${p.toString()}`);
  };

  return (
    <>
      <PageTitle
        sub="Phone orders and orders typed in by your team. Start a typed order from the customer's page."
        actions={canImport ? <LinkButton href="/orders/import">Import saved orders</LinkButton> : null}
      >
        Orders
      </PageTitle>
      <Card>
        <form
          className="mb-4 flex flex-wrap gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            go({ q: search });
          }}
        >
          <Select aria-label="Status" className="w-auto" value={status} onChange={(e) => go({ status: e.target.value })}>
            {STATUSES.map((s) => (
              <option key={s} value={s}>
                {s === "attention" ? "Needs attention" : s.replaceAll("_", " ")}
              </option>
            ))}
          </Select>
          <Input className="w-56 flex-1" placeholder="Customer, account code or VX number" value={search} onChange={(e) => setSearch(e.target.value)} />
          <Button type="submit" variant="secondary">
            Search
          </Button>
        </form>
        <ErrorBox>{list.error}</ErrorBox>
        {list.loading ? (
          <Loading />
        ) : list.data?.orders.length ? (
          <>
            <Table head={["Order", "Customer", "Status", "Lines", "Total incl. VAT", "Delivery", "Created"]}>
              {list.data.orders.map((o) => (
                <tr key={o.id} className={o.needs_attention ? "bg-amber-50/60" : undefined}>
                  <Td>
                    <Link className="font-medium text-emerald-800 underline" href={`/orders/${o.id}`}>
                      {orderRef(o.order_number)}
                    </Link>
                  </Td>
                  <Td>
                    {o.customer_name ?? "Unknown caller"}
                    {o.account_code ? <div className="text-xs text-zinc-500">{o.account_code}</div> : null}
                  </Td>
                  <Td>
                    <StatusBadge status={o.status} /> {o.needs_attention ? <Badge tone="red">attention</Badge> : null}
                  </Td>
                  <Td className="tabular-nums">{o.line_count}</Td>
                  <Td className="tabular-nums">{rand(o.total_cents)}</Td>
                  <Td>{date(o.delivery_date)}</Td>
                  <Td className="whitespace-nowrap">{dateTime(o.created_at)}</Td>
                </tr>
              ))}
            </Table>
            <div className="mt-4 flex items-center justify-between text-sm text-zinc-600">
              <span>
                {offset + 1}–{offset + list.data.orders.length} of {list.data.total}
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
          <Empty>No orders match.</Empty>
        )}
      </Card>
    </>
  );
}

export default function OrdersPage() {
  return (
    <Suspense fallback={<Loading />}>
      <Orders />
    </Suspense>
  );
}
