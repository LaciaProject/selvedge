import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { Select } from "@cloudflare/kumo/components/select";
import { Table } from "@cloudflare/kumo/components/table";
import { ArrowsClockwiseIcon, ClipboardTextIcon } from "@phosphor-icons/react";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { Async, EmptyState, Mono, Section, Time } from "./ui";
import { api } from "../lib/api";
import type { AuditEntry } from "../lib/types";

const RESOURCES = [
  "all",
  "workers",
  "kv",
  "d1",
  "r2",
  "queues",
  "workflows",
  "containers",
  "access",
  "members",
  "tokens",
  "governance",
  "account",
  "zones",
  "users",
] as const;

function statusVariant(code: number): "success" | "warning" | "error" | "neutral" {
  if (code >= 200 && code < 300) return "success";
  if (code >= 400 && code < 500) return "warning";
  if (code >= 500) return "error";
  return "neutral";
}

function compactPath(path: string): string {
  return path.replace(/^\/client\/v4\/accounts\/[0-9a-f]{32}/, "").replace(/^\/client\/v4/, "") || "/";
}

export function AuditLogSection({
  queryKey,
  path,
  showAccount = false,
}: {
  queryKey: unknown[];
  path: string;
  showAccount?: boolean;
}) {
  const { t } = useTranslation();
  const [resource, setResource] = useState<string>("all");
  const [limit, setLimit] = useState(50);

  const qs = new URLSearchParams();
  qs.set("limit", String(limit));
  if (resource !== "all") qs.set("resource", resource);

  const logs = useQuery({
    queryKey: [...queryKey, resource, limit],
    queryFn: () => api<AuditEntry[]>(`${path}?${qs.toString()}`),
  });

  const resourceItems = Object.fromEntries(RESOURCES.map((r) => [r, t(`governance.resources.${r}`)]));

  return (
    <Section
      title={t("governance.auditTitle")}
      description={t("governance.auditHelp")}
      actions={
        <div className="flex flex-wrap items-center gap-2">
          <div className="w-40">
            <Select
              label={t("governance.resource")}
              hideLabel
              value={resource}
              onValueChange={(v) => {
                setResource(String(v));
                setLimit(50);
              }}
              items={resourceItems}
            >
              {RESOURCES.map((r) => (
                <Select.Option key={r} value={r}>
                  {t(`governance.resources.${r}`)}
                </Select.Option>
              ))}
            </Select>
          </div>
          <Button size="sm" variant="secondary" icon={ArrowsClockwiseIcon} onClick={() => logs.refetch()}>
            {t("common.refresh")}
          </Button>
        </div>
      }
      flush
    >
      <Async
        query={logs}
        empty={(rows) => rows.length === 0}
        emptyState={<EmptyState icon={<ClipboardTextIcon size={32} />} title={t("governance.auditEmpty")} />}
      >
        {(rows) => (
          <>
            <Table>
              <Table.Header>
                <Table.Row>
                  <Table.Head>{t("governance.time")}</Table.Head>
                  <Table.Head>{t("governance.actor")}</Table.Head>
                  {showAccount && <Table.Head>{t("admin.account")}</Table.Head>}
                  <Table.Head>{t("governance.action")}</Table.Head>
                  <Table.Head>{t("governance.resource")}</Table.Head>
                  <Table.Head>{t("governance.status")}</Table.Head>
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {rows.map((e) => (
                  <Table.Row key={e.id}>
                    <Table.Cell className="whitespace-nowrap text-kumo-subtle">
                      <Time value={e.created_on} />
                    </Table.Cell>
                    <Table.Cell>
                      <span className="flex flex-wrap items-center gap-1.5">
                        <span className="font-medium text-kumo-default">{e.actor_label ?? e.actor_id}</span>
                        <Badge variant={e.actor_type === "admin_token" ? "info" : "neutral"}>
                          {t(`governance.actors.${e.actor_type}`, { defaultValue: e.actor_type })}
                        </Badge>
                      </span>
                    </Table.Cell>
                    {showAccount && (
                      <Table.Cell>
                        {e.account_id ? <Mono className="text-xs text-kumo-subtle">{e.account_id.slice(0, 10)}</Mono> : "—"}
                      </Table.Cell>
                    )}
                    <Table.Cell>
                      <span className="flex items-center gap-1.5">
                        <Badge variant="neutral">{e.method}</Badge>
                        <Mono className="max-w-xs truncate text-xs text-kumo-subtle">{compactPath(e.path)}</Mono>
                      </span>
                    </Table.Cell>
                    <Table.Cell>
                      <Badge variant="neutral">{t(`governance.resources.${e.resource}`, { defaultValue: e.resource })}</Badge>
                    </Table.Cell>
                    <Table.Cell>
                      <Badge variant={statusVariant(e.status)}>{String(e.status)}</Badge>
                    </Table.Cell>
                  </Table.Row>
                ))}
              </Table.Body>
            </Table>
            {rows.length >= limit && limit < 200 && (
              <div className="flex justify-center border-t border-kumo-hairline p-3">
                <Button size="sm" variant="secondary" onClick={() => setLimit((n) => Math.min(200, n + 50))}>
                  {t("governance.loadMore")}
                </Button>
              </div>
            )}
          </>
        )}
      </Async>
    </Section>
  );
}
