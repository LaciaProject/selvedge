import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { Input, InputArea } from "@cloudflare/kumo/components/input";
import { Link } from "@cloudflare/kumo/components/link";
import { Select } from "@cloudflare/kumo/components/select";
import { Switch } from "@cloudflare/kumo/components/switch";
import { Table } from "@cloudflare/kumo/components/table";
import { PencilSimpleIcon, PlusIcon, TrashIcon } from "@phosphor-icons/react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { ConfirmDelete, FormDialog } from "../../components/dialogs";
import { Async, EmptyState, Facts, Mono, Section } from "../../components/ui";
import { useAccount, useAccountApi, useAccountQuery, useChange } from "../../lib/hooks";
import type {
  Binding,
  Bucket,
  D1Database,
  KvNamespace,
  ObservabilityConfig,
  ObservabilityDestination,
  Queue,
  Script,
  ScriptSettings,
  Version,
} from "../../lib/types";

const EDITABLE_KINDS = ["plain_text", "json", "kv_namespace", "d1", "r2_bucket", "queue", "service"] as const;
type NewBindingKind = (typeof EDITABLE_KINDS)[number];

function isEditableBinding(b: Binding): boolean {
  return (EDITABLE_KINDS as readonly string[]).includes(b.type);
}

/** What a binding points at, linked where the dashboard has a page for it. */
function BindingTarget({ b }: { b: Binding }) {
  const { t } = useTranslation();
  const account = useAccount();
  const base = `/accounts/${account}`;
  const s = (k: string) => (typeof b[k] === "string" ? (b[k] as string) : undefined);
  switch (b.type) {
    case "plain_text":
      return <Mono>{s("text")}</Mono>;
    case "json":
      return <Mono>{JSON.stringify(b.json)}</Mono>;
    case "secret_text":
      return <span className="text-kumo-subtle">{t("workers.secretHidden")}</span>;
    case "kv_namespace":
      return <Link href={`${base}/kv/${s("namespace_id")}`}>{s("namespace_id")}</Link>;
    case "d1":
      return <Link href={`${base}/d1/${s("id") ?? s("database_id")}`}>{s("id") ?? s("database_id")}</Link>;
    case "r2_bucket":
      return <Link href={`${base}/r2/${encodeURIComponent(s("bucket_name") ?? "")}`}>{s("bucket_name")}</Link>;
    case "queue":
      return <Link href={`${base}/queues`}>{s("queue_name")}</Link>;
    case "durable_object_namespace":
      return (
        <span>
          {s("class_name")}
          {s("script_name") && <span className="text-kumo-subtle"> ({s("script_name")})</span>}
        </span>
      );
    case "service":
      return <Link href={`${base}/workers/${encodeURIComponent(s("service") ?? "")}`}>{s("service")}</Link>;
    case "workflow":
      return <Link href={`${base}/workflows/${encodeURIComponent(s("workflow_name") ?? "")}`}>{s("workflow_name")}</Link>;
    case "worker_loader":
      return <Mono className="text-kumo-subtle">{s("id") ?? "—"}</Mono>;
    default: {
      const rest = Object.fromEntries(Object.entries(b).filter(([k]) => k !== "name" && k !== "type"));
      return <Mono className="text-kumo-subtle">{Object.keys(rest).length ? JSON.stringify(rest) : ""}</Mono>;
    }
  }
}

