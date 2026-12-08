import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { Link } from "@cloudflare/kumo/components/link";
import { Table } from "@cloudflare/kumo/components/table";
import { CubeIcon, DatabaseIcon, ShapesIcon } from "@phosphor-icons/react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { Async, CopyChip, EmptyState, KpiCard, Mono, Page, SearchField, Section } from "../components/ui";
import { useAccount, useAccountQuery } from "../lib/hooks";
import type { ContainerApp, DoNamespace } from "../lib/types";

type StorageFilter = "all" | "sqlite" | "kv";

export function DurableObjects() {
  const { t } = useTranslation();
  const account = useAccount();
  const namespaces = useAccountQuery<DoNamespace[]>(["do"], "/workers/durable_objects/namespaces");
  const containers = useAccountQuery<ContainerApp[]>(["containers"], "/containers/applications");
  const [storageFilter, setStorageFilter] = useState<StorageFilter>("all");
  const [filter, setFilter] = useState("");

  const list = namespaces.data ?? [];
  const sqliteCount = list.filter((n) => n.use_sqlite).length;
  const containerByNs = new Map<string, ContainerApp>();
  for (const app of containers.data ?? []) {
    if (app.durable_objects?.namespace_id) {
      containerByNs.set(app.durable_objects.namespace_id, app);
    }
  }
  const containerLinkedCount = list.filter((n) => containerByNs.has(n.id)).length;
  const q = filter.trim().toLowerCase();

  return (
    <Page title={t("nav.durableObjects")} description={t("durableObjects.description")}>
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
        <KpiCard
          label={t("durableObjects.namespaces")}
          value={namespaces.data ? list.length : "—"}
          icon={<ShapesIcon size={16} />}
          active={storageFilter === "all"}
          onClick={() => setStorageFilter("all")}
        />
        <KpiCard
          label={t("durableObjects.sqliteBacked")}
          value={namespaces.data ? sqliteCount : "—"}
          icon={<DatabaseIcon size={16} />}
          active={storageFilter === "sqlite"}
          onClick={() => setStorageFilter("sqlite")}
        />
        <KpiCard
          label={t("durableObjects.containerLinked")}
          value={namespaces.data ? containerLinkedCount : "—"}
          icon={<CubeIcon size={16} />}
        />
      </div>

      <Section
        title={t("durableObjects.namespaces")}
        count={namespaces.data?.length}
        toolbar={
          list.length > 0 ? (
            <div className="flex w-full flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-1">
                {(["all", "sqlite", "kv"] as const).map((mode) => (
                  <Button
                    key={mode}
                    size="sm"
                    variant={storageFilter === mode ? "primary" : "ghost"}
                    onClick={() => setStorageFilter(mode)}
                  >
                    {mode === "all"
                      ? t("logs.all")
                      : mode === "sqlite"
                        ? "SQLite"
                        : t("durableObjects.kvStorage")}
                  </Button>
                ))}
              </div>
              <SearchField value={filter} onChange={setFilter} placeholder={t("common.search")} className="max-w-xs" />
            </div>
          ) : undefined
        }
        flush
      >
        <Async
          query={namespaces}
          empty={(n) => n.length === 0}
          emptyState={<EmptyState icon={<ShapesIcon size={32} />} title={t("durableObjects.empty")} description={t("durableObjects.emptyHelp")} />}
        >
          {(rows) => {
            const shown = rows.filter(
              (n) =>
                (storageFilter === "all" || (storageFilter === "sqlite" ? n.use_sqlite : !n.use_sqlite)) &&
                (!q ||
                  n.class.toLowerCase().includes(q) ||
                  n.script.toLowerCase().includes(q) ||
                  n.id.toLowerCase().includes(q)),
            );
            if (shown.length === 0) return <EmptyState title={t("common.noMatches")} />;
            return (
              <Table>
                <Table.Header>
                  <Table.Row>
                    <Table.Head>{t("durableObjects.class")}</Table.Head>
                    <Table.Head>{t("workflows.worker")}</Table.Head>
                    <Table.Head>{t("durableObjects.storage")}</Table.Head>
                    <Table.Head>{t("nav.containers")}</Table.Head>
                    <Table.Head>{t("common.id")}</Table.Head>
                    <Table.Head />
                  </Table.Row>
                </Table.Header>
                <Table.Body>
                  {shown.map((n) => {
                    const linkedContainer = containerByNs.get(n.id);
                    return (
                      <Table.Row key={n.id}>
                        <Table.Cell className="font-medium">
                          <Mono>{n.class}</Mono>
                        </Table.Cell>
                        <Table.Cell>
                          <Link href={`/accounts/${account}/workers/${encodeURIComponent(n.script)}`}>{n.script}</Link>
                        </Table.Cell>
                        <Table.Cell>
                          <Badge variant={n.use_sqlite ? "info" : "neutral"}>
                            {n.use_sqlite ? "SQLite" : t("durableObjects.kvStorage")}
                          </Badge>
                        </Table.Cell>
                        <Table.Cell>
                          {linkedContainer ? (
                            <Link href={`/accounts/${account}/containers/${encodeURIComponent(linkedContainer.id)}`}>
                              {linkedContainer.name}
                            </Link>
                          ) : (
                            <span className="text-kumo-subtle">—</span>
                          )}
                        </Table.Cell>
                        <Table.Cell>
                          <CopyChip value={n.id} />
                        </Table.Cell>
                        <Table.Cell className="w-px text-right whitespace-nowrap">
                          <div className="inline-flex items-center gap-3 text-xs">
                            <Link href={`/accounts/${account}/workers/${encodeURIComponent(n.script)}?tab=settings`}>
                              {t("workers.tabs.settings")}
                            </Link>
                            <Link href={`/accounts/${account}/workers/${encodeURIComponent(n.script)}?tab=logs`}>
                              {t("workers.tabs.logs")}
                            </Link>
                          </div>
                        </Table.Cell>
                      </Table.Row>
                    );
                  })}
                </Table.Body>
              </Table>
            );
          }}
        </Async>
      </Section>
    </Page>
  );
}
