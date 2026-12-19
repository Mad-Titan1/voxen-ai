"use client";

import { useParams } from "next/navigation";
import { useState } from "react";

import { ProductPicker } from "@/components/product-picker";
import { useCan } from "@/components/shell";
import { Badge, Button, Card, Empty, ErrorBox, Field, Input, Loading, PageTitle, Select, Table, Td } from "@/components/ui";
import { api, ok, type Schemas } from "@/lib/api/client";
import { dateTime, parseRand, rand } from "@/lib/format";
import { useAction, useApi } from "@/lib/use-api";

type Full = Schemas["ProductFull"];

function Details({ d, onSaved }: { d: Full; onSaved: (f: Full) => void }) {
  const p = d.product;
  const canEdit = useCan();
  const [f, setF] = useState({ description: p.description, brand: p.brand ?? "", pack_size: p.pack_size ?? "" });
  const action = useAction();
  const save = (body: Schemas["ProductPatch"]) =>
    void action.run(async () => onSaved(await ok(api.PATCH("/api/v1/products/{id}", { params: { path: { id: p.id } }, body }))));
  return (
    <Card
      title="Details"
      actions={
        canEdit ? (
          <Button variant={p.active ? "danger" : "secondary"} busy={action.busy} onClick={() => save({ active: !p.active })}>
            {p.active ? "Switch off" : "Switch on"}
          </Button>
        ) : null
      }
    >
      <form
        className="grid gap-3 sm:grid-cols-3"
        onSubmit={(e) => {
          e.preventDefault();
          save({ description: f.description, brand: f.brand || null, pack_size: f.pack_size || null });
        }}
      >
        <Field label="Description">
          <Input disabled={!canEdit} value={f.description} onChange={(e) => setF({ ...f, description: e.target.value })} />
        </Field>
        <Field label="Brand">
          <Input disabled={!canEdit} value={f.brand} onChange={(e) => setF({ ...f, brand: e.target.value })} />
        </Field>
        <Field label="Pack size">
          <Input disabled={!canEdit} value={f.pack_size} onChange={(e) => setF({ ...f, pack_size: e.target.value })} />
        </Field>
        {canEdit ? (
          <div className="sm:col-span-3">
            <ErrorBox>{action.error}</ErrorBox>
            <Button type="submit" variant="secondary" busy={action.busy}>
              Save details
            </Button>
          </div>
        ) : null}
      </form>
    </Card>
  );
}

function Prices({ d, onSaved }: { d: Full; onSaved: (f: Full) => void }) {
  const canEdit = useCan();
  const [list, setList] = useState(d.price_lists.find((x) => x.is_default)?.id ?? d.price_lists[0]?.id ?? "");
  const [minQty, setMinQty] = useState("1");
  const [price, setPrice] = useState("");
  const action = useAction();
  const id = d.product.id;
  return (
    <Card title="Prices (excl. VAT)">
      {d.prices.length ? (
        <Table head={["Price list", "From qty", "Price", ""]}>
          {d.prices.map((p) => (
            <tr key={`${p.price_list_id}-${p.min_qty}`}>
              <Td>{p.price_list_name}</Td>
              <Td className="tabular-nums">{p.min_qty}</Td>
              <Td className="tabular-nums">{rand(p.price_excl_vat_cents)}</Td>
              <Td>
                {canEdit ? (
                  <Button
                    variant="ghost"
                    busy={action.busy}
                    onClick={() =>
                      void action.run(async () =>
                        onSaved(await ok(api.POST("/api/v1/products/{id}/prices/delete", { params: { path: { id } }, body: { price_list_id: p.price_list_id, min_qty: p.min_qty } }))),
                      )
                    }
                  >
                    Remove
                  </Button>
                ) : null}
              </Td>
            </tr>
          ))}
        </Table>
      ) : (
        <Empty>No price yet: the agent can&apos;t sell this product until it has one.</Empty>
      )}
      {canEdit ? (
        <form
          className="mt-4 grid gap-2 sm:grid-cols-4"
          onSubmit={(e) => {
            e.preventDefault();
            const cents = parseRand(price);
            const qty = Number(minQty);
            if (cents === null || !Number.isInteger(qty) || qty < 1) {
              void action.run(() => Promise.reject(new Error("Enter a price like 45.99 and a whole quantity of 1 or more.")));
              return;
            }
            void action.run(async () => {
              onSaved(await ok(api.PUT("/api/v1/products/{id}/prices", { params: { path: { id } }, body: { price_list_id: list, min_qty: qty, price_excl_vat_cents: cents } })));
              setPrice("");
            });
          }}
        >
          <Field label="Price list">
            <Select value={list} onChange={(e) => setList(e.target.value)}>
              {d.price_lists.map((x) => (
                <option key={x.id} value={x.id}>
                  {x.name}
                </option>
              ))}
            </Select>
          </Field>
          <Field label="From qty" hint="Volume break">
            <Input type="number" min={1} value={minQty} onChange={(e) => setMinQty(e.target.value)} />
          </Field>
          <Field label="Price (R)">
            <Input inputMode="decimal" required value={price} onChange={(e) => setPrice(e.target.value)} />
          </Field>
          <div className="flex items-end">
            <Button type="submit" variant="secondary" busy={action.busy}>
              Set price
            </Button>
          </div>
        </form>
      ) : null}
      <div className="mt-2">
        <ErrorBox>{action.error}</ErrorBox>
      </div>
    </Card>
  );
}

