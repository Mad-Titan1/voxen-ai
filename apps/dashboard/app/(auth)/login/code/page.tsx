"use client";

import { useRouter } from "next/navigation";
import { useState } from "react";

import { Button, ErrorBox, Field, Input } from "@/components/ui";
import { api, ok } from "@/lib/api/client";
import { useAction } from "@/lib/use-api";

export default function CodePage() {
  const [code, setCode] = useState("");
  const action = useAction();
  const router = useRouter();

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    const me = await action.run(() => ok(api.POST("/auth/second-factor", { body: { code: code.replace(/\s/g, "") } })));
    if (me) router.replace("/");
  };

  return (
    <form onSubmit={submit} className="space-y-4">
      <h1 className="text-lg font-semibold">Enter your code</h1>
      <p className="text-sm text-zinc-600">Open your authenticator app and type the 6-digit code for Voxen.</p>
      <Field label="Code">
        <Input inputMode="numeric" autoComplete="one-time-code" required maxLength={7} value={code} onChange={(e) => setCode(e.target.value)} />
      </Field>
      <ErrorBox>{action.error}</ErrorBox>
      <Button type="submit" busy={action.busy} className="w-full">
        Continue
      </Button>
    </form>
  );
}
