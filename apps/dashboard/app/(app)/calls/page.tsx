"use client";

import Link from "next/link";
import { useRouter, useSearchParams } from "next/navigation";
import { Suspense, useState } from "react";

import { Badge, Button, Card, Empty, ErrorBox, Input, Loading, PageTitle, Select, Table, Td } from "@/components/ui";
import { api, ok } from "@/lib/api/client";
import { dateTime, duration, words } from "@/lib/format";
import { useApi } from "@/lib/use-api";

const OUTCOMES = ["all", "order", "enquiry", "message", "transfer", "abandoned"];
const PAGE = 50;

function Calls() {
  const params = useSearchParams();
  const router = useRouter();
  const outcome = params.get("outcome") ?? "all";
  const flagged = params.get("flagged") === "1";
  const q = params.get("q") ?? "";
  const offset = Number(params.get("offset") ?? "0");
  const [search, setSearch] = useState(q);
  const list = useApi(
    () =>
      ok(
        api.GET("/api/v1/calls", {
          params: { query: { outcome: outcome === "all" ? undefined : outcome, flagged: flagged || undefined, q: q || undefined, limit: PAGE, offset } },
        }),
      ),
    `${outcome}|${flagged}|${q}|${offset}`,
  );
  const go = (next: Record<string, string>) => {
    const p = new URLSearchParams({ outcome, q, flagged: flagged ? "1" : "", offset: "0", ...next });
    router.push(`/calls?${p.toString()}`);
  };

  return (
    <>
      <PageTitle sub="Every call the agent took, with a transcript and recording.">Calls</PageTitle>
      <Card>
        <form
          className="mb-4 flex flex-wrap gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            go({ q: search });
          }}
        >
          <Select aria-label="Outcome" className="w-auto" value={outcome} onChange={(e) => go({ outcome: e.target.value })}>
            {OUTCOMES.map((o) => (
              <option key={o} value={o}>
                {o}
              </option>
            ))}
          </Select>
          <label className="flex items-center gap-2 text-sm">
            <input type="checkbox" checked={flagged} onChange={(e) => go({ flagged: e.target.checked ? "1" : "" })} /> Flagged for review
          </label>
          <Input className="w-56 flex-1" placeholder="Customer or phone number" value={search} onChange={(e) => setSearch(e.target.value)} />
          <Button type="submit" variant="secondary">
            Search
          </Button>
        </form>
        <ErrorBox>{list.error}</ErrorBox>
        {list.loading ? (
          <Loading />
        ) : list.data?.calls.length ? (
          <>
            <Table head={["When", "Caller", "Outcome", "Length", "Language", "Summary"]}>
              {list.data.calls.map((c) => (
                <tr key={c.id}>
                  <Td className="whitespace-nowrap">
                    <Link className="font-medium text-emerald-800 underline" href={`/calls/${c.id}`}>
                      {dateTime(c.started_at)}
                    </Link>
                  </Td>
                  <Td>
                    {c.customer_name ?? "Unknown"}
                    <div className="text-xs text-zinc-500">{c.from_e164}</div>
                  </Td>
                  <Td>
                    {words(c.outcome) || "–"} {c.qa_flagged ? <Badge tone="red">review</Badge> : null}
                  </Td>
                  <Td className="tabular-nums">{duration(c.duration_s)}</Td>
                  <Td>{c.language_detected ?? "–"}</Td>
                  <Td className="max-w-md text-zinc-600">{c.summary ?? ""}</Td>
                </tr>
              ))}
            </Table>
            <div className="mt-4 flex items-center justify-between text-sm text-zinc-600">
              <span>
                {offset + 1}–{offset + list.data.calls.length} of {list.data.total}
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
          <Empty>No calls yet. Once the phone line is connected, every call shows up here.</Empty>
        )}
      </Card>
    </>
  );
}

export default function CallsPage() {
  return (
    <Suspense fallback={<Loading />}>
      <Calls />
    </Suspense>
  );
}
