"use client";

import { useState } from "react";

import { Card, Empty, ErrorBox, Field, Input, Loading, PageTitle, Stat, Table, Td } from "@/components/ui";
import { api, backendUrl, ok } from "@/lib/api/client";
import { date, rand, todayIso } from "@/lib/format";
import { useApi } from "@/lib/use-api";

function daysAgo(n: number): string {
  const d = new Date(`${todayIso()}T12:00:00Z`);
  d.setUTCDate(d.getUTCDate() - n);
  return d.toISOString().slice(0, 10);
}

export default function ReportsPage() {
  const [from, setFrom] = useState(daysAgo(29));
  const [to, setTo] = useState(todayIso());
  const [month, setMonth] = useState(todayIso().slice(0, 7));
  const report = useApi(() => ok(api.GET("/api/v1/reports", { params: { query: { from, to } } })), `${from}|${to}`);
  const r = report.data;
  const maxValue = Math.max(1, ...(r?.days.map((d) => d.order_value_cents) ?? [1]));

  return (
    <>
      <PageTitle sub="What the agent did for you. Order values include VAT; product values exclude it.">Reports</PageTitle>
      <Card className="mb-4">
        <div className="flex flex-wrap items-end gap-3">
          <Field label="From">
            <Input type="date" value={from} max={to} onChange={(e) => setFrom(e.target.value)} />
          </Field>
          <Field label="To">
            <Input type="date" value={to} min={from} onChange={(e) => setTo(e.target.value)} />
          </Field>
          <div className="ml-auto flex items-end gap-2">
            <Field label="Monthly export">
              <Input type="month" value={month} onChange={(e) => setMonth(e.target.value)} />
            </Field>
            <a
              className="inline-flex min-h-10 items-center rounded-lg px-4 text-sm font-medium ring-1 ring-zinc-300 hover:bg-zinc-50"
              href={backendUrl(`/api/v1/reports/monthly.csv?month=${month}`)}
            >
              Download CSV
            </a>
          </div>
        </div>
      </Card>
      <ErrorBox>{report.error}</ErrorBox>
      {!r ? (
        <Loading />
      ) : (
        <>
          <div className="grid grid-cols-2 gap-3 lg:grid-cols-4">
            <Stat label="Calls" value={r.totals.calls} />
            <Stat label="Call minutes" value={r.totals.call_minutes} />
            <Stat label="Orders" value={r.totals.orders} />
            <Stat label="Order value" value={rand(r.totals.order_value_cents)} />
            <Stat label="Average order" value={rand(r.totals.average_order_cents)} />
            <Stat label="Suggestions taken" value={`${r.totals.suggestion_lines} (${rand(r.totals.suggestion_value_cents)})`} />
            <Stat label="Lost sales (out of stock)" value={`${r.totals.lost_sales} (${rand(r.totals.lost_sales_value_cents)})`} />
            <Stat label="Call-backs waiting" value={r.totals.callbacks_waiting} />
          </div>
          <p className="mt-2 text-xs text-zinc-500">
            Languages: English {r.totals.calls_english}, Afrikaans {r.totals.calls_afrikaans}, isiZulu {r.totals.calls_isizulu}.
          </p>
          <div className="mt-4 grid gap-4 lg:grid-cols-2">
            <Card title="Order value by day">
              {r.days.length ? (
                <ul className="space-y-1 text-sm">
                  {r.days.map((d) => (
                    <li key={d.day} className="grid grid-cols-[6rem_1fr_7rem] items-center gap-2">
                      <span className="text-zinc-600">{date(d.day)}</span>
                      <span className="h-3 rounded bg-emerald-600" style={{ width: `${Math.max(2, (d.order_value_cents / maxValue) * 100)}%` }} />
                      <span className="text-right tabular-nums">{rand(d.order_value_cents)}</span>
                    </li>
                  ))}
                </ul>
              ) : (
                <Empty>No orders in this period.</Empty>
              )}
            </Card>
            <Card title="Top products">
              {r.top_products.length ? (
                <Table head={["Product", "Qty", "Value excl. VAT"]}>
                  {r.top_products.map((p) => (
                    <tr key={p.sku}>
                      <Td>
                        {p.description}
                        <div className="text-xs text-zinc-500">{p.sku}</div>
                      </Td>
                      <Td className="tabular-nums">{p.qty}</Td>
                      <Td className="tabular-nums">{rand(p.value_cents)}</Td>
                    </tr>
                  ))}
                </Table>
              ) : (
                <Empty>No orders in this period.</Empty>
              )}
            </Card>
          </div>
        </>
      )}
    </>
  );
}
