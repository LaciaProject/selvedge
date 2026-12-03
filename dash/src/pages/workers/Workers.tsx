import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { Input } from "@cloudflare/kumo/components/input";
import { Link } from "@cloudflare/kumo/components/link";
import { Select } from "@cloudflare/kumo/components/select";
import { Table } from "@cloudflare/kumo/components/table";
import { CodeIcon, MagnifyingGlassIcon, PlusIcon } from "@phosphor-icons/react";
import { useQuery } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { FormDialog } from "../../components/dialogs";
import { Async, EmptyState, Mono, Page, Section, Time } from "../../components/ui";
import { useAccount, useAccountApi, useAccountQuery, useChange } from "../../lib/hooks";
import { authConfigQuery } from "../../lib/session";
import type { Script } from "../../lib/types";
import {
  buildWorkerUploadFormData,
  todayCompatDate,
  validWorkerName,
  WORKER_TEMPLATES,
  type WorkerTemplateId,
} from "../../lib/workerCode";

export function Workers() {
  const { t } = useTranslation();
  const account = useAccount();
  const config = useQuery(authConfigQuery).data;
  const scripts = useAccountQuery<Script[]>(["scripts"], "/workers/scripts");
  const subdomain = useAccountQuery<{ subdomain: string }>(["subdomain"], "/workers/subdomain");
  const [filter, setFilter] = useState("");
  const [creating, setCreating] = useState(false);

  const q = filter.trim().toLowerCase();
  const devSuffix = subdomain.data && config?.workers_dev_zone ? `${subdomain.data.subdomain}.${config.workers_dev_zone}` : undefined;

  return (
    <Page
      title={t("nav.workers")}
      description={t("workers.description")}
      actions={
        <Button icon={PlusIcon} onClick={() => setCreating(true)}>
          {t("workers.create")}
        </Button>
      }
    >
      {(scripts.data?.length ?? 0) > 0 && (
        <div className="flex max-w-sm items-center gap-2">
          <MagnifyingGlassIcon size={16} className="shrink-0 text-kumo-subtle" />
          <Input
            aria-label={t("workers.filter")}
            placeholder={t("workers.filter")}
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            className="w-full"
          />
        </div>
      )}
      <Section title={t("workers.list")} flush>
        <Async
          query={scripts}
          empty={(s) => s.length === 0}
          emptyState={
            <EmptyState
              icon={<CodeIcon size={32} />}
              title={t("workers.empty")}
              description={t("workers.emptyHelp")}
              action={
                <Button icon={PlusIcon} onClick={() => setCreating(true)}>
                  {t("workers.create")}
                </Button>
              }
            />
          }
        >
          {(list) => {
            const shown = [...list]
              .sort((a, b) => a.id.localeCompare(b.id))
              .filter((s) => !q || s.id.toLowerCase().includes(q));
            if (shown.length === 0) return <EmptyState title={t("common.noMatches")} />;
            return (
              <Table>
                <Table.Header>
                  <Table.Row>
                    <Table.Head>{t("common.name")}</Table.Head>
                    {devSuffix && <Table.Head>{t("workers.url")}</Table.Head>}
                    <Table.Head>{t("workers.handlers")}</Table.Head>
                    <Table.Head>{t("workers.lastDeployed")}</Table.Head>
                    <Table.Head>{t("common.created")}</Table.Head>
                  </Table.Row>
                </Table.Header>
                <Table.Body>
                  {shown.map((s) => (
                    <Table.Row key={s.id}>
                      <Table.Cell>
                        <Link href={`/accounts/${account}/workers/${encodeURIComponent(s.id)}`}>{s.id}</Link>
                      </Table.Cell>
                      {devSuffix && (
                        <Table.Cell>
                          <Mono className="text-xs text-kumo-subtle">{`${s.id}.${devSuffix}`}</Mono>
                        </Table.Cell>
                      )}
                      <Table.Cell>
                        <div className="flex flex-wrap gap-1">
                          {s.handlers.map((h) => (
                            <Badge key={h} variant="neutral">
                              {h}
                            </Badge>
                          ))}
                          {s.has_assets && <Badge variant="info">{t("workers.assets")}</Badge>}
                        </div>
                      </Table.Cell>
                      <Table.Cell>
                        <Time value={s.modified_on} />
                      </Table.Cell>
                      <Table.Cell>
                        <Time value={s.created_on} />
                      </Table.Cell>
                    </Table.Row>
                  ))}
                </Table.Body>
              </Table>
            );
          }}
        </Async>
      </Section>
      <CreateWorkerDialog open={creating} onOpenChange={setCreating} />
    </Page>
  );
}

function CreateWorkerDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (o: boolean) => void }) {
  const { t } = useTranslation();
  const { account, call } = useAccountApi();
  const navigate = useNavigate();
  const [name, setName] = useState("");
  const [template, setTemplate] = useState<WorkerTemplateId>("hello");
  const [code, setCode] = useState(WORKER_TEMPLATES.hello);

  const create = useChange(
    async () => {
      const script = name.trim();
      const form = buildWorkerUploadFormData({
        mainModule: "index.js",
        modules: [
          {
            name: "index.js",
            contentType: "application/javascript+module",
            text: code,
            blob: new Blob([code], { type: "application/javascript+module" }),
          },
        ],
        compatibilityDate: todayCompatDate(),
        keepAssets: false,
      });
      await call(`/workers/scripts/${encodeURIComponent(script)}`, { method: "PUT", body: form });
      await call(`/workers/scripts/${encodeURIComponent(script)}/subdomain`, { method: "POST", json: { enabled: true } });
      return script;
    },
    {
      done: (script) => t("workers.created", { name: script }),
      invalidate: [["scripts"], ["workers-tls"]],
      silentError: true,
    },
  );

  const templateItems: Record<WorkerTemplateId, string> = {
    hello: t("workers.templates.hello"),
    json: t("workers.templates.json"),
    proxy: t("workers.templates.proxy"),
  };

  return (
    <FormDialog
      open={open}
      onOpenChange={(o) => {
        onOpenChange(o);
        if (!o) {
          setName("");
          setTemplate("hello");
          setCode(WORKER_TEMPLATES.hello);
        }
      }}
      title={t("workers.create")}
      description={t("workers.createHelp")}
      submitLabel={t("workers.deployButton")}
      disabled={!validWorkerName(name.trim()) || !code.trim()}
      onSubmit={async () => {
        const script = await create.mutateAsync();
        navigate({ to: "/accounts/$account/workers/$script", params: { account, script }, search: { tab: "code" } });
      }}
    >
      <Input
        label={t("common.name")}
        placeholder="my-worker"
        value={name}
        onChange={(e) => setName(e.target.value)}
        autoComplete="off"
      />
      <Select
        label={t("workers.template")}
        value={template}
        onValueChange={(v) => {
          const next = String(v) as WorkerTemplateId;
          setTemplate(next);
          setCode(WORKER_TEMPLATES[next]);
        }}
        items={templateItems}
      >
        {(Object.keys(templateItems) as WorkerTemplateId[]).map((k) => (
          <Select.Option key={k} value={k}>
            {templateItems[k]}
          </Select.Option>
        ))}
      </Select>
      <div className="flex flex-col gap-1.5">
        <label className="text-sm font-medium">{t("workers.codeEditor")}</label>
        <textarea
          aria-label={t("workers.codeEditor")}
          value={code}
          onChange={(e) => setCode(e.target.value)}
          rows={10}
          spellCheck={false}
          className="w-full rounded-md border border-kumo-line bg-kumo-canvas p-3 font-mono text-sm leading-6 text-kumo-default focus:outline-2 focus:outline-kumo-brand"
        />
      </div>
    </FormDialog>
  );
}
