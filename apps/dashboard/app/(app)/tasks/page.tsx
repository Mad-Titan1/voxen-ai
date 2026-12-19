"use client";

import Link from "next/link";
import { useState } from "react";

import { Badge, Button, Card, Empty, ErrorBox, Loading, PageTitle, Select } from "@/components/ui";
import { api, ok } from "@/lib/api/client";
import { dateTime, words } from "@/lib/format";
import { useAction, useApi } from "@/lib/use-api";

export default function TasksPage() {
  const [status, setStatus] = useState("open");
  const list = useApi(() => ok(api.GET("/api/v1/tasks", { params: { query: { status } } })), status);
  const action = useAction();
  const mark = (id: string, next: string) =>
    void action.run(async () => {
      await ok(api.PATCH("/api/v1/tasks/{id}", { params: { path: { id } }, body: { status: next } }));
      list.reload();
    });

  return (
    <>
      <PageTitle
        sub="Call-backs, hand-offs, holds and changes customers asked for."
        actions={
          <Select aria-label="Show" value={status} onChange={(e) => setStatus(e.target.value)}>
            <option value="open">Open</option>
            <option value="done">Done</option>
            <option value="cancelled">Cancelled</option>
          </Select>
        }
      >
        Tasks
      </PageTitle>
      <Card>
        <ErrorBox>{list.error ?? action.error}</ErrorBox>
        {list.loading ? (
          <Loading />
        ) : list.data?.length ? (
          <ul className="divide-y divide-zinc-100">
            {list.data.map((t) => (
              <li key={t.id} className="flex flex-wrap items-start justify-between gap-3 py-3 text-sm">
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <Badge tone="blue">{words(t.type)}</Badge>
                    {t.reason ? <span className="text-zinc-500">{words(t.reason)}</span> : null}
                    <span className="text-xs text-zinc-400">{dateTime(t.created_at)}</span>
                  </div>
                  <p className="mt-1 whitespace-pre-line text-zinc-800">{t.body}</p>
                  <div className="mt-1 flex gap-3 text-xs">
                    {t.customer_account_id ? (
                      <Link className="text-emerald-800 underline" href={`/customers/${t.customer_account_id}`}>
                        {t.customer_name ?? "Customer"}
                      </Link>
                    ) : null}
                    {t.call_id ? (
                      <Link className="text-emerald-800 underline" href={`/calls/${t.call_id}`}>
                        Call
                      </Link>
                    ) : null}
                  </div>
                </div>
                {t.status === "open" ? (
                  <Button variant="secondary" busy={action.busy} onClick={() => mark(t.id, "done")}>
                    Done
                  </Button>
                ) : (
                  <Button variant="ghost" busy={action.busy} onClick={() => mark(t.id, "open")}>
                    Reopen
                  </Button>
                )}
              </li>
            ))}
          </ul>
        ) : (
          <Empty>{status === "open" ? "No open tasks." : "Nothing here."}</Empty>
        )}
      </Card>
    </>
  );
}
