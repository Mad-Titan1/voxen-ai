"use client";

import { useEffect, useState } from "react";

import { api, ok, type Schemas } from "@/lib/api/client";
import { rand } from "@/lib/format";

import { Input } from "./ui";

/** Type to find a product; calls `onPick` with the chosen one. */
export function ProductPicker({ onPick, placeholder = "Find a product by name or code" }: { onPick: (p: Schemas["ProductRow"]) => void; placeholder?: string }) {
  const [q, setQ] = useState("");
  const [hits, setHits] = useState<Schemas["ProductRow"][]>([]);

  useEffect(() => {
    if (q.trim().length < 2) return;
    const t = setTimeout(() => {
      ok(api.GET("/api/v1/products", { params: { query: { q, limit: 8 } } })).then(
        (r) => setHits(r.products),
        () => setHits([]),
      );
    }, 200);
    return () => clearTimeout(t);
  }, [q]);

  const shown = q.trim().length < 2 ? [] : hits;
  return (
    <div className="relative">
      <Input value={q} onChange={(e) => setQ(e.target.value)} placeholder={placeholder} aria-label="Product" />
      {shown.length ? (
        <ul className="absolute z-10 mt-1 max-h-72 w-full overflow-auto rounded-lg bg-white text-sm shadow-lg ring-1 ring-zinc-200">
          {shown.map((p) => (
            <li key={p.id}>
              <button
                type="button"
                className="flex w-full items-center justify-between gap-3 px-3 py-2 text-left hover:bg-zinc-50"
                onClick={() => {
                  onPick(p);
                  setQ("");
                  setHits([]);
                }}
              >
                <span>
                  {p.description} {p.pack_size ? <span className="text-zinc-500">{p.pack_size}</span> : null}
                  <span className="block text-xs text-zinc-500">
                    {p.sku} · {p.available} available
                  </span>
                </span>
                <span className="tabular-nums text-zinc-700">{rand(p.price_excl_vat_cents)}</span>
              </button>
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}
