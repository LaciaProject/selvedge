import { Button } from "@cloudflare/kumo/components/button";
import { Link } from "@cloudflare/kumo/components/link";
import { ArrowSquareOutIcon, CodeIcon, TerminalWindowIcon, TrashIcon } from "@phosphor-icons/react";
import { useQuery } from "@tanstack/react-query";
import { useNavigate, useParams, useSearch } from "@tanstack/react-router";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { AnalyticsSection } from "../../components/AnalyticsSection";
import { Crumbs } from "../../components/Crumbs";
import { ConfirmDelete } from "../../components/dialogs";
import { UrlTabs } from "../../components/TabbedPage";
import { WorkersTlsBadge } from "../../components/TlsStatus";
import { CopyChip, Page } from "../../components/ui";
import { useAccountApi, useAccountQuery, useChange } from "../../lib/hooks";
import { authConfigQuery } from "../../lib/session";
import { Code } from "./Code";
import { Deployments } from "./Deployments";
import { Logs } from "./Logs";
import { Settings } from "./Settings";
import { Triggers } from "./Triggers";

export function Worker() {
  const { t } = useTranslation();
  const { script } = useParams({ strict: false }) as { script: string };
  const search = useSearch({ strict: false }) as { tab?: string };
  const { account, call } = useAccountApi();
  const navigate = useNavigate();
  const config = useQuery(authConfigQuery).data;
  const subdomain = useAccountQuery<{ subdomain: string }>(["subdomain"], "/workers/subdomain");
  const devState = useAccountQuery<{ enabled: boolean }>(
    ["workers-dev", script],
    `/workers/scripts/${encodeURIComponent(script)}/subdomain`,
  );
  const [deleting, setDeleting] = useState(false);
  const remove = useChange(() => call(`/workers/scripts/${encodeURIComponent(script)}`, { method: "DELETE" }), {
    done: t("workers.deleted", { name: script }),
    invalidate: [["scripts"]],
    silentError: true,
  });

  const devUrl =
    devState.data?.enabled && subdomain.data && config?.workers_dev_zone
      ? `https://${script}.${subdomain.data.subdomain}.${config.workers_dev_zone}`
      : undefined;

  return (
    <Page
      crumbs={<Crumbs items={[{ label: t("nav.workers"), href: `/accounts/${account}/workers` }]} current={script} />}
      title={script}
      meta={devUrl ? <WorkersTlsBadge compact /> : undefined}
      description={
        devUrl ? (
          <span className="inline-flex flex-wrap items-center gap-2 pt-0.5">
            <CopyChip value={devUrl} />
            <Link
              href={devUrl}
              target="_blank"
              rel="noreferrer"
              className="inline-flex items-center gap-1 text-xs font-medium"
            >
              <span>{t("workers.visit")}</span>
              <ArrowSquareOutIcon size={13} aria-hidden="true" />
            </Link>
          </span>
        ) : undefined
      }
      actions={
        <>
          <Button
            variant="secondary"
            icon={CodeIcon}
            onClick={() =>
              navigate({ to: "/accounts/$account/workers/$script", params: { account, script }, search: { tab: "code" } })
            }
          >
            {t("workers.editCode")}
          </Button>
          <Button
            variant="secondary"
            icon={TerminalWindowIcon}
            onClick={() =>
              navigate({ to: "/accounts/$account/workers/$script", params: { account, script }, search: { tab: "logs" } })
            }
          >
            {t("workers.tabs.logs")}
          </Button>
          <Button variant="secondary-destructive" icon={TrashIcon} onClick={() => setDeleting(true)}>
            {t("common.delete")}
          </Button>
        </>
      }
    >
      <UrlTabs
        current={search.tab}
        tabs={[
          { value: "deployments", label: t("workers.tabs.deployments"), render: () => <Deployments script={script} /> },
          { value: "code", label: t("workers.tabs.code"), render: () => <Code key={script} script={script} /> },
          { value: "settings", label: t("workers.tabs.settings"), render: () => <Settings script={script} /> },
          { value: "triggers", label: t("workers.tabs.triggers"), render: () => <Triggers script={script} /> },
          { value: "analytics", label: t("workers.tabs.analytics"), render: () => <AnalyticsSection script={script} /> },
          { value: "logs", label: t("workers.tabs.logs"), render: () => <Logs script={script} /> },
        ]}
      />
      <ConfirmDelete
        open={deleting}
        onOpenChange={setDeleting}
        kind={t("kinds.worker")}
        name={script}
        onConfirm={async () => {
          await remove.mutateAsync();
          navigate({ to: "/accounts/$account/workers", params: { account } });
        }}
      />
    </Page>
  );
}
