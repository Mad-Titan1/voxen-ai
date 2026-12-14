import { Suspense } from "react";

import { getHealth } from "@/lib/api/health";
import { APP_NAME } from "@/lib/config";

async function ApiStatus() {
  const health = await getHealth();
  const ok = health?.status === "ok";
  return (
    <div
      className={`rounded-full px-4 py-2 text-sm font-medium ${ok ? "bg-emerald-100 text-emerald-800" : "bg-amber-100 text-amber-800"}`}
    >
      API: {health ? `${health.status} (database ${health.database}, v${health.version})` : "not reachable"}
    </div>
  );
}

export default function Home() {
  return (
    <main className="flex min-h-screen flex-col items-center justify-center gap-6 bg-zinc-50 p-8 font-sans">
      <h1 className="text-4xl font-semibold tracking-tight text-zinc-900">{APP_NAME}</h1>
      <p className="max-w-md text-center text-zinc-600">
        AI phone sales agent for South African wholesalers. The dashboard (orders, calls, customers,
        products, settings) is built in phase 6.
      </p>
      <Suspense fallback={<div className="text-sm text-zinc-500">Checking API…</div>}>
        <ApiStatus />
      </Suspense>
    </main>
  );
}
