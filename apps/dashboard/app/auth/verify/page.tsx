"use client";

import Link from "next/link";
import { useRouter, useSearchParams } from "next/navigation";
import { Suspense, useEffect, useRef, useState } from "react";

import { api, ok } from "@/lib/api/client";

function Verify() {
  const params = useSearchParams();
  const router = useRouter();
  const token = params.get("token") ?? "";
  const [error, setError] = useState<string>();
  const started = useRef(false);

  useEffect(() => {
    // The link works once: never send it twice (React runs effects twice in development).
    if (started.current) return;
    started.current = true;
    ok(api.POST("/auth/verify", { body: { token } })).then(
      (me) => router.replace(me.needs_second_factor ? "/login/code" : me.must_setup_2fa ? "/setup-2fa" : "/"),
      () => setError("This sign-in link has expired or was already used."),
    );
  }, [token, router]);

  return (
    <main className="flex min-h-screen items-center justify-center bg-zinc-50 p-4 text-sm">
      {error ? (
        <div className="space-y-3 text-center">
          <p className="text-zinc-800">{error}</p>
          <Link className="font-medium text-emerald-800 underline" href="/login">
            Get a new link
          </Link>
        </div>
      ) : (
        <p className="text-zinc-600">Signing you in…</p>
      )}
    </main>
  );
}

export default function VerifyPage() {
  return (
    <Suspense>
      <Verify />
    </Suspense>
  );
}
