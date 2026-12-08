import { Badge } from "@cloudflare/kumo/components/badge";
import { Banner } from "@cloudflare/kumo/components/banner";
import { Button } from "@cloudflare/kumo/components/button";
import { Input, InputArea } from "@cloudflare/kumo/components/input";
import { Select } from "@cloudflare/kumo/components/select";
import {
  ArrowCounterClockwiseIcon,
  CloudArrowUpIcon,
  FileCodeIcon,
  InfoIcon,
  PaperPlaneTiltIcon,
  PlayIcon,
  PlusIcon,
  TrashIcon,
} from "@phosphor-icons/react";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { FormDialog } from "../../components/dialogs";
import { Async, EmptyState, Mono, Section } from "../../components/ui";
import { accountPath, apiRaw } from "../../lib/api";
import { useAccountApi, useAccountQuery, useChange } from "../../lib/hooks";
import { authConfigQuery } from "../../lib/session";
import type { Domain, ScriptSettings, Version } from "../../lib/types";
import {
  buildWorkerUploadFormData,
  parseMultipartModules,
  todayCompatDate,
  type WorkerModule,
} from "../../lib/workerCode";

function inferContentType(name: string): string {
  const lower = name.toLowerCase();
  if (lower.endsWith(".json")) return "application/json";
  if (lower.endsWith(".txt") || lower.endsWith(".html") || lower.endsWith(".css")) return "text/plain";
  return "application/javascript+module";
}

