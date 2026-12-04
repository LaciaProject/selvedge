import { Badge } from "@cloudflare/kumo/components/badge";
import { Banner } from "@cloudflare/kumo/components/banner";
import { Button } from "@cloudflare/kumo/components/button";
import { ClipboardText } from "@cloudflare/kumo/components/clipboard-text";
import { Code } from "@cloudflare/kumo/components/code";
import { Grid } from "@cloudflare/kumo/components/grid";
import { Input } from "@cloudflare/kumo/components/input";
import { LayerCard } from "@cloudflare/kumo/components/layer-card";
import { Link } from "@cloudflare/kumo/components/link";
import { Table } from "@cloudflare/kumo/components/table";
import { Text } from "@cloudflare/kumo/components/text";
import {
  ArrowRightIcon,
  CodeIcon,
  CopyIcon,
  CubeIcon,
  DatabaseIcon,
  FlowArrowIcon,
  GlobeIcon,
  KeyIcon,
  PackageIcon,
  PencilSimpleIcon,
  PlusIcon,
  QueueIcon,
  ShapesIcon,
  WarningCircleIcon,
} from "@phosphor-icons/react";
import { useQuery } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { type ComponentType, useState } from "react";
import { useTranslation } from "react-i18next";

import { AnalyticsSection } from "../components/AnalyticsSection";
import { FormDialog } from "../components/dialogs";
import { WorkersTlsBadge } from "../components/TlsStatus";
import { EmptyState, Loading, Page, Section, Time } from "../components/ui";
import { accountPath, api } from "../lib/api";
import { useAccount, useAccountApi, useAccountQuery, useChange } from "../lib/hooks";
import { authConfigQuery, queryClient } from "../lib/session";
import { notifyDone } from "../lib/toast";
import type {
  Account,
  AccountQuotas,
  Bucket,
  ContainerApp,
  D1Database,
  DoNamespace,
  KvNamespace,
  Queue,
  Script,
  Workflow,
} from "../lib/types";

function Count({
  label,
  href,
  count,
  icon: Icon,
}: {
  label: string;
  href: string;
  count: number | undefined;
  icon: ComponentType<{ size?: number; className?: string }>;
}) {
  return (
    <Link href={href} variant="plain" className="group block no-underline">
      <LayerCard className="transition-colors group-hover:border-kumo-brand/50">
        <LayerCard.Primary className="flex flex-col gap-2.5">
          <div className="flex items-center justify-between gap-2">
            <span className="flex items-center gap-2 text-sm text-kumo-subtle transition-colors group-hover:text-kumo-default">
              <span className="inline-flex size-7 items-center justify-center rounded-md bg-kumo-tint text-kumo-subtle transition-colors group-hover:text-kumo-brand">
                <Icon size={16} />
              </span>
              <span className="truncate font-medium">{label}</span>
            </span>
            <ArrowRightIcon
              size={14}
              aria-hidden="true"
              className="shrink-0 text-kumo-subtle opacity-0 transition-all group-hover:translate-x-0.5 group-hover:opacity-100"
            />
          </div>
          <span className="text-2xl font-semibold tracking-tight tabular-nums text-kumo-default">
            {count ?? "—"}
          </span>
        </LayerCard.Primary>
      </LayerCard>
    </Link>
  );
}

