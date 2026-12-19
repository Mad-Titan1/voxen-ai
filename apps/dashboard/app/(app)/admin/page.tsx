"use client";

import Link from "next/link";
import { useState } from "react";

import { Badge, Button, Card, Empty, ErrorBox, Loading, PageTitle, Select, Table, Td } from "@/components/ui";
import { useMe } from "@/components/shell";
import { api, ok } from "@/lib/api/client";
import { date, dateTime } from "@/lib/format";
import { useAction, useApi } from "@/lib/use-api";

const tone = (s: string) => (s === "high" ? "red" : s === "medium" ? "amber" : "grey");

export default function AdminPage() {
  const me = useMe();
  const [status, setStatus] = useState("open");
  const suppliers = useApi(() => ok(api.GET("/api/v1/admin/suppliers")), "admin-suppliers");
  const reviews = useApi(() => ok(api.GET("/api/v1/admin/reviews", { params: { query: { status } } })), status);
  const act = useAction();

  if (!me.is_platform_admin) return <ErrorBox>Voxen staff only.</ErrorBox>;

  const close = (id: string, next: string) =>
    void act.run(async () => {
      const note = next === "open" ? null : window.prompt("Note (optional)") ?? null;
      await ok(api.PATCH("/api/v1/admin/reviews/{id}", { params: { path: { id } }, body: { status: next, note } }));
      reviews.reload();
      suppliers.reload();
    });
  const openCall = (supplierId: string, callId: string) =>
    void act.run(async () => {
      await ok(api.POST("/auth/switch-supplier", { body: { supplier_id: supplierId } }));
      // A full load so the shell picks up the newly chosen business.
      // eslint-disable-next-line @next/next/no-location-assign-relative-destination
      window.location.assign(`/calls/${callId}`);
    });

  return (
    <>
      <PageTitle sub="Every supplier, and calls the automatic review flagged.">Founder admin</PageTitle>
      <ErrorBox>{suppliers.error ?? reviews.error ?? act.error}</ErrorBox>
      <Card title="Suppliers">
        {suppliers.loading ? (
          <Loading />
        ) : suppliers.data?.length ? (
          <Table head={["Business", "Plan", "Status", "Calls (month)", "Minutes", "Phone orders", "Flags", "Staff", "Since"]}>
            {suppliers.data.map((s) => (
              <tr key={s.id} className="border-t border-zinc-100">
                <Td className="font-medium">{s.name}</Td>
                <Td>{s.plan}</Td>
                <Td>
                  <Badge tone={s.status === "active" ? "green" : s.status === "past_due" ? "red" : "grey"}>{s.status}</Badge>
                </Td>
                <Td className="tabular-nums">{s.calls_month}</Td>
                <Td className="tabular-nums">{s.minutes_month}</Td>
                <Td className="tabular-nums">{s.orders_month}</Td>
                <Td className="tabular-nums">{s.open_reviews ? <Badge tone="red">{s.open_reviews}</Badge> : 0}</Td>
                <Td className="tabular-nums">{s.staff}</Td>
                <Td>{date(s.created_at)}</Td>
              </tr>
            ))}
          </Table>
        ) : (
          <Empty>No suppliers yet.</Empty>
        )}
      </Card>
      <Card
        title="Call review queue"
        className="mt-4"
        actions={
          <Select aria-label="Show" className="w-auto" value={status} onChange={(e) => setStatus(e.target.value)}>
            <option value="open">Open</option>
            <option value="resolved">Resolved</option>
            <option value="dismissed">Dismissed</option>
          </Select>
        }
      >
        {reviews.loading ? (
          <Loading />
        ) : reviews.data?.length ? (
          <ul className="divide-y divide-zinc-100 text-sm">
            {reviews.data.map((r) => (
              <li key={r.id} className="py-3">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="font-medium">{r.supplier_name}</span>
                  <span className="text-zinc-500">{dateTime(r.call_started_at)}</span>
                  {r.score != null ? <Badge tone={r.score < 70 ? "red" : "amber"}>{r.score}/100</Badge> : null}
                  <span className="text-xs text-zinc-400">by {r.reviewer}</span>
                </div>
                {r.call_summary ? <p className="mt-1 text-zinc-600">{r.call_summary}</p> : null}
                <ul className="mt-1 space-y-1">
                  {r.issues.map((i, n) => (
                    <li key={n} className="flex gap-2">
                      <Badge tone={tone(i.severity)}>{i.severity}</Badge>
                      <span>{i.detail}</span>
                    </li>
                  ))}
                </ul>
                {r.resolution_note ? <p className="mt-1 text-xs text-zinc-500">Note: {r.resolution_note}</p> : null}
                <div className="mt-2 flex flex-wrap gap-2">
                  <Button variant="secondary" onClick={() => openCall(r.supplier_id, r.call_id)}>
                    Open call
                  </Button>
                  {r.status === "open" ? (
                    <>
                      <Button busy={act.busy} onClick={() => close(r.id, "resolved")}>
                        Resolved
                      </Button>
                      <Button variant="secondary" busy={act.busy} onClick={() => close(r.id, "dismissed")}>
                        Not a problem
                      </Button>
                    </>
                  ) : (
                    <Button variant="secondary" busy={act.busy} onClick={() => close(r.id, "open")}>
                      Reopen
                    </Button>
                  )}
                </div>
              </li>
            ))}
          </ul>
        ) : (
          <Empty>Nothing {status}.</Empty>
        )}
      </Card>
      <p className="mt-4 text-xs text-zinc-500">
        <Link className="underline" href="/">
          Back to the dashboard
        </Link>
      </p>
    </>
  );
}