export function Settings({ script }: { script: string }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const path = `/workers/scripts/${encodeURIComponent(script)}`;
  const settings = useAccountQuery<ScriptSettings>(["settings", script], `${path}/settings`);
  const versions = useAccountQuery<{ items: Version[] }>(["versions", script], `${path}/versions`);
  const [secretDialog, setSecretDialog] = useState<{ mode: "add" } | { mode: "edit"; name: string }>();
  const [bindingDialog, setBindingDialog] = useState<{ mode: "add" } | { mode: "edit"; binding: Binding }>();
  const [editingRuntime, setEditingRuntime] = useState(false);
  const [editingObs, setEditingObs] = useState(false);
  const [removingSecret, setRemovingSecret] = useState<string>();
  const [removingBinding, setRemovingBinding] = useState<string>();
  const latest = versions.data?.items[0];
  const nonSecretBindings = (settings.data?.bindings ?? []).filter((b) => b.type !== "secret_text");

  const patchSettings = useChange(
    (payload: Record<string, unknown>) => call(`${path}/settings`, { method: "PATCH", json: payload }),
    {
      invalidate: [
        ["settings", script],
        ["versions", script],
        ["deployments", script],
      ],
      silentError: true,
    },
  );

  const removeSecret = useChange(
    (name: string) => call(`${path}/secrets/${encodeURIComponent(name)}`, { method: "DELETE" }),
    {
      done: (_, name) => t("workers.secretDeleted", { name }),
      invalidate: [
        ["settings", script],
        ["versions", script],
      ],
      silentError: true,
    },
  );

  return (
    <div className="flex flex-col gap-6">
      <Section
        title={t("workers.bindings")}
        description={t("workers.bindingsHelp")}
        actions={
          <Button size="sm" icon={PlusIcon} onClick={() => setBindingDialog({ mode: "add" })}>
            {t("workers.addBinding")}
          </Button>
        }
        flush
      >
        <Async
          query={settings}
          empty={(s) => s.bindings.filter((b) => b.type !== "secret_text").length === 0}
          emptyState={<EmptyState title={t("workers.noBindings")} />}
        >
          {() => (
            <Table>
              <Table.Header>
                <Table.Row>
                  <Table.Head>{t("common.name")}</Table.Head>
                  <Table.Head>{t("common.type")}</Table.Head>
                  <Table.Head>{t("workers.target")}</Table.Head>
                  <Table.Head />
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {nonSecretBindings.map((b) => (
                  <Table.Row key={b.name}>
                    <Table.Cell>
                      <Mono>{b.name}</Mono>
                    </Table.Cell>
                    <Table.Cell>
                      <Badge variant="neutral">{t(`bindingTypes.${b.type}`, { defaultValue: b.type })}</Badge>
                    </Table.Cell>
                    <Table.Cell>
                      <BindingTarget b={b} />
                    </Table.Cell>
                    <Table.Cell className="w-px text-right whitespace-nowrap">
                      <div className="inline-flex items-center gap-1">
                        {isEditableBinding(b) && (
                          <Button
                            variant="ghost"
                            size="sm"
                            shape="square"
                            aria-label={t("workers.editBinding", { name: b.name })}
                            onClick={() => setBindingDialog({ mode: "edit", binding: b })}
                          >
                            <PencilSimpleIcon size={16} />
                          </Button>
                        )}
                        <Button
                          variant="ghost"
                          size="sm"
                          shape="square"
                          aria-label={t("workers.deleteBinding", { name: b.name })}
                          onClick={() => setRemovingBinding(b.name)}
                        >
                          <TrashIcon size={16} />
                        </Button>
                      </div>
                    </Table.Cell>
                  </Table.Row>
                ))}
              </Table.Body>
            </Table>
          )}
        </Async>
      </Section>

      <Section
        title={t("workers.secrets")}
        description={t("workers.secretsHelp")}
        actions={
          <Button size="sm" icon={PlusIcon} onClick={() => setSecretDialog({ mode: "add" })}>
            {t("workers.addSecret")}
          </Button>
        }
        flush
      >
        <Async
          query={settings}
          empty={(s) => !s.bindings.some((b) => b.type === "secret_text")}
          emptyState={<EmptyState title={t("workers.noSecrets")} />}
        >
          {(s) => (
            <Table>
              <Table.Body>
                {s.bindings
                  .filter((b) => b.type === "secret_text")
                  .map((b) => (
                    <Table.Row key={b.name}>
                      <Table.Cell>
                        <Mono>{b.name}</Mono>
                      </Table.Cell>
                      <Table.Cell className="w-px text-right whitespace-nowrap">
                        <div className="inline-flex items-center gap-1">
                          <Button
                            variant="ghost"
                            size="sm"
                            shape="square"
                            aria-label={t("workers.updateSecret", { name: b.name })}
                            onClick={() => setSecretDialog({ mode: "edit", name: b.name })}
                          >
                            <PencilSimpleIcon size={16} />
                          </Button>
                          <Button
                            variant="ghost"
                            size="sm"
                            shape="square"
                            aria-label={t("workers.deleteSecret", { name: b.name })}
                            onClick={() => setRemovingSecret(b.name)}
                          >
                            <TrashIcon size={16} />
                          </Button>
                        </div>
                      </Table.Cell>
                    </Table.Row>
                  ))}
              </Table.Body>
            </Table>
          )}
        </Async>
      </Section>

      <Section
        title={t("workers.runtime")}
        actions={
          latest && (
            <Button size="sm" variant="secondary" icon={PencilSimpleIcon} onClick={() => setEditingRuntime(true)}>
              {t("common.edit")}
            </Button>
          )
        }
      >
        <Async query={versions}>
          {() => (
            <Facts
              items={[
                [t("workers.compatibilityDate"), <Mono key="d">{latest?.resources.script_runtime.compatibility_date ?? "—"}</Mono>],
                [
                  t("workers.compatibilityFlags"),
                  <span key="f" className="flex flex-wrap gap-1">
                    {latest?.resources.script_runtime.compatibility_flags.length
                      ? latest.resources.script_runtime.compatibility_flags.map((f) => (
                          <Badge key={f} variant="neutral">
                            {f}
                          </Badge>
                        ))
                      : "—"}
                  </span>,
                ],
              ]}
            />
          )}
        </Async>
      </Section>

      <Section
        title={t("obs.title")}
        description={t("obs.workerObsHelp")}
        actions={
          <Button size="sm" variant="secondary" icon={PencilSimpleIcon} onClick={() => setEditingObs(true)}>
            {t("common.edit")}
          </Button>
        }
      >
        <Async query={settings}>
          {(s) => {
            const obs = s.observability;
            const logsOn = obs?.logs ? obs.logs.enabled : Boolean(obs?.enabled);
            const tracesOn = Boolean(obs?.traces?.enabled);
            const logsRate = obs?.logs?.head_sampling_rate ?? obs?.head_sampling_rate ?? 1.0;
            const tracesRate = obs?.traces?.head_sampling_rate ?? obs?.head_sampling_rate ?? 1.0;
            return (
              <Facts
                items={[
                  [
                    "Workers Logs",
                    <span key="l" className="flex flex-wrap items-center gap-2">
                      <Badge variant={logsOn ? "success" : "neutral"}>{logsOn ? t("edge.enabled") : t("edge.disabled")}</Badge>
                      {logsOn && (
                        <Mono className="text-xs text-kumo-subtle">
                          {`rate=${logsRate} · persist=${String(obs?.logs?.persist ?? true)} · errors=${String(obs?.logs?.always_sample_errors ?? true)}`}
                        </Mono>
                      )}
                    </span>,
                  ],
                  [
                    "Workers Traces",
                    <span key="tr" className="flex flex-wrap items-center gap-2">
                      <Badge variant={tracesOn ? "success" : "neutral"}>{tracesOn ? t("edge.enabled") : t("edge.disabled")}</Badge>
                      {tracesOn && (
                        <Mono className="text-xs text-kumo-subtle">
                          {`rate=${tracesRate} · persist=${String(obs?.traces?.persist ?? true)}`}
                        </Mono>
                      )}
                    </span>,
                  ],
                  [
                    "OTLP Destinations",
                    <span key="d" className="flex flex-wrap gap-1">
                      {[...(obs?.logs?.destinations ?? []), ...(obs?.traces?.destinations ?? [])].length > 0
                        ? Array.from(new Set([...(obs?.logs?.destinations ?? []), ...(obs?.traces?.destinations ?? [])])).map(
                            (slug) => (
                              <Badge key={slug} variant="info">
                                {slug}
                              </Badge>
                            ),
                          )
                        : "—"}
                    </span>,
                  ],
                ]}
              />
            );
          }}
        </Async>
      </Section>

      {editingObs && (
        <EditObservabilityDialog
          initial={settings.data?.observability}
          onClose={() => setEditingObs(false)}
          onSave={async (observability) => {
            await patchSettings.mutateAsync({ observability });
          }}
        />
      )}

      {bindingDialog && (
        <BindingEditorDialog
          initial={bindingDialog.mode === "edit" ? bindingDialog.binding : undefined}
          existing={nonSecretBindings}
          onClose={() => setBindingDialog(undefined)}
          onSave={async (next) => {
            await patchSettings.mutateAsync({ bindings: next });
          }}
        />
      )}
      {secretDialog && (
        <SecretDialog
          script={script}
          initialName={secretDialog.mode === "edit" ? secretDialog.name : undefined}
          onClose={() => setSecretDialog(undefined)}
        />
      )}
      {editingRuntime && latest && (
        <EditRuntimeDialog
          date={latest.resources.script_runtime.compatibility_date}
          flags={latest.resources.script_runtime.compatibility_flags}
          onClose={() => setEditingRuntime(false)}
          onSave={async (compatibility_date, compatibility_flags) => {
            await patchSettings.mutateAsync({ compatibility_date, compatibility_flags });
          }}
        />
      )}
      <ConfirmDelete
        open={removingBinding !== undefined}
        onOpenChange={(o) => !o && setRemovingBinding(undefined)}
        kind={t("kinds.binding")}
        name={removingBinding ?? ""}
        onConfirm={async () => {
          await patchSettings.mutateAsync({ bindings: nonSecretBindings.filter((b) => b.name !== removingBinding) });
        }}
      />
      <ConfirmDelete
        open={removingSecret !== undefined}
        onOpenChange={(o) => !o && setRemovingSecret(undefined)}
        kind={t("kinds.secret")}
        name={removingSecret ?? ""}
        onConfirm={async () => {
          await removeSecret.mutateAsync(removingSecret!);
        }}
      />
    </div>
  );
}

