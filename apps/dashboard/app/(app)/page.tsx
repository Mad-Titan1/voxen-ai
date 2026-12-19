"use client";

import Link from "next/link";

import { useMe } from "@/components/shell";
import { Card, Empty, ErrorBox, Loading, PageTitle, Stat, StatusBadge, Table, Td } from "@/components/ui";
import { api, ok } from "@/lib/api/client";
import { dateTime, orderRef, rand } from "@/lib/format";
import { useApi } from "@/lib/use-api";

export default function TodayPage() {
  const me = useMe();
  const today = useApi(() => ok(api.GET("/api/v1/today")), "today");
  const attention = useApi(() => ok(api.GET("/api/v1/orders", { params: { query: { status: "attention", limit: 10 } } })), "attention");

  return (
    <>
      <PageTitle sub={me.supplier?.name}>Today</PageTitle>
      <ErrorBox>{today.error}</ErrorBox>
      {today.data ? (
        <div className="grid grid-cols-2 gap-3 lg:grid-cols-4">
          <Stat label="Calls" value={today.data.calls} href="/calls" />
          <Stat label="Orders" value={today.data.orders} href="/orders" />
          <Stat label="Order value" value={rand(today.data.order_value_cents)} />
          <Stat label="Need attention" value={today.data.needs_attention} href="/orders?status=attention" tone={today.data.needs_attention ? "red" : undefined} />
          <Stat label="Open tasks" value={today.data.open_tasks} href="/tasks" />
          <Stat label="Suggestions taken" value={today.data.suggestion_lines} />
          <Stat label="Lost sales (out of stock)" value={today.data.lost_sales} href="/reports" />
        </div>
      ) : today.loading ? (
        <Loading />
      ) : null}
      <Card title="Needs a person" className="mt-6">
        {attention.data ? (
          attention.data.orders.length ? (
            <Table head={["Order", "Customer", "Status", "Total", "When"]}>
              {attention.data.orders.map((o) => (
                <tr key={o.id}>
                  <Td>
                    <Link className="font-medium text-emerald-800 underline" href={`/orders/${o.id}`}>
                      {orderRef(o.order_number)}
                    </Link>
                  </Td>
                  <Td>{o.customer_name ?? "Unknown caller"}</Td>
                  <Td>
                    <StatusBadge status={o.status} />
                    {o.hold_reason ? <div className="text-xs text-zinc-500">{o.hold_reason.replaceAll("_", " ")}</div> : null}
                  </Td>
                  <Td className="tabular-nums">{rand(o.total_cents)}</Td>
                  <Td>{dateTime(o.created_at)}</Td>
                </tr>
              ))}
            </Table>
          ) : (
            <Empty>Nothing waiting. Orders on hold or unconfirmed for 2 hours show up here.</Empty>
          )
        ) : (
          <Loading />
        )}
      </Card>
    </>
  );
}
