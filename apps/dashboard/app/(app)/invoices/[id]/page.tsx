"use client";

import Link from "next/link";
import { use, useState } from "react";

import {
  Button,
  Card,
  ErrorBox,
  Field,
  Input,
  Loading,
  PageTitle,
  Table,
  Td,
} from "@/components/ui";
import { useCan } from "@/components/shell";
import { api, backendUrl, ok } from "@/lib/api/client";
import { date, rand } from "@/lib/format";
import { useAction, useApi } from "@/lib/use-api";

const linkBtn =
  "inline-flex min-h-10 items-center rounded-lg px-4 text-sm font-medium ring-1 ring-zinc-300 hover:bg-zinc-50";

export default function InvoicePage({
  params,
}: {
  params: Promise<{ id: string }>;
}) {
  const { id } = use(params);
  const inv = useApi(
    () => ok(api.GET("/api/v1/invoices/{id}", { params: { path: { id } } })),
    id,
  );
  const canCredit = useCan("accounts");
  const act = useAction();
  const [qty, setQty] = useState<Record<number, string>>({});
  const [reason, setReason] = useState("");

  if (inv.error) return <ErrorBox>{inv.error}</ErrorBox>;
  if (!inv.data) return <Loading />;
  const d = inv.data;
  const chosen = Object.entries(qty)
    .map(([line, q]) => ({ line: Number(line), qty: Number(q) }))
    .filter((l) => Number.isInteger(l.qty) && l.qty > 0);

  const credit = async (e: React.FormEvent) => {
    e.preventDefault();
    const res = await act.run(() =>
      ok(
        api.POST("/api/v1/invoices/{id}/credit-notes", {
          params: { path: { id } },
          body: { lines: chosen, reason },
        }),
      ),
    );
    if (res) {
      inv.set(res);
      setQty({});
      setReason("");
    }
  };

  return (
    <>
      <PageTitle
        sub={`${d.invoice.customer_name ?? ""} · ${date(d.invoice.issued_at)}`}
        actions={
          <span className="flex gap-2">
            {d.invoice.order_id ? (
              <Link className={linkBtn} href={`/orders/${d.invoice.order_id}`}>
                Order
              </Link>
            ) : null}
            <a
              className={linkBtn}
              href={backendUrl(`/api/v1/invoices/${id}/pdf`)}
              target="_blank"
              rel="noreferrer"
            >
              PDF
            </a>
          </span>
        }
      >
        Tax invoice {d.display_number}
      </PageTitle>
      <form onSubmit={credit} className="space-y-4">
        <Card title="Lines">
          <Table
            head={[
              "Code",
              "Item",
              "Qty",
              "Unit excl. VAT",
              "Total excl. VAT",
              ...(canCredit ? ["Credit qty"] : []),
            ]}
          >
            {d.lines.map((l, n) => (
              <tr key={n} className="border-t border-zinc-100">
                <Td>{l.sku}</Td>
                <Td>{l.description}</Td>
                <Td className="tabular-nums">{l.qty}</Td>
                <Td className="tabular-nums">
                  {rand(l.unit_price_excl_vat_cents)}
                </Td>
                <Td className="tabular-nums">
                  {rand(l.line_total_excl_vat_cents)}
                </Td>
                {canCredit ? (
                  <Td>
                    {l.creditable_qty > 0 ? (
                      <Input
                        className="w-20"
                        type="number"
                        min={0}
                        max={l.creditable_qty}
                        aria-label={`Credit quantity for ${l.description}`}
                        value={qty[n] ?? ""}
                        onChange={(e) =>
                          setQty({ ...qty, [n]: e.target.value })
                        }
                      />
                    ) : (
                      <span className="text-xs text-zinc-400">
                        fully credited
                      </span>
                    )}
                  </Td>
                ) : null}
              </tr>
            ))}
          </Table>
          <dl className="mt-3 grid max-w-xs grid-cols-2 gap-1 text-sm">
            <dt>Excl. VAT</dt>
            <dd className="text-right tabular-nums">
              {rand(d.invoice.subtotal_cents)}
            </dd>
            <dt>VAT 15%</dt>
            <dd className="text-right tabular-nums">
              {rand(d.invoice.vat_cents)}
            </dd>
            <dt className="font-semibold">Total</dt>
            <dd className="text-right font-semibold tabular-nums">
              {rand(d.invoice.total_cents)}
            </dd>
          </dl>
        </Card>
        {canCredit && chosen.length ? (
          <Card title="New credit note">
            <Field label="Reason (printed on the credit note)">
              <Input
                required
                value={reason}
                onChange={(e) => setReason(e.target.value)}
                placeholder="2 cases returned damaged"
              />
            </Field>
            <div className="mt-3">
              <Button type="submit" busy={act.busy}>
                Issue credit note
              </Button>
            </div>
          </Card>
        ) : null}
        <ErrorBox>{act.error}</ErrorBox>
      </form>
      {d.credit_notes.length ? (
        <Card title="Credit notes" className="mt-4">
          <ul className="divide-y divide-zinc-100 text-sm">
            {d.credit_notes.map((c) => (
              <li
                key={c.id}
                className="flex flex-wrap items-center justify-between gap-2 py-2"
              >
                <span>
                  <span className="font-medium">{c.display_number}</span> ·{" "}
                  {date(c.issued_at)} · {c.reason}
                </span>
                <span className="flex items-center gap-3">
                  <span className="tabular-nums">−{rand(c.total_cents)}</span>
                  <a
                    className="text-emerald-800 underline"
                    href={backendUrl(`/api/v1/credit-notes/${c.id}/pdf`)}
                    target="_blank"
                    rel="noreferrer"
                  >
                    PDF
                  </a>
                </span>
              </li>
            ))}
          </ul>
        </Card>
      ) : null}
    </>
  );
}
