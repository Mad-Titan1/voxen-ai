"use client";

import { useState } from "react";

import { Button, ErrorBox, Field, Input, Notice } from "@/components/ui";
import { api, ok } from "@/lib/api/client";
import { useAction } from "@/lib/use-api";

export default function LoginPage() {
  const [email, setEmail] = useState("");
  const [sent, setSent] = useState(false);
  const [devLink, setDevLink] = useState<string | null>(null);
  const action = useAction();

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    const res = await action.run(() => ok(api.POST("/auth/magic-link", { body: { email: email.trim() } })));
    if (res) {
      setSent(true);
      setDevLink(res.dev_link ?? null);
    }
  };

  if (sent) {
    return (
      <div className="space-y-4 text-sm">
        <h1 className="text-lg font-semibold">Check your email</h1>
        <p className="text-zinc-600">
          If <strong>{email}</strong> has a Voxen account, we&apos;ve sent a sign-in link. It works once and expires in 15
          minutes.
        </p>
        {devLink ? (
          <Notice>
            Test mode (no email set up): <a className="font-medium underline" href={devLink.replace(/^https?:\/\/[^/]+/, "")}>open the sign-in link</a>
          </Notice>
        ) : null}
        <button className="text-zinc-700 underline" onClick={() => setSent(false)}>
          Use a different email
        </button>
      </div>
    );
  }

  return (
    <form onSubmit={submit} className="space-y-4">
      <h1 className="text-lg font-semibold">Sign in</h1>
      <Field label="Work email">
        <Input type="email" required autoComplete="email" value={email} onChange={(e) => setEmail(e.target.value)} placeholder="you@business.co.za" />
      </Field>
      <ErrorBox>{action.error}</ErrorBox>
      <Button type="submit" busy={action.busy} className="w-full">
        Email me a sign-in link
      </Button>
      <div className="relative text-center text-xs text-zinc-400">
        <span className="bg-white px-2">or</span>
      </div>
      <a
        href="/auth/google/start"
        className="flex min-h-10 w-full items-center justify-center rounded-lg text-sm font-medium text-zinc-800 ring-1 ring-zinc-300 hover:bg-zinc-50"
      >
        Sign in with Google
      </a>
    </form>
  );
}
