"use client";

import Link from "next/link";
import { useRouter, useSearchParams } from "next/navigation";
import { Suspense, useState } from "react";

import { useCan } from "@/components/shell";
import { Badge, Button, Card, Empty, ErrorBox, Field, Input, LinkButton, Loading, PageTitle, Table, Td } from "@/components/ui";
import { api, ok } from "@/lib/api/client";
import { parseRand, rand } from "@/lib/format";
import { useAction, useApi } from "@/lib/use-api";

const PAGE = 50;

function NewProduct() {
  const router = useRouter();
  const [open, setOpen] = useState(false);
  const [f, setF] = useState({ sku: "", description: "", brand: "", pack_size: "", price: "" });
  const action = useAction();
  if (!open) return <Button onClick={() => setOpen(true)}>Add product</Button>;
  const set = (k: keyof typeof f) => (e: { target: { value: string } }) => setF({ ...f, [k]: e.target.value });
  return (
    <Card title="New product" className="w-full">
      <form
        className="grid gap-3 sm:grid-cols-5"
        onSubmit={(e) => {
          e.preventDefault();
          const price = f.price.trim() ? parseRand(f.price) : null;
          if (f.price.trim() && price === null) {
            void action.run(() => Promise.reject(new Error("Price must be an amount like 45.99")));
            return;
          }
          void action.run(async () => {
            const p = await ok(
              api.POST("/api/v1/products", {
                body: { sku: f.sku.trim(), description: f.description.trim(), brand: f.brand || null, pack_size: f.pack_size || null, price_excl_vat_cents: price },
              }),
            );
            router.push(`/products/${p.product.id}`);
          });
        }}
      >
        <Field label="Code">
          <Input required value={f.sku} onChange={set("sku")} />
        </Field>
        <Field label="Description">
          <Input required value={f.description} onChange={set("description")} />
        </Field>
        <Field label="Brand">
          <Input value={f.brand} onChange={set("brand")} />
        </Field>
        <Field label="Pack size">
          <Input value={f.pack_size} onChange={set("pack_size")} placeholder="6 x 2L" />
        </Field>
        <Field label="Price excl. VAT (R)">
          <Input inputMode="decimal" value={f.price} onChange={set("price")} />
        </Field>
        <div className="flex gap-2 sm:col-span-5">
          <Button type="submit" busy={action.busy}>
            Create
          </Button>
          <Button type="button" variant="ghost" onClick={() => setOpen(false)}>
            Cancel
          </Button>
        </div>
        <div className="sm:col-span-5">
          <ErrorBox>{action.error}</ErrorBox>
        </div>
      </form>
    </Card>
  );
}

function Products() {
  const params = useSearchParams();
  const router = useRouter();
  const q = params.get("q") ?? "";
  const all = params.get("all") === "1";
  const offset = Number(params.get("offset") ?? "0");
  const [search, setSearch] = useState(q);
  const canEdit = useCan();
  const list = useApi(
    () => ok(api.GET("/api/v1/products", { params: { query: { q: q || undefined, all: all || undefined, limit: PAGE, offset } } })),
    `${q}|${all}|${offset}`,
  );
  const go = (next: Record<string, string>) => router.push(`/products?${new URLSearchParams({ q, all: all ? "1" : "", offset: "0", ...next }).toString()}`);

  return (
    <>
      <PageTitle
        sub="Your catalogue, default prices, stock and the names customers use on the phone."
        actions={
          <>
            <LinkButton href="/products/spoken-names">Names to check</LinkButton>
            {canEdit ? <NewProduct /> : null}
          </>
        }
      >
        Products
      </PageTitle>
      <Card>
        <form
          className="mb-4 flex flex-wrap gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            go({ q: search });
          }}
        >
          <Input className="w-56 flex-1" placeholder="Name, brand or code" value={search} onChange={(e) => setSearch(e.target.value)} />
          <label className="flex items-center gap-2 text-sm">
            <input type="checkbox" checked={all} onChange={(e) => go({ all: e.target.checked ? "1" : "" })} /> Show switched-off products
          </label>
          <Button type="submit" variant="secondary">
            Search
          </Button>
        </form>
        <ErrorBox>{list.error}</ErrorBox>
        {list.loading ? (
          <Loading />
        ) : list.data?.products.length ? (
          <>
            <Table head={["Product", "Code", "Default price excl. VAT", "Available"]}>
              {list.data.products.map((p) => (
                <tr key={p.id} className={p.active ? undefined : "opacity-60"}>
                  <Td>
                    <Link className="font-medium text-emerald-800 underline" href={`/products/${p.id}`}>
                      {p.description}
                    </Link>{" "}
                    <span className="text-zinc-500">{p.pack_size}</span> {p.active ? null : <Badge>off</Badge>}{" "}
                    {p.pending_names ? <Badge tone="amber">{p.pending_names} name(s) to check</Badge> : null}
                  </Td>
                  <Td>{p.sku}</Td>
                  <Td className="tabular-nums">{rand(p.price_excl_vat_cents)}</Td>
                  <Td className="tabular-nums">{p.available > 0 ? p.available : <Badge tone="red">out of stock</Badge>}</Td>
                </tr>
              ))}
            </Table>
            <div className="mt-4 flex items-center justify-between text-sm text-zinc-600">
              <span>
                {offset + 1}–{offset + list.data.products.length} of {list.data.total}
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
          <Empty>No products match.</Empty>
        )}
      </Card>
    </>
  );
}

export default function ProductsPage() {
  return (
    <Suspense fallback={<Loading />}>
      <Products />
    </Suspense>
  );
}
