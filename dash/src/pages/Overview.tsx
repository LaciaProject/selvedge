import { Button } from "@cloudflare/kumo/components/button";
import { ClipboardText } from "@cloudflare/kumo/components/clipboard-text";
import { Code } from "@cloudflare/kumo/components/code";
import { Grid } from "@cloudflare/kumo/components/grid";
import { Input } from "@cloudflare/kumo/components/input";
import { LayerCard } from "@cloudflare/kumo/components/layer-card";
import { Link } from "@cloudflare/kumo/components/link";
import { Table } from "@cloudflare/kumo/components/table";
import { Text } from "@cloudflare/kumo/components/text";
import { CodeIcon, GlobeIcon, KeyIcon, PencilSimpleIcon, PlusIcon } from "@phosphor-icons/react";
import { useQuery } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { FormDialog } from "../components/dialogs";
import { WorkersTlsBadge } from "../components/TlsStatus";
import { EmptyState, Loading, Page, Section, Time } from "../components/ui";
import { accountPath, api } from "../lib/api";
import { useAccount, useAccountApi, useAccountQuery, useChange } from "../lib/hooks";
import { authConfigQuery, queryClient } from "../lib/session";
import type {
  Account,
  Bucket,
  ContainerApp,
  D1Database,
  DoNamespace,
  KvNamespace,
  Queue,
  Script,
  Workflow,
} from "../lib/types";

function Count({ label, href, count }: { label: string; href: string; count: number | undefined }) {
  return (
    <LayerCard>
      <LayerCard.Primary className="flex flex-col gap-1">
        <Link href={href} variant="plain" className="text-kumo-subtle">
          {label}
        </Link>
        <span className="text-2xl font-semibold">{count ?? "—"}</span>
      </LayerCard.Primary>
    </LayerCard>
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
  const [editingSubdomain, setEditingSubdomain] = useState(false);

  const recent = [...(scripts.data ?? [])].sort((a, b) => b.modified_on.localeCompare(a.modified_on)).slice(0, 5);
  const fullSubdomain =
    subdomain.data && config?.workers_dev_zone
      ? `${subdomain.data.subdomain}.${config.workers_dev_zone}`
      : subdomain.data?.subdomain;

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
      <Grid variant="1-2-4up" gap="base">
        <Count label={t("nav.workers")} href={`${base}/workers`} count={scripts.data?.length} />
        <Count label={t("nav.durableObjects")} href={`${base}/durable-objects`} count={dos.data?.length} />
        <Count label={t("nav.containers")} href={`${base}/containers`} count={containers.data?.length} />
        <Count label={t("nav.workflows")} href={`${base}/workflows`} count={workflows.data?.length} />
        <Count label={t("nav.kv")} href={`${base}/kv`} count={kv.data?.length} />
        <Count label={t("nav.d1")} href={`${base}/d1`} count={d1.data?.length} />
        <Count label={t("nav.r2")} href={`${base}/r2`} count={r2.data?.buckets.length} />
        <Count label={t("nav.queues")} href={`${base}/queues`} count={queues.data?.length} />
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
              <div className="flex flex-col gap-1">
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
            <Button
              size="sm"
              variant="secondary"
              onClick={() => navigate({ to: "/accounts/$account/settings", params: { account }, search: { tab: "tokens" } })}
            >
              {t("settings.createToken")}
            </Button>
          }
        >
          <Code
            lang="bash"
            code={`export CLOUDFLARE_API_BASE_URL=<API URL>/client/v4\nexport CLOUDFLARE_API_TOKEN=<API TOKEN>\nexport CLOUDFLARE_ACCOUNT_ID=${account}\nwrangler deploy`}
          />
        </Section>
      </Grid>

      <Section title={t("overview.recentDeployments")} flush>
        {scripts.isPending ? (
          <Loading />
        ) : recent.length === 0 ? (
          <EmptyState icon={<CodeIcon size={32} />} title={t("workers.empty")} description={t("workers.emptyHelp")} />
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
                  <Table.Cell>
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