function initialBindingTarget(b?: Binding): string {
  if (!b) return "";
  const s = (k: string) => (typeof b[k] === "string" ? (b[k] as string) : "");
  switch (b.type) {
    case "kv_namespace":
      return s("namespace_id");
    case "d1":
      return s("id") || s("database_id");
    case "r2_bucket":
      return s("bucket_name");
    case "queue":
      return s("queue_name");
    case "service":
      return s("service");
    default:
      return "";
  }
}

function BindingEditorDialog({
  initial,
  existing,
  onClose,
  onSave,
}: {
  initial?: Binding;
  existing: Binding[];
  onClose: () => void;
  onSave: (bindings: Binding[]) => Promise<void>;
}) {
  const { t } = useTranslation();
  const kv = useAccountQuery<KvNamespace[]>(["kv"], "/storage/kv/namespaces?per_page=100");
  const d1 = useAccountQuery<D1Database[]>(["d1"], "/d1/database");
  const r2 = useAccountQuery<{ buckets: Bucket[] }>(["r2"], "/r2/buckets");
  const queues = useAccountQuery<Queue[]>(["queues"], "/queues");
  const scripts = useAccountQuery<Script[]>(["scripts"], "/workers/scripts");

  const [kind, setKind] = useState<NewBindingKind>(
    initial && isEditableBinding(initial) ? (initial.type as NewBindingKind) : "plain_text",
  );
  const [name, setName] = useState(initial?.name ?? "");
  const [text, setText] = useState(() => {
    if (!initial) return "";
    if (initial.type === "plain_text") return typeof initial.text === "string" ? initial.text : "";
    if (initial.type === "json") return JSON.stringify(initial.json ?? {}, null, 2);
    return "";
  });
  const [target, setTarget] = useState(() => initialBindingTarget(initial));

  const kindItems: Record<NewBindingKind, string> = {
    plain_text: t("bindingTypes.plain_text"),
    json: t("bindingTypes.json"),
    kv_namespace: t("bindingTypes.kv_namespace"),
    d1: t("bindingTypes.d1"),
    r2_bucket: t("bindingTypes.r2_bucket"),
    queue: t("bindingTypes.queue"),
    service: t("bindingTypes.service"),
  };

  const options =
    kind === "kv_namespace"
      ? (kv.data ?? []).map((n) => ({ value: n.id, label: `${n.title} (${n.id})` }))
      : kind === "d1"
        ? (d1.data ?? []).map((d) => ({ value: d.uuid, label: `${d.name} (${d.uuid})` }))
        : kind === "r2_bucket"
          ? (r2.data?.buckets ?? []).map((b) => ({ value: b.name, label: b.name }))
          : kind === "queue"
            ? (queues.data ?? []).map((q) => ({ value: q.queue_name, label: q.queue_name }))
            : kind === "service"
              ? (scripts.data ?? []).map((s) => ({ value: s.id, label: s.id }))
              : [];
  const chosenTarget = target || options[0]?.value || "";

  const validName = /^[A-Za-z_][A-Za-z0-9_]*$/.test(name.trim());
  const validValue =
    kind === "plain_text"
      ? true
      : kind === "json"
        ? (() => {
            try {
              JSON.parse(text);
              return true;
            } catch {
              return false;
            }
          })()
        : chosenTarget !== "";

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={initial ? t("workers.editBindingTitle", { name: initial.name }) : t("workers.addBinding")}
      description={t("workers.addBindingHelp")}
      submitLabel={t("common.save")}
      disabled={!validName || !validValue}
      onSubmit={async () => {
        const cleanName = name.trim();
        let entry: Binding;
        if (kind === "plain_text") {
          entry = { name: cleanName, type: "plain_text", text };
        } else if (kind === "json") {
          entry = { name: cleanName, type: "json", json: JSON.parse(text) };
        } else if (kind === "kv_namespace") {
          entry = { name: cleanName, type: "kv_namespace", namespace_id: chosenTarget };
        } else if (kind === "d1") {
          entry = { name: cleanName, type: "d1", id: chosenTarget };
        } else if (kind === "r2_bucket") {
          entry = { name: cleanName, type: "r2_bucket", bucket_name: chosenTarget };
        } else if (kind === "queue") {
          entry = { name: cleanName, type: "queue", queue_name: chosenTarget };
        } else {
          entry = { name: cleanName, type: "service", service: chosenTarget };
        }
        const filtered = existing.filter((b) => b.name !== cleanName && (!initial || b.name !== initial.name));
        await onSave([...filtered, entry]);
      }}
    >
      <Select
        label={t("common.type")}
        value={kind}
        onValueChange={(v) => {
          setKind(String(v) as NewBindingKind);
          setTarget("");
        }}
        items={kindItems}
      >
        {(Object.keys(kindItems) as NewBindingKind[]).map((k) => (
          <Select.Option key={k} value={k}>
            {kindItems[k]}
          </Select.Option>
        ))}
      </Select>
      <Input
        label={t("workers.bindingName")}
        placeholder="MY_VAR"
        value={name}
        onChange={(e) => setName(e.target.value)}
        autoComplete="off"
      />
      {kind === "plain_text" ? (
        <InputArea
          label={t("workers.bindingValue")}
          value={text}
          onValueChange={setText}
          rows={3}
          autoComplete="off"
          spellCheck={false}
        />
      ) : kind === "json" ? (
        <InputArea
          label={t("workers.bindingJson")}
          placeholder='{"enabled": true}'
          value={text}
          onValueChange={setText}
          rows={4}
          autoComplete="off"
          spellCheck={false}
        />
      ) : (
        <Select
          label={t("workers.target")}
          value={chosenTarget || null}
          onValueChange={(v) => v && setTarget(String(v))}
          items={Object.fromEntries(options.map((o) => [o.value, o.label]))}
        >
          {options.map((o) => (
            <Select.Option key={o.value} value={o.value}>
              {o.label}
            </Select.Option>
          ))}
        </Select>
      )}
    </FormDialog>
  );
}