export function Overview() {
  const { t } = useTranslation();
  const account = useAccount();
  const navigate = useNavigate();
  const base = `/accounts/${account}`;
  const config = useQuery(authConfigQuery).data;
  const info = useAccountQuery<Account>(["account"], "");
  const scripts = useAccountQuery<Script[]>(["scripts"], "/workers/scripts");
  const kv = useAccountQuery<KvNamespace[]>(["kv"], "/storage/kv/namespaces?per_page=100");
  const d1 = useAccountQuery<D1Database[]>(["d1"], "/d1/database");
  const r2 = useAccountQuery<{ buckets: Bucket[] }>(["r2"], "/r2/buckets");
  const queues = useAccountQuery<Queue[]>(["queues"], "/queues");
  const workflows = useAccountQuery<Workflow[]>(["workflows"], "/workflows");
  const dos = useAccountQuery<DoNamespace[]>(["do"], "/workers/durable_objects/namespaces");
  const containers = useQuery({
    queryKey: [account, "containers"],
    queryFn: () => api<ContainerApp[]>(accountPath(account, "/containers/applications")),
    retry: false,
  });
  const subdomain = useAccountQuery<{ subdomain: string }>(["subdomain"], "/workers/subdomain");
  const quotas = useAccountQuery<AccountQuotas>(["quotas"], "/selvedge/quotas");
  const [editingSubdomain, setEditingSubdomain] = useState(false);

  const recent = [...(scripts.data ?? [])].sort((a, b) => b.modified_on.localeCompare(a.modified_on)).slice(0, 5);
  const fullSubdomain =
    subdomain.data && config?.workers_dev_zone
      ? `${subdomain.data.subdomain}.${config.workers_dev_zone}`
      : subdomain.data?.subdomain;
  const quickStartCode = `export CLOUDFLARE_API_BASE_URL=<API URL>/client/v4\nexport CLOUDFLARE_API_TOKEN=<API TOKEN>\nexport CLOUDFLARE_ACCOUNT_ID=${account}\nwrangler deploy`;

  return (
    <Page
      title={info.data?.name ?? t("nav.overview")}
      description={t("overview.description")}
      actions={
        <>
          <Button icon={PlusIcon} onClick={() => navigate({ to: "/accounts/$account/workers", params: { account } })}>
            {t("workers.create")}
          </Button>
          <Button
            variant="secondary"
            icon={GlobeIcon}
            onClick={() => navigate({ to: "/accounts/$account/domains", params: { account }, search: { tab: undefined } })}
          >
            {t("nav.domains")}
          </Button>
          <Button
            variant="secondary"
            icon={KeyIcon}
            onClick={() => navigate({ to: "/accounts/$account/settings", params: { account }, search: { tab: "tokens" } })}
          >
            {t("settings.tabs.tokens")}
          </Button>
        </>
      }
    >
      {quotas.data?.suspended && (
        <Banner
          variant="error"
          icon={<WarningCircleIcon weight="fill" />}
          title={t("quotas.suspendedTitle")}
          description={
            quotas.data.suspended_reason
              ? `${t("quotas.suspendedBanner")} ${t("quotas.suspendedReason", { reason: quotas.data.suspended_reason })}`
              : t("quotas.suspendedBanner")
          }
        />
      )}

      <Grid variant="1-2-4up" gap="base">
        <Count label={t("nav.workers")} href={`${base}/workers`} count={scripts.data?.length} icon={CodeIcon} />
        <Count label={t("nav.durableObjects")} href={`${base}/durable-objects`} count={dos.data?.length} icon={ShapesIcon} />
        <Count label={t("nav.containers")} href={`${base}/containers`} count={containers.data?.length} icon={CubeIcon} />
        <Count label={t("nav.workflows")} href={`${base}/workflows`} count={workflows.data?.length} icon={FlowArrowIcon} />
        <Count label={t("nav.kv")} href={`${base}/kv`} count={kv.data?.length} icon={KeyIcon} />
        <Count label={t("nav.d1")} href={`${base}/d1`} count={d1.data?.length} icon={DatabaseIcon} />
        <Count label={t("nav.r2")} href={`${base}/r2`} count={r2.data?.buckets.length} icon={PackageIcon} />
        <Count label={t("nav.queues")} href={`${base}/queues`} count={queues.data?.length} icon={QueueIcon} />
      </Grid>

      <Grid variant="2up" gap="base">
        <Section
          title={t("overview.accountDetails")}
          actions={
            subdomain.data && (
              <Button size="sm" variant="secondary" icon={PencilSimpleIcon} onClick={() => setEditingSubdomain(true)}>
                {t("overview.editSubdomain")}
              </Button>
            )
          }
        >
          <div className="flex flex-col gap-3">
            <div className="flex flex-col gap-1">
              <Text variant="secondary" size="sm">
                {t("overview.accountId")}
              </Text>
              <ClipboardText text={account} size="base" />
            </div>
            {fullSubdomain && (
              <div className="flex flex-col gap-1.5">
                <Text variant="secondary" size="sm">
                  {t("overview.subdomain")}
                </Text>
                <ClipboardText text={fullSubdomain} size="base" />
                <WorkersTlsBadge />
              </div>
            )}
          </div>
        </Section>

        <Section
          title={t("overview.quickStart")}
          description={t("overview.quickStartHelp")}
          actions={
            <>
              <Button
                size="sm"
                variant="secondary"
                icon={CopyIcon}
                onClick={async () => {
                  await navigator.clipboard?.writeText(quickStartCode);
                  notifyDone(t("common.copied"));
                }}
              >
                {t("common.copy")}
              </Button>
              <Button
                size="sm"
                variant="secondary"
                onClick={() => navigate({ to: "/accounts/$account/settings", params: { account }, search: { tab: "tokens" } })}
              >
                {t("settings.createToken")}
              </Button>
            </>
          }
        >
          <Code lang="bash" code={quickStartCode} />
        </Section>
      </Grid>

      <AnalyticsSection />

      {quotas.data && <QuotasSummary data={quotas.data} />}

      <Section title={t("overview.recentDeployments")} flush>
        {scripts.isPending ? (
          <Loading />
        ) : recent.length === 0 ? (
          <EmptyState
            icon={<CodeIcon size={32} />}
            title={t("workers.empty")}
            description={t("workers.emptyHelp")}
            action={
              <Button icon={PlusIcon} onClick={() => navigate({ to: "/accounts/$account/workers", params: { account } })}>
                {t("workers.create")}
              </Button>
            }
          />
        ) : (
          <Table>
            <Table.Header>
              <Table.Row>
                <Table.Head>{t("common.name")}</Table.Head>
                <Table.Head>{t("workers.lastDeployed")}</Table.Head>
              </Table.Row>
            </Table.Header>
            <Table.Body>
              {recent.map((s) => (
                <Table.Row key={s.id}>
                  <Table.Cell>
                    <Link href={`${base}/workers/${encodeURIComponent(s.id)}`}>{s.id}</Link>
                  </Table.Cell>
                  <Table.Cell className="text-kumo-subtle">
                    <Time value={s.modified_on} />
                  </Table.Cell>
                </Table.Row>
              ))}
            </Table.Body>
          </Table>
        )}
      </Section>

      {editingSubdomain && subdomain.data && (
        <EditSubdomainDialog current={subdomain.data.subdomain} onClose={() => setEditingSubdomain(false)} />
      )}
    </Page>
  );
}

