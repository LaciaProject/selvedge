import { Badge } from "@cloudflare/kumo/components/badge";
import { Banner } from "@cloudflare/kumo/components/banner";
import { Button } from "@cloudflare/kumo/components/button";
import { ArrowCounterClockwiseIcon, CloudArrowUpIcon, FileCodeIcon, InfoIcon } from "@phosphor-icons/react";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { Async, EmptyState, Mono, Section } from "../../components/ui";
import { accountPath, apiRaw } from "../../lib/api";
import { useAccountApi, useAccountQuery, useChange } from "../../lib/hooks";
import type { ScriptSettings, Version } from "../../lib/types";
import {
  buildWorkerUploadFormData,
  parseMultipartModules,
  todayCompatDate,
  type WorkerModule,
} from "../../lib/workerCode";

export function Code({ script }: { script: string }) {
  const { t } = useTranslation();
  const { account, call } = useAccountApi();
  const path = `/workers/scripts/${encodeURIComponent(script)}`;
  const settings = useAccountQuery<ScriptSettings>(["settings", script], `${path}/settings`);
  const versions = useAccountQuery<{ items: Version[] }>(["versions", script], `${path}/versions`);
  const content = useQuery({
    queryKey: [account, "content", script],
    queryFn: async () => parseMultipartModules(await apiRaw(accountPath(account, `${path}/content`))),
  });

  const [selected, setSelected] = useState<string>("");
  const [drafts, setDrafts] = useState<Record<string, string>>({});

  const data = content.data;
  const activeName = selected || data?.mainModule || data?.modules[0]?.name || "";
  const activeMod: WorkerModule | undefined = data?.modules.find((m) => m.name === activeName);
  const currentText = activeMod?.text !== undefined ? (drafts[activeMod.name] ?? activeMod.text) : undefined;
  const dirty =
    data?.modules.some((m) => m.text !== undefined && drafts[m.name] !== undefined && drafts[m.name] !== m.text) ??
    false;

  const latest = versions.data?.items[0];
  const deploy = useChange(
    async () => {
      if (!data) return;
      const updated = data.modules.map((m) =>
        m.text !== undefined && drafts[m.name] !== undefined ? { ...m, text: drafts[m.name] } : m,
      );
      const inheritBindings = (settings.data?.bindings ?? []).map((b) => b.name);
      const form = buildWorkerUploadFormData({
        mainModule: data.mainModule,
        modules: updated,
        compatibilityDate: latest?.resources.script_runtime.compatibility_date ?? todayCompatDate(),
        compatibilityFlags: latest?.resources.script_runtime.compatibility_flags ?? [],
        inheritBindings,
        keepAssets: true,
      });
      await call(path, { method: "PUT", body: form });
    },
    {
      done: t("workers.codeDeployed"),
      invalidate: [
        ["content", script],
        ["versions", script],
        ["deployments", script],
        ["settings", script],
        ["scripts"],
      ],
    },
  );

  const onSave = () => {
    if (!dirty || deploy.isPending) return;
    deploy.mutate(undefined, { onSuccess: () => setDrafts({}) });
  };

  return (
    <Section
      title={t("workers.codeTitle")}
      description={t("workers.codeHelp")}
      actions={
        <div className="flex items-center gap-2">
          {dirty && <Badge variant="warning">{t("workers.unsaved")}</Badge>}
          <Button
            size="sm"
            variant="secondary"
            icon={ArrowCounterClockwiseIcon}
            disabled={!dirty || deploy.isPending}
            onClick={() => setDrafts({})}
          >
            {t("workers.reset")}
          </Button>
          <Button
            size="sm"
            variant="primary"
            icon={CloudArrowUpIcon}
            loading={deploy.isPending}
            disabled={!dirty || !data}
            onClick={onSave}
          >
            {t("workers.saveAndDeploy")}
          </Button>
        </div>
      }
    >
      <Async
        query={content}
        empty={(c) => c.modules.length === 0}
        emptyState={<EmptyState icon={<FileCodeIcon size={32} />} title={t("workers.noModules")} />}
      >
        {(loaded) => (
          <div className="flex flex-col gap-4">
            <div className="flex flex-wrap items-center gap-2">
              {loaded.modules.map((m) => {
                const isMain = m.name === loaded.mainModule;
                const isModDirty = m.text !== undefined && drafts[m.name] !== undefined && drafts[m.name] !== m.text;
                return (
                  <Button
                    key={m.name}
                    size="sm"
                    variant={m.name === activeName ? "primary" : "secondary"}
                    onClick={() => setSelected(m.name)}
                  >
                    <Mono>{m.name}</Mono>
                    {isMain && <Badge variant="info">{t("workers.entrypoint")}</Badge>}
                    {isModDirty && <Badge variant="warning">{t("workers.modified")}</Badge>}
                  </Button>
                );
              })}
            </div>

            {activeMod && currentText !== undefined ? (
              <div className="flex flex-col gap-2">
                <div className="flex items-center justify-between text-xs text-kumo-subtle">
                  <Mono>{activeMod.contentType}</Mono>
                  <span>{t("workers.lineCount", { count: currentText.split("\n").length })}</span>
                </div>
                <textarea
                  aria-label={t("workers.codeEditor")}
                  value={currentText}
                  spellCheck={false}
                  autoCapitalize="off"
                  autoCorrect="off"
                  rows={20}
                  onChange={(e) => setDrafts((d) => ({ ...d, [activeMod.name]: e.target.value }))}
                  onKeyDown={(e) => {
                    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "s") {
                      e.preventDefault();
                      onSave();
                      return;
                    }
                    if (e.key === "Tab") {
                      e.preventDefault();
                      const el = e.currentTarget;
                      const start = el.selectionStart;
                      const end = el.selectionEnd;
                      const next = `${currentText.slice(0, start)}  ${currentText.slice(end)}`;
                      setDrafts((d) => ({ ...d, [activeMod.name]: next }));
                      requestAnimationFrame(() => {
                        el.selectionStart = el.selectionEnd = start + 2;
                      });
                    }
                  }}
                  className="w-full rounded-md border border-kumo-line bg-kumo-canvas p-3 font-mono text-sm leading-6 text-kumo-default focus:outline-2 focus:outline-kumo-brand"
                />
              </div>
            ) : (
              <Banner
                variant="default"
                icon={<InfoIcon weight="fill" />}
                description={t("workers.binaryModule", { type: activeMod?.contentType ?? "application/octet-stream" })}
              />
            )}
          </div>
        )}
      </Async>
    </Section>
  );
}