function EditRuntimeDialog({
  date,
  flags,
  onClose,
  onSave,
}: {
  date: string;
  flags: string[];
  onClose: () => void;
  onSave: (date: string, flags: string[]) => Promise<void>;
}) {
  const { t } = useTranslation();
  const [compatDate, setCompatDate] = useState(date);
  const [compatFlags, setCompatFlags] = useState(flags.join(", "));
  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={t("workers.editRuntime")}
      submitLabel={t("common.save")}
      disabled={!/^\d{4}-\d{2}-\d{2}$/.test(compatDate.trim())}
      onSubmit={async () => {
        const parsedFlags = compatFlags
          .split(/[,\s]+/)
          .map((s) => s.trim())
          .filter(Boolean);
        await onSave(compatDate.trim(), parsedFlags);
      }}
    >
      <Input
        label={t("workers.compatibilityDate")}
        placeholder="2026-11-01"
        value={compatDate}
        onChange={(e) => setCompatDate(e.target.value)}
        autoComplete="off"
      />
      <Input
        label={t("workers.compatibilityFlags")}
        placeholder="nodejs_compat"
        value={compatFlags}
        onChange={(e) => setCompatFlags(e.target.value)}
        autoComplete="off"
      />
    </FormDialog>
  );
}

function SecretDialog({
  script,
  initialName,
  onClose,
}: {
  script: string;
  initialName?: string;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [name, setName] = useState(initialName ?? "");
  const [value, setValue] = useState("");
  const put = useChange(
    () =>
      call(`/workers/scripts/${encodeURIComponent(script)}/secrets`, {
        method: "PUT",
        json: { name: name.trim(), text: value, type: "secret_text" },
      }),
    {
      done: t("workers.secretSaved", { name: name.trim() }),
      invalidate: [
        ["settings", script],
        ["versions", script],
      ],
      silentError: true,
    },
  );
  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={initialName ? t("workers.updateSecretTitle", { name: initialName }) : t("workers.addSecret")}
      description={t("workers.addSecretHelp")}
      submitLabel={t("common.save")}
      disabled={!/^[A-Za-z_][A-Za-z0-9_]*$/.test(name.trim()) || value === ""}
      onSubmit={async () => {
        await put.mutateAsync();
      }}
    >
      <Input
        label={t("common.name")}
        value={name}
        disabled={Boolean(initialName)}
        onChange={(e) => setName(e.target.value)}
        autoComplete="off"
      />
      <InputArea label={t("workers.secretValue")} value={value} onValueChange={setValue} rows={3} autoComplete="off" spellCheck={false} />
    </FormDialog>
  );
}