export function Code({ script }: { script: string }) {
  const { t } = useTranslation();
  const { account, call } = useAccountApi();
  const path = `/workers/scripts/${encodeURIComponent(script)}`;
  const config = useQuery(authConfigQuery).data;
  const subdomain = useAccountQuery<{ subdomain: string }>(["subdomain"], "/workers/subdomain");
  const domains = useAccountQuery<Domain[]>(["domains"], "/workers/domains");
  const settings = useAccountQuery<ScriptSettings>(["settings", script], `${path}/settings`);
  const versions = useAccountQuery<{ items: Version[] }>(["versions", script], `${path}/versions`);
  const content = useQuery({
    queryKey: [account, "content", script],
    queryFn: async () => parseMultipartModules(await apiRaw(accountPath(account, `${path}/content`))),
  });

  const [selected, setSelected] = useState<string>("");
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [addedModules, setAddedModules] = useState<WorkerModule[]>([]);
  const [deletedModules, setDeletedModules] = useState<Set<string>>(new Set());
  const [creatingFile, setCreatingFile] = useState(false);
  const [newFileName, setNewFileName] = useState("");
  const [showTester, setShowTester] = useState(false);

  const data = content.data;
  const effectiveModules: WorkerModule[] = data
    ? [...data.modules.filter((m) => !deletedModules.has(m.name)), ...addedModules]
    : [];

  const activeName =
    effectiveModules.some((m) => m.name === selected)
      ? selected
      : data?.mainModule || effectiveModules[0]?.name || "";
  const activeMod: WorkerModule | undefined = effectiveModules.find((m) => m.name === activeName);
  const currentText = activeMod?.text !== undefined ? (drafts[activeMod.name] ?? activeMod.text) : undefined;
  const dirty =
    addedModules.length > 0 ||
    deletedModules.size > 0 ||
    (data?.modules.some((m) => m.text !== undefined && drafts[m.name] !== undefined && drafts[m.name] !== m.text) ?? false);

  const latest = versions.data?.items[0];
  const deploy = useChange(
    async () => {
      if (!data) return;
      const updated = effectiveModules.map((m) => {
        if (m.text !== undefined && drafts[m.name] !== undefined) {
          return { ...m, text: drafts[m.name], blob: new Blob([drafts[m.name]], { type: m.contentType }) };
        }
        return m;
      });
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

  const resetAll = () => {
    setDrafts({});
    setAddedModules([]);
    setDeletedModules(new Set());
  };

  const onSave = () => {
    if (!dirty || deploy.isPending) return;
    deploy.mutate(undefined, { onSuccess: resetAll });
  };

  const defaultUrl = (() => {
    const custom = (domains.data ?? []).find((d) => d.service === script);
    if (custom) return `https://${custom.hostname}/`;
    if (subdomain.data && config?.workers_dev_zone) {
      return `https://${script}.${subdomain.data.subdomain}.${config.workers_dev_zone}/`;
    }
    return "";
  })();

  return (
    <div className={showTester ? "grid grid-cols-1 items-start gap-4 xl:grid-cols-[minmax(0,1fr)_400px]" : "flex flex-col gap-4"}>
      <Section
        title={t("workers.codeTitle")}
        description={t("workers.codeHelp")}
        actions={
          <div className="flex flex-wrap items-center gap-2">
            {dirty && <Badge variant="warning">{t("workers.unsaved")}</Badge>}
            <Button
              size="sm"
              variant={showTester ? "primary" : "secondary"}
              icon={PlayIcon}
              onClick={() => setShowTester((s) => !s)}
            >
              {t("workers.httpTester")}
            </Button>
            <Button
              size="sm"
              variant="secondary"
              icon={ArrowCounterClockwiseIcon}
              disabled={!dirty || deploy.isPending}
              onClick={resetAll}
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
                {effectiveModules.map((m) => {
                  const isMain = m.name === loaded.mainModule;
                  const isAdded = addedModules.some((a) => a.name === m.name);
                  const isModDirty = isAdded || (m.text !== undefined && drafts[m.name] !== undefined && drafts[m.name] !== m.text);
                  return (
                    <div key={m.name} className="inline-flex items-center gap-0.5">
                      <Button
                        size="sm"
                        variant={m.name === activeName ? "primary" : "secondary"}
                        onClick={() => setSelected(m.name)}
                      >
                        <Mono>{m.name}</Mono>
                        {isMain && <Badge variant="info">{t("workers.entrypoint")}</Badge>}
                        {isModDirty && <Badge variant="warning">{t("workers.modified")}</Badge>}
                      </Button>
                      {!isMain && (
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          aria-label={t("workers.deleteModule", { name: m.name })}
                          onClick={() => {
                            if (isAdded) {
                              setAddedModules((prev) => prev.filter((x) => x.name !== m.name));
                            } else {
                              setDeletedModules((prev) => new Set(prev).add(m.name));
                            }
                          }}
                        >
                          <TrashIcon size={14} />
                        </Button>
                      )}
                    </div>
                  );
                })}
                <Button size="sm" variant="ghost" icon={PlusIcon} onClick={() => setCreatingFile(true)}>
                  {t("workers.newModule")}
                </Button>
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

      {showTester && <HttpTesterPanel defaultUrl={defaultUrl} />}

      <FormDialog
        open={creatingFile}
        onOpenChange={(o) => {
          setCreatingFile(o);
          if (!o) setNewFileName("");
        }}
        title={t("workers.newModule")}
        description={t("workers.newModuleHelp")}
        submitLabel={t("common.add")}
        disabled={
          !/^[a-zA-Z0-9._/-]+$/.test(newFileName.trim()) ||
          newFileName.includes("..") ||
          effectiveModules.some((m) => m.name === newFileName.trim())
        }
        onSubmit={async () => {
          const clean = newFileName.trim().replace(/^\/+/, "");
          const ct = inferContentType(clean);
          const initialText = clean.endsWith(".json") ? "{}\n" : "export function helper() {\n  return \"ok\";\n}\n";
          setAddedModules((prev) => [
            ...prev,
            { name: clean, contentType: ct, text: initialText, blob: new Blob([initialText], { type: ct }) },
          ]);
          setSelected(clean);
        }}
      >
        <Input
          label={t("workers.moduleName")}
          placeholder="utils.js"
          value={newFileName}
          onChange={(e) => setNewFileName(e.target.value)}
          autoComplete="off"
        />
      </FormDialog>
    </div>
  );
}

const HTTP_METHODS = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD"] as const;

type TestResponse = {
  status: number;
  statusText: string;
  durationMs: number;
  headers: [string, string][];
  body: string;
};

function HttpTesterPanel({ defaultUrl }: { defaultUrl: string }) {
  const { t } = useTranslation();
  const [method, setMethod] = useState("GET");
  const [url, setUrl] = useState(defaultUrl);
  const [headersJson, setHeadersJson] = useState("{}");
  const [body, setBody] = useState("");
  const [sending, setSending] = useState(false);
  const [resp, setResp] = useState<TestResponse>();
  const [err, setErr] = useState<string>();

  const targetUrl = url || defaultUrl;
  let parsedHeaders: Record<string, string> | undefined;
  let headersValid = true;
  try {
    const p = headersJson.trim() ? JSON.parse(headersJson) : {};
    if (p && typeof p === "object" && !Array.isArray(p)) {
      parsedHeaders = p as Record<string, string>;
    } else {
      headersValid = false;
    }
  } catch {
    headersValid = false;
  }

  const send = async () => {
    if (!targetUrl.trim()) return;
    setSending(true);
    setErr(undefined);
    const t0 = performance.now();
    try {
      const init: RequestInit = {
        method,
        headers: parsedHeaders,
      };
      if (method !== "GET" && method !== "HEAD" && body) {
        init.body = body;
      }
      const res = await fetch(targetUrl.trim(), init);
      const raw = await res.text();
      let pretty = raw;
      if ((res.headers.get("content-type") ?? "").includes("json")) {
        try {
          pretty = JSON.stringify(JSON.parse(raw), null, 2);
        } catch {
          // Keep raw response.
        }
      }
      setResp({
        status: res.status,
        statusText: res.statusText,
        durationMs: Math.round(performance.now() - t0),
        headers: Array.from(res.headers.entries()),
        body: pretty,
      });
    } catch (e) {
      setResp(undefined);
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setSending(false);
    }
  };

  return (
    <Section title={t("workers.httpTester")} description={t("workers.httpTesterHelp")}>
      <form
        className="flex flex-col gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          send();
        }}
      >
        <div className="flex gap-2">
          <Select
            aria-label={t("logs.method")}
            value={method}
            onValueChange={(v) => setMethod(String(v))}
            items={Object.fromEntries(HTTP_METHODS.map((m) => [m, m]))}
          >
            {HTTP_METHODS.map((m) => (
              <Select.Option key={m} value={m}>
                {m}
              </Select.Option>
            ))}
          </Select>
          <Input
            aria-label="URL"
            placeholder="https://worker.example.com/"
            value={url}
            onChange={(e) => setUrl(e.target.value)}
            className="flex-1 font-mono text-xs"
          />
        </div>
        <InputArea
          label={t("workers.testerHeaders")}
          value={headersJson}
          onValueChange={setHeadersJson}
          rows={2}
          spellCheck={false}
          className="font-mono text-xs"
          error={headersValid ? undefined : t("queues.invalidJson")}
        />
        {method !== "GET" && method !== "HEAD" && (
          <InputArea
            label={t("workers.testerBody")}
            value={body}
            onValueChange={setBody}
            rows={4}
            spellCheck={false}
            className="font-mono text-xs"
          />
        )}
        <Button
          type="submit"
          size="sm"
          variant="primary"
          icon={PaperPlaneTiltIcon}
          loading={sending}
          disabled={!targetUrl.trim() || !headersValid}
        >
          {t("workers.sendRequest")}
        </Button>

        {err && (
          <Banner
            variant="error"
            description={`${err} (${t("workers.testerCorsHint")})`}
          />
        )}

        {resp && (
          <div className="flex flex-col gap-2 rounded-lg border border-kumo-line bg-kumo-canvas p-3">
            <div className="flex items-center justify-between gap-2">
              <Badge variant={resp.status >= 400 ? "error" : "success"}>
                {resp.status} {resp.statusText}
              </Badge>
              <span className="font-mono text-xs text-kumo-subtle">{t("common.ms", { count: resp.durationMs })}</span>
            </div>
            <pre className="max-h-64 overflow-auto rounded bg-kumo-base p-2 font-mono text-xs">
              {resp.body || "(empty body)"}
            </pre>
          </div>
        )}
      </form>
    </Section>
  );
}
