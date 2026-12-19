"use client";

import Link from "next/link";
import { useState } from "react";

import {
  Button,
  Card,
  Empty,
  ErrorBox,
  Loading,
  PageTitle,
  Table,
  Td,
} from "@/components/ui";
import { api, ok } from "@/lib/api/client";
import { date, rand } from "@/lib/format";
import { useApi } from "@/lib/use-api";

const PAGE = 50;

function invoiceNumber(n: number): string {
  return `INV-${String(n).padStart(6, "0")}`;
}

export default function InvoicesPage() {
  const [offset, setOffset] = useState(0);
  const list = useApi(
    () =>
      ok(
        api.GET("/api/v1/invoices", {
          params: { query: { limit: PAGE, offset } },
        }),
      ),
    String(offset),
  );
  return (
    <>
      <PageTitle sub="SARS tax invoices Voxen issued. Invoices made in Sage or Xero stay there.">
        Invoices
      </PageTitle>
      <Card>
        <ErrorBox>{list.error}</ErrorBox>
        {list.loading ? (
          <Loading />
        ) : list.data?.invoices.length ? (
          <>
            <Table head={["Number", "Date", "Customer", "Total", "Credited"]}>
              {list.data.invoices.map((i) => (
                <tr key={i.id} className="border-t border-zinc-100">
                  <Td>
                    <Link
                      className="font-medium text-emerald-800 underline"
                      href={`/invoices/${i.id}`}
                    >
                      {invoiceNumber(i.number)}
                    </Link>
                  </Td>
                  <Td>{date(i.issued_at)}</Td>
                  <Td>{i.customer_name ?? "—"}</Td>
                  <Td className="tabular-nums">{rand(i.total_cents)}</Td>
                  <Td className="tabular-nums">
                    {i.credited_cents ? rand(i.credited_cents) : ""}
                  </Td>
                </tr>
              ))}
            </Table>
            <div className="mt-3 flex items-center justify-between text-sm text-zinc-500">
              <span>
                {offset + 1}–{offset + list.data.invoices.length} of{" "}
                {list.data.total}
              </span>
              <span className="flex gap-2">
                <Button
                  variant="secondary"
                  disabled={offset === 0}
                  onClick={() => setOffset(Math.max(0, offset - PAGE))}
                >
                  Previous
                </Button>
                <Button
                  variant="secondary"
                  disabled={offset + PAGE >= list.data.total}
                  onClick={() => setOffset(offset + PAGE)}
                >
                  Next
                </Button>
              </span>
            </div>
          </>
        ) : (
          <Empty>
            No invoices yet. Voxen issues one when an order is dispatched, if
            Settings → Connections says Voxen makes tax invoices.
          </Empty>
        )}
      </Card>
    </>
  );
}