function EditObservabilityDialog({
  initial,
  onClose,
  onSave,
}: {
  initial?: ObservabilityConfig;
  onClose: () => void;
  onSave: (obs: ObservabilityConfig) => Promise<void>;
}) {
  const { t } = useTranslation();
  const dests = useAccountQuery<ObservabilityDestination[]>(
    ["obs-destinations"],
    "/workers/observability/destinations",
  );
  const [logsEnabled, setLogsEnabled] = useState(initial?.logs ? initial.logs.enabled : Boolean(initial?.enabled));
  const [logsRate, setLogsRate] = useState(String(initial?.logs?.head_sampling_rate ?? initial?.head_sampling_rate ?? 1.0));
  const [logsPersist, setLogsPersist] = useState(initial?.logs?.persist ?? true);
  const [alwaysSampleErrors, setAlwaysSampleErrors] = useState(initial?.logs?.always_sample_errors ?? true);
  const [tracesEnabled, setTracesEnabled] = useState(Boolean(initial?.traces?.enabled));
  const [tracesRate, setTracesRate] = useState(String(initial?.traces?.head_sampling_rate ?? initial?.head_sampling_rate ?? 0.1));
  const [tracesPersist, setTracesPersist] = useState(initial?.traces?.persist ?? true);
  const [issuesEnabled, setIssuesEnabled] = useState(initial?.issues?.enabled ?? true);
  const [selectedDests, setSelectedDests] = useState<string[]>(
    Array.from(new Set([...(initial?.logs?.destinations ?? []), ...(initial?.traces?.destinations ?? [])])),
  );

  const toggleDest = (slug: string) =>
    setSelectedDests((prev) => (prev.includes(slug) ? prev.filter((s) => s !== slug) : [...prev, slug]));

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={t("obs.editWorkerObs")}
      description={t("obs.workerObsHelp")}
      submitLabel={t("common.save")}
      onSubmit={async () => {
        const lr = Math.min(1, Math.max(0, Number(logsRate) || 0));
        const tr = Math.min(1, Math.max(0, Number(tracesRate) || 0));
        await onSave({
          enabled: logsEnabled,
          head_sampling_rate: lr,
          logs: {
            enabled: logsEnabled,
            invocation_logs: true,
            head_sampling_rate: lr,
            persist: logsPersist,
            always_sample_errors: alwaysSampleErrors,
            destinations: selectedDests,
          },
          traces: {
            enabled: tracesEnabled,
            head_sampling_rate: tr,
            persist: tracesPersist,
            destinations: selectedDests,
          },
          issues: { enabled: issuesEnabled },
        });
      }}
    >
      <div className="flex flex-col gap-4">
        <div className="flex flex-col gap-2 rounded-lg border border-kumo-hairline p-3">
          <Switch label="Workers Logs" checked={logsEnabled} onCheckedChange={setLogsEnabled} />
          {logsEnabled && (
            <div className="flex flex-col gap-2 pt-1">
              <Input
                label={t("obs.logsSampleRate")}
                type="number"
                step="0.01"
                min="0"
                max="1"
                value={logsRate}
                onChange={(e) => setLogsRate(e.target.value)}
              />
              <Switch label={t("obs.persistLocal")} checked={logsPersist} onCheckedChange={setLogsPersist} />
              <Switch
                label={t("obs.alwaysSampleErrors")}
                checked={alwaysSampleErrors}
                onCheckedChange={setAlwaysSampleErrors}
              />
              <Switch label={t("obs.issuesGrouping")} checked={issuesEnabled} onCheckedChange={setIssuesEnabled} />
            </div>
          )}
        </div>
        <div className="flex flex-col gap-2 rounded-lg border border-kumo-hairline p-3">
          <Switch label="Workers Traces (W3C traceparent)" checked={tracesEnabled} onCheckedChange={setTracesEnabled} />
          {tracesEnabled && (
            <div className="flex flex-col gap-2 pt-1">
              <Input
                label={t("obs.tracesSampleRate")}
                type="number"
                step="0.01"
                min="0"
                max="1"
                value={tracesRate}
                onChange={(e) => setTracesRate(e.target.value)}
              />
              <Switch label={t("obs.persistLocal")} checked={tracesPersist} onCheckedChange={setTracesPersist} />
            </div>
          )}
        </div>
        {dests.data && dests.data.length > 0 && (
          <div className="flex flex-col gap-2">
            <span className="text-sm font-medium">{t("obs.tabs.destinations")}</span>
            <div className="flex flex-wrap gap-2">
              {dests.data.map((d) => (
                <Button
                  key={d.slug}
                  type="button"
                  size="sm"
                  variant={selectedDests.includes(d.slug) ? "primary" : "secondary"}
                  onClick={() => toggleDest(d.slug)}
                >
                  {d.slug}
                </Button>
              ))}
            </div>
          </div>
        )}
      </div>
    </FormDialog>
  );
}
