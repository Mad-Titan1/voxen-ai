"use client";

import Link from "next/link";

import { useCan } from "@/components/shell";
import { Badge, Button, Card, Empty, ErrorBox, Loading, PageTitle, Table, Td } from "@/components/ui";
import { api, ok } from "@/lib/api/client";
import { dateTime } from "@/lib/format";
import { useAction, useApi } from "@/lib/use-api";

export default function SpokenNamesPage() {
  const list = useApi(() => ok(api.GET("/api/v1/spoken-names")), "names");
  const action = useAction();
  const canEdit = useCan("sales");
  const decide = (id: string, approved: boolean) =>
    void action.run(async () => {
      if (approved) await ok(api.PATCH("/api/v1/spoken-names/{id}", { params: { path: { id } }, body: { approved: true } }));
      else await ok(api.DELETE("/api/v1/spoken-names/{id}", { params: { path: { id } } }));
      list.reload();
    });

  return (
    <>
      <PageTitle sub="When a caller used a new name for a product and confirmed it, the agent saved it here. Approve it so the agent recognises it next time.">
        Names to check
      </PageTitle>
      <Card>
        <ErrorBox>{list.error ?? action.error}</ErrorBox>
        {list.loading ? (
          <Loading />
        ) : list.data?.length ? (
          <Table head={["Caller said", "Means", "Language", "Heard", ""]}>
            {list.data.map((n) => (
              <tr key={n.id}>
                <Td className="font-medium">&ldquo;{n.phrase}&rdquo;</Td>
                <Td>
                  <Link className="text-emerald-800 underline" href={`/products/${n.product_id}`}>
                    {n.description}
                  </Link>
                  <div className="text-xs text-zinc-500">{n.sku}</div>
                </Td>
                <Td>
                  <Badge>{n.language}</Badge>
                </Td>
                <Td>{dateTime(n.created_at)}</Td>
                <Td>
                  {canEdit ? (
                    <span className="flex gap-1">
                      <Button variant="secondary" busy={action.busy} onClick={() => decide(n.id, true)}>
                        Approve
                      </Button>
                      <Button variant="ghost" busy={action.busy} onClick={() => decide(n.id, false)}>
                        Reject
                      </Button>
                    </span>
                  ) : null}
                </Td>
              </tr>
            ))}
          </Table>
        ) : (
          <Empty>Nothing to check.</Empty>
        )}
      </Card>
    </>
  );
}