function QuotasSummary({ data }: { data: AccountQuotas }) {
  const { t } = useTranslation();
  const rows: { key: string; label: string; used: number; limit: number | null }[] = [
    { key: "scripts", label: t("quotas.fields.scripts"), used: data.usage.scripts, limit: data.effective.max_scripts },
    { key: "kv", label: t("quotas.fields.kv"), used: data.usage.kv_namespaces, limit: data.effective.max_kv_namespaces },
    { key: "d1", label: t("quotas.fields.d1"), used: data.usage.d1_databases, limit: data.effective.max_d1_databases },
    { key: "r2", label: t("quotas.fields.r2"), used: data.usage.r2_buckets, limit: data.effective.max_r2_buckets },
    { key: "queues", label: t("quotas.fields.queues"), used: data.usage.queues, limit: data.effective.max_queues },
    { key: "access", label: t("quotas.fields.access"), used: data.usage.access_apps, limit: data.effective.max_access_apps },
  ];
  return (
    <Section
      title={t("quotas.title")}
      description={t("quotas.description")}
      actions={
        <Badge variant={data.effective.requests_per_minute ? "info" : "neutral"}>
          {data.effective.requests_per_minute
            ? `${t("quotas.gatewayRateLimit")}: ${t("quotas.rpm", { count: data.effective.requests_per_minute })}`
            : `${t("quotas.gatewayRateLimit")}: ${t("quotas.unlimited")}`}
        </Badge>
      }
    >
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-3">
        {rows.map((r) => {
          const ratio = r.limit ? Math.min(100, Math.round((r.used / r.limit) * 100)) : 0;
          const barClass =
            r.limit && r.used >= r.limit
              ? "bg-kumo-danger"
              : r.limit && ratio >= 80
                ? "bg-kumo-warning"
                : "bg-kumo-brand";
          return (
            <div key={r.key} className="flex flex-col gap-1.5 rounded-lg border border-kumo-hairline bg-kumo-elevated p-3">
              <div className="flex items-center justify-between gap-2 text-sm">
                <span className="font-medium text-kumo-default">{r.label}</span>
                <span className="tabular-nums text-kumo-subtle">
                  {r.limit ? t("quotas.usedOf", { used: r.used, limit: r.limit }) : t("quotas.usedOf", { used: r.used, limit: t("quotas.unlimited") })}
                </span>
              </div>
              <div className="h-1.5 w-full overflow-hidden rounded-full bg-kumo-tint">
                <div className={`h-full rounded-full transition-all ${barClass}`} style={{ width: `${r.limit ? ratio : 0}%` }} />
              </div>
            </div>
          );
        })}
      </div>
    </Section>
  );
}

function EditSubdomainDialog({ current, onClose }: { current: string; onClose: () => void }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [value, setValue] = useState(current);
  const save = useChange(() => call("/workers/subdomain", { method: "PUT", json: { subdomain: value.trim().toLowerCase() } }), {
    done: t("settings.subdomainSaved"),
    invalidate: [["subdomain"], ["workers-tls"]],
    silentError: true,
  });
  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={t("overview.editSubdomain")}
      description={t("settings.subdomainHelp")}
      submitLabel={t("common.save")}
      disabled={!/^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(value.trim().toLowerCase())}
      onSubmit={async () => {
        await save.mutateAsync();
        await queryClient.invalidateQueries({ queryKey: ["me"] });
      }}
    >
      <Input label={t("overview.subdomain")} value={value} onChange={(e) => setValue(e.target.value)} autoComplete="off" />
    </FormDialog>
  );
}
