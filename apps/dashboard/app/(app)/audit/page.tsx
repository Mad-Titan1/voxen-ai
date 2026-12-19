"use client";

import { useState } from "react";

import { Button, Card, Empty, ErrorBox, Loading, PageTitle, Table, Td } from "@/components/ui";
import { api, ok } from "@/lib/api/client";
import { dateTime, words } from "@/lib/format";
import { useApi } from "@/lib/use-api";

const PAGE = 100;

export default function AuditPage() {
  const [offset, setOffset] = useState(0);
  const list = useApi(() => ok(api.GET("/api/v1/audit", { params: { query: { limit: PAGE, offset } } })), String(offset));
  return (
    <>
      <PageTitle sub="Who changed what. Entries can't be edited or deleted.">Audit log</PageTitle>
      <Card>
        <ErrorBox>{list.error}</ErrorBox>
        {list.loading ? (
          <Loading />
        ) : list.data?.entries.length ? (
          <>
            <Table head={["When", "Who", "What", "On"]}>
              {list.data.entries.map((e) => (
                <tr key={e.id} className="border-t border-zinc-100">
                  <Td>{dateTime(e.at)}</Td>
                  <Td>{e.actor.replace(/^user:/, "")}</Td>
                  <Td>{words(e.action.replace(".", " "))}</Td>
                  <Td>{words(e.entity)}</Td>
                </tr>
              ))}
            </Table>
            <div className="mt-3 flex justify-end gap-2">
              <Button variant="secondary" disabled={offset === 0} onClick={() => setOffset(Math.max(0, offset - PAGE))}>
                Newer
              </Button>
              <Button variant="secondary" disabled={offset + PAGE >= list.data.total} onClick={() => setOffset(offset + PAGE)}>
                Older
              </Button>
            </div>
          </>
        ) : (
          <Empty>Nothing yet.</Empty>
        )}
      </Card>
    </>
  );
}
