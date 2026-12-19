"use client";

import { useState } from "react";

import { Button, Card, ErrorBox, Field, Input, Notice, PageTitle } from "@/components/ui";
import { api, ok, type Schemas } from "@/lib/api/client";
import { useAction } from "@/lib/use-api";

export default function PrivacyPage() {
  const [who, setWho] = useState("");
  const [confirm, setConfirm] = useState("");
  const [found, setFound] = useState<Schemas["SubjectReport"]>();
  const [erased, setErased] = useState(false);
  const act = useAction();

  const lookup = async (e: React.FormEvent) => {
    e.preventDefault();
    setErased(false);
    const r = await act.run(() => ok(api.POST("/api/v1/privacy/lookup", { body: { who } })));
    if (r) setFound(r);
  };
  const erase = async () => {
    const r = await act.run(() => ok(api.POST("/api/v1/privacy/erase", { body: { who, confirm } })));
    if (r) {
      setErased(true);
      setConfirm("");
    }
  };

  return (
    <>
      <PageTitle sub="When someone asks what you hold about them, or asks you to delete it (POPIA).">Privacy requests</PageTitle>
      <Card title="Find a person">
        <form onSubmit={lookup} className="flex flex-wrap items-end gap-2">
          <div className="min-w-64 flex-1">
            <Field label="Phone number or email">
              <Input required value={who} onChange={(e) => setWho(e.target.value)} placeholder="082 123 4567" />
            </Field>
          </div>
          <Button type="submit" busy={act.busy}>
            Look up
          </Button>
        </form>
        <ErrorBox>{act.error}</ErrorBox>
      </Card>
      {found ? (
        <Card title={`What Voxen holds for ${found.matched}`} className="mt-4">
          <ul className="space-y-1 text-sm">
            <li>
              Contacts: {found.contacts.length ? found.contacts.map((c) => `${c.name}${c.business_name ? ` (${c.business_name})` : ""}`).join(", ") : "none"}
            </li>
            <li>Calls: {found.calls} (recordings: {found.recordings}, transcript lines: {found.transcript_lines})</li>
            <li>WhatsApp and email messages: {found.messages}</li>
            <li>Orders: {found.orders} (kept for SARS for five years; erasing removes the person&apos;s name and number from them)</li>
          </ul>
          {erased ? (
            <div className="mt-4">
              <Notice>Erased. The request is logged (without the number) in the audit log.</Notice>
            </div>
          ) : (
            <div className="mt-4 rounded-lg p-3 ring-1 ring-red-200">
              <p className="mb-2 text-sm text-red-900">
                Erasing deletes their recordings and transcripts and removes their name, number and email. It can&apos;t be undone.
              </p>
              <div className="flex flex-wrap items-end gap-2">
                <Field label="Type ERASE to confirm">
                  <Input className="w-40" value={confirm} onChange={(e) => setConfirm(e.target.value)} />
                </Field>
                <Button variant="danger" disabled={confirm !== "ERASE"} busy={act.busy} onClick={erase}>
                  Erase this person
                </Button>
              </div>
            </div>
          )}
        </Card>
      ) : null}
    </>
  );
}
