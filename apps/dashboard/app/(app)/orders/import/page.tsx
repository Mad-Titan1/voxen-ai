"use client";

import Link from "next/link";
import { useState } from "react";

import { Button, Card, ErrorBox, Notice, PageTitle, Textarea } from "@/components/ui";
import { api, ok, type Schemas } from "@/lib/api/client";
import { useAction } from "@/lib/use-api";

export default function ImportPage() {
  const [text, setText] = useState("");
  const [result, setResult] = useState<Schemas["ImportRes"]>();
  const action = useAction();

  const readFile = async (f: File | undefined) => {
    if (f) setText(await f.text());
  };

  return (
    <>
      <PageTitle sub="If the API was down during calls, the agent saved orders to a file on its server (fallback-orders.jsonl). Load it here so nothing is lost. Orders already imported are skipped.">
        Import saved orders
      </PageTitle>
      <Card>
        <div className="space-y-3">
          <input type="file" accept=".jsonl,.json,.txt" onChange={(e) => void readFile(e.target.files?.[0])} className="text-sm" />
          <Textarea rows={10} value={text} onChange={(e) => setText(e.target.value)} placeholder="…or paste the file's contents" />
          <ErrorBox>{action.error}</ErrorBox>
          <Button
            busy={action.busy}
            disabled={!text.trim()}
            onClick={() => void action.run(async () => setResult(await ok(api.POST("/api/v1/orders/import-fallback", { body: { jsonl: text } }))))}
          >
            Import
          </Button>
          {result ? (
            <Notice>
              Created {result.created.length} order(s), skipped {result.skipped.length}.
              <ul className="mt-2 list-disc pl-5">
                {result.created.map((ref) => (
                  <li key={ref}>{ref} (on hold for you to check)</li>
                ))}
                {result.skipped.map((s, i) => (
                  <li key={`s${i}`}>{s}</li>
                ))}
              </ul>
            </Notice>
          ) : null}
          <p className="text-sm text-zinc-600">
            Then check them under <Link className="underline" href="/orders?status=on_hold">Orders on hold</Link>.
          </p>
        </div>
      </Card>
    </>
  );
}