function Stock({ d, onSaved }: { d: Full; onSaved: (f: Full) => void }) {
  const canEdit = useCan("dispatch");
  const main = d.stock[0];
  const [onHand, setOnHand] = useState(String(main?.on_hand ?? 0));
  const action = useAction();
  return (
    <Card title="Stock">
      {d.stock.length ? (
        <ul className="mb-3 space-y-1 text-sm">
          {d.stock.map((s) => (
            <li key={s.warehouse} className="flex justify-between">
              <span>{s.warehouse}</span>
              <span className="tabular-nums">
                {s.on_hand} on hand, {s.reserved} reserved {s.synced_at ? <span className="text-xs text-zinc-500">(synced {dateTime(s.synced_at)})</span> : null}
              </span>
            </li>
          ))}
        </ul>
      ) : null}
      {canEdit ? (
        <form
          className="flex items-end gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            void action.run(async () =>
              onSaved(await ok(api.PUT("/api/v1/products/{id}/stock", { params: { path: { id: d.product.id } }, body: { on_hand: Number(onHand), warehouse: main?.warehouse ?? null } }))),
            );
          }}
        >
          <Field label="On hand">
            <Input type="number" min={0} value={onHand} onChange={(e) => setOnHand(e.target.value)} />
          </Field>
          <Button type="submit" variant="secondary" busy={action.busy}>
            Update
          </Button>
        </form>
      ) : null}
      <ErrorBox>{action.error}</ErrorBox>
    </Card>
  );
}

function SpokenNames({ d, onSaved }: { d: Full; onSaved: (f: Full) => void }) {
  const canEdit = useCan("sales");
  const [phrase, setPhrase] = useState("");
  const [language, setLanguage] = useState("en-ZA");
  const action = useAction();
  return (
    <Card title="What customers call it">
      <p className="mb-2 text-sm text-zinc-600">Nicknames, slang and other languages help the agent recognise this product on the phone.</p>
      <div className="flex flex-wrap gap-2">
        {d.spoken_names.map((n) => (
          <Badge key={n.id} tone={n.approved ? "green" : "amber"}>
            {n.phrase} ({n.language}){n.approved ? "" : " – to check"}
          </Badge>
        ))}
        {!d.spoken_names.length ? <span className="text-sm text-zinc-500">None yet.</span> : null}
      </div>
      {canEdit ? (
        <form
          className="mt-3 flex flex-wrap items-end gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            void action.run(async () => {
              onSaved(await ok(api.POST("/api/v1/products/{id}/spoken-names", { params: { path: { id: d.product.id } }, body: { phrase: phrase.trim(), language } })));
              setPhrase("");
            });
          }}
        >
          <Input className="w-48 flex-1" required placeholder="e.g. Coke two litre" value={phrase} onChange={(e) => setPhrase(e.target.value)} aria-label="Name" />
          <Select className="w-32" value={language} onChange={(e) => setLanguage(e.target.value)} aria-label="Language">
            <option value="en-ZA">English</option>
            <option value="af-ZA">Afrikaans</option>
            <option value="zu-ZA">isiZulu</option>
          </Select>
          <Button type="submit" variant="secondary" busy={action.busy}>
            Add
          </Button>
        </form>
      ) : null}
      <ErrorBox>{action.error}</ErrorBox>
    </Card>
  );
}

function Substitutes({ d, onSaved, reload }: { d: Full; onSaved: (f: Full) => void; reload: () => void }) {
  const canEdit = useCan("sales");
  const action = useAction();
  return (
    <Card title="If out of stock, offer">
      {d.substitutes.length ? (
        <ol className="mb-3 list-decimal space-y-1 pl-5 text-sm">
          {d.substitutes.map((s) => (
            <li key={s.id}>
              {s.description} <span className="text-zinc-500">{s.sku}</span>{" "}
              {canEdit ? (
                <button
                  className="text-xs text-zinc-500 underline"
                  onClick={() =>
                    void action.run(async () => {
                      await ok(api.DELETE("/api/v1/substitutes/{id}", { params: { path: { id: s.id } } }));
                      reload();
                    })
                  }
                >
                  remove
                </button>
              ) : null}
            </li>
          ))}
        </ol>
      ) : (
        <p className="mb-3 text-sm text-zinc-500">No substitutes set.</p>
      )}
      {canEdit ? (
        <ProductPicker
          placeholder="Add a substitute"
          onPick={(p) =>
            void action.run(async () =>
              onSaved(await ok(api.POST("/api/v1/products/{id}/substitutes", { params: { path: { id: d.product.id } }, body: { substitute_product_id: p.id } }))),
            )
          }
        />
      ) : null}
      <ErrorBox>{action.error}</ErrorBox>
    </Card>
  );
}

export default function ProductPage() {
  const { id } = useParams<{ id: string }>();
  const full = useApi(() => ok(api.GET("/api/v1/products/{id}", { params: { path: { id } } })), id);
  if (full.error) return <ErrorBox>{full.error}</ErrorBox>;
  if (!full.data) return <Loading />;
  const d = full.data;
  return (
    <>
      <PageTitle sub={`${d.product.sku}${d.product.pack_size ? ` · ${d.product.pack_size}` : ""}`}>
        {d.product.description} {d.product.active ? null : <Badge>switched off</Badge>}
      </PageTitle>
      <div className="grid gap-4 lg:grid-cols-2">
        <Details key={`d${d.product.description}${d.product.active}`} d={d} onSaved={full.set} />
        <Prices d={d} onSaved={full.set} />
        <Stock key={`s${d.stock[0]?.on_hand}`} d={d} onSaved={full.set} />
        <SpokenNames d={d} onSaved={full.set} />
        <Substitutes d={d} onSaved={full.set} reload={full.reload} />
      </div>
    </>
  );
}
