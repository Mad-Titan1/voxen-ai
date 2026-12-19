"use client";

import Link from "next/link";
import { useParams } from "next/navigation";

import { Badge, Card, Empty, ErrorBox, Loading, PageTitle } from "@/components/ui";
import { api, backendUrl, ok } from "@/lib/api/client";
import { dateTime, duration, words } from "@/lib/format";
import { useApi } from "@/lib/use-api";

export default function CallPage() {
  const { id } = useParams<{ id: string }>();
  const call = useApi(() => ok(api.GET("/api/v1/calls/{id}", { params: { path: { id } } })), id);
  if (call.error) return <ErrorBox>{call.error}</ErrorBox>;
  if (!call.data) return <Loading />;
  const c = call.data.call;
  return (
    <>
      <PageTitle sub={`${c.from_e164 ?? "Hidden number"} · ${duration(c.duration_s)} · ${c.language_detected ?? "language unknown"}`}>
        Call from {c.customer_name ?? "unknown caller"} {c.qa_flagged ? <Badge tone="red">flagged for review</Badge> : null}
      </PageTitle>
      <div className="grid gap-4 lg:grid-cols-3">
        <Card title="Transcript" className="lg:col-span-2">
          {call.data.turns.length ? (
            <ol className="space-y-3 text-sm">
              {call.data.turns.map((t, i) =>
                t.speaker === "tool" ? (
                  <li key={i} className="text-xs text-zinc-400">
                    ⚙ {t.tool_name}
                  </li>
                ) : (
                  <li key={i} className={t.speaker === "agent" ? "pr-10" : "pl-10 text-right"}>
                    <div className={`inline-block rounded-2xl px-3 py-2 ${t.speaker === "agent" ? "bg-emerald-50 text-emerald-950" : "bg-zinc-100 text-zinc-900"}`}>
                      {t.text_original}
                      {t.text_english && t.text_english !== t.text_original ? <div className="mt-1 text-xs text-zinc-500 italic">{t.text_english}</div> : null}
                    </div>
                    <div className="mt-0.5 text-xs text-zinc-400">
                      {t.speaker}
                      {t.latency_ms ? ` · ${t.latency_ms} ms` : ""}
                    </div>
                  </li>
                ),
              )}
            </ol>
          ) : (
            <Empty>No transcript saved.</Empty>
          )}
        </Card>
        <div className="space-y-4">
          <Card title="Recording">
            {call.data.has_recording ? (
              <audio controls preload="none" className="w-full" src={backendUrl(`/api/v1/calls/${id}/recording`)} />
            ) : (
              <p className="text-sm text-zinc-500">No recording (deleted after the retention period, or not recorded).</p>
            )}
          </Card>
          <Card title="Result">
            <dl className="space-y-2 text-sm">
              <div>
                <dt className="text-zinc-500">Started</dt>
                <dd>{dateTime(c.started_at)}</dd>
              </div>
              <div>
                <dt className="text-zinc-500">Outcome</dt>
                <dd>{words(c.outcome) || "–"}</dd>
              </div>
              {c.summary ? (
                <div>
                  <dt className="text-zinc-500">Summary</dt>
                  <dd>{c.summary}</dd>
                </div>
              ) : null}
              {c.order_id ? (
                <Link className="block text-emerald-800 underline" href={`/orders/${c.order_id}`}>
                  Open the order
                </Link>
              ) : null}
              {c.customer_account_id ? (
                <Link className="block text-emerald-800 underline" href={`/customers/${c.customer_account_id}`}>
                  Customer page
                </Link>
              ) : null}
            </dl>
          </Card>
        </div>
      </div>
    </>
  );
}
