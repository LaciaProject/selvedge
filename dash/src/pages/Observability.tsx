import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { Input } from "@cloudflare/kumo/components/input";
import { Select } from "@cloudflare/kumo/components/select";
import { Switch } from "@cloudflare/kumo/components/switch";
import { Table } from "@cloudflare/kumo/components/table";
import {
  ArrowsClockwiseIcon,
  BellRingingIcon,
  BugIcon,
  GitBranchIcon,
  MagnifyingGlassIcon,
  PaperPlaneTiltIcon,
  PencilSimpleIcon,
  PlusIcon,
  TrashIcon,
  WebhooksLogoIcon,
} from "@phosphor-icons/react";
import { useQuery } from "@tanstack/react-query";
import { useNavigate, useSearch } from "@tanstack/react-router";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { ConfirmDelete, FormDialog } from "../components/dialogs";
import { Drawer } from "../components/Drawer";
import { UrlTabs } from "../components/TabbedPage";
import { Async, CopyChip, EmptyState, Facts, KpiCard, Mono, Page, SearchField, Section, Time } from "../components/ui";
import { useAccountApi, useAccountQuery, useChange } from "../lib/hooks";
import { notifyDone, notifyFailed } from "../lib/toast";
import type {
  AlertDelivery,
  AlertRule,
  AlertWebhook,
  Bucket,
  LogpushJob,
  ObservabilityDestination,
  Script,
  TelemetryQueryResult,
  WorkerIssue,
} from "../lib/types";
import { DestinationsTab, IssuesTab, QueryBuilderTab, TracesTab } from "./WorkersObservabilityTabs";

const DATASETS = ["http_requests", "access_events", "workers_trace_events"] as const;
const DEST_TYPES = ["http", "r2"] as const;
const METRICS = [
  "error_5xx_count",
  "error_5xx_rate",
  "rate_limited_count",
  "access_denied_count",
  "avg_latency_ms",
] as const;

export function Observability() {
  const { t } = useTranslation();
  const { account, call } = useAccountApi();
  const navigate = useNavigate();
  const search = useSearch({ strict: false }) as { tab?: string; trace?: string };
  const currentTab = search.tab ?? "query";

  const summary24h = useQuery<TelemetryQueryResult>({
    queryKey: [account, "obs-summary-24h"],
    queryFn: () => {
      const now = Date.now();
      return call<TelemetryQueryResult>("/workers/observability/telemetry/query", {
        method: "POST",
        json: {
          from_ms: now - 24 * 3600_000,
          to_ms: now + 60_000,
          view: "calculations",
          group_by: "outcome",
          limit: 10,
        },
      });
    },
  });
  const issues = useAccountQuery<WorkerIssue[]>(["obs-issues", "open"], "/workers/observability/issues?status=open&limit=100");
  const dests = useAccountQuery<ObservabilityDestination[]>(["obs-destinations"], "/workers/observability/destinations");
  const jobs = useAccountQuery<LogpushJob[]>(["logpush-jobs"], "/logpush/jobs");
  const rules = useAccountQuery<AlertRule[]>(["alert-rules"], "/selvedge/alerts/rules");

  const jumpTab = (tab: string, trace?: string) =>
    navigate({ to: ".", search: (s: Record<string, unknown>) => ({ ...s, tab, trace }), replace: true });

  const invocations24h = summary24h.data
    ? summary24h.data.calculations.reduce((sum, c) => sum + c.count, 0)
    : undefined;
  const errors24h = summary24h.data
    ? summary24h.data.calculations.reduce((sum, c) => sum + c.errors, 0)
    : 0;
  const otlpCount = dests.data?.length ?? 0;
  const logpushCount = jobs.data?.length ?? 0;
  const activeRules = (rules.data ?? []).filter((r) => r.enabled).length;

  return (
    <Page title={t("obs.title")} description={t("obs.description")}>
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4">
        <KpiCard
          label={t("obs.kpi.invocations24h")}
          value={invocations24h !== undefined ? invocations24h.toLocaleString() : "—"}
          hint={errors24h > 0 ? t("obs.kpi.errorsHint", { count: errors24h }) : t("obs.retentionBadge")}
          icon={<MagnifyingGlassIcon size={16} />}
          active={currentTab === "query" || currentTab === "traces"}
          onClick={() => jumpTab("query")}
        />
        <KpiCard
          label={t("obs.kpi.openIssues")}
          value={issues.data?.length ?? "—"}
          hint={t("obs.kpi.issuesHint")}
          icon={<BugIcon size={16} />}
          active={currentTab === "issues"}
          onClick={() => jumpTab("issues")}
        />
        <KpiCard
          label={t("obs.kpi.exports")}
          value={otlpCount + logpushCount}
          hint={t("obs.kpi.exportsHint", { otlp: otlpCount, logpush: logpushCount })}
          icon={<GitBranchIcon size={16} />}
          active={currentTab === "destinations" || currentTab === "logpush"}
          onClick={() => jumpTab("destinations")}
        />
        <KpiCard
          label={t("obs.kpi.alerts")}
          value={rules.data?.length ?? "—"}
          hint={t("obs.kpi.alertsHint", { active: activeRules })}
          icon={<BellRingingIcon size={16} />}
          active={currentTab === "alerts" || currentTab === "webhooks"}
          onClick={() => jumpTab("alerts")}
        />
      </div>
      <UrlTabs
        current={search.tab}
        tabs={[
          {
            value: "query",
            label: t("obs.tabs.query"),
            render: () => <QueryBuilderTab onOpenTrace={(tid) => jumpTab("traces", tid)} />,
          },
          {
            value: "traces",
            label: t("obs.tabs.traces"),
            render: () => <TracesTab initialTraceId={search.trace} onClearInitialTrace={() => jumpTab("traces")} />,
          },
          { value: "issues", label: t("obs.tabs.issues"), render: () => <IssuesTab /> },
          { value: "destinations", label: t("obs.tabs.destinations"), render: () => <DestinationsTab /> },
          { value: "logpush", label: t("obs.tabs.logpush"), render: () => <LogpushTab /> },
          { value: "alerts", label: t("obs.tabs.alerts"), render: () => <AlertsTab /> },
          { value: "webhooks", label: t("obs.tabs.webhooks"), render: () => <WebhooksTab /> },
        ]}
      />
    </Page>
  );
}

// ---- Tab 1: Logpush Jobs ----

function LogpushTab() {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const jobs = useAccountQuery<LogpushJob[]>(["logpush-jobs"], "/logpush/jobs");
  const [editing, setEditing] = useState<LogpushJob | "new">();
  const [deleting, setDeleting] = useState<LogpushJob>();
  const [testingId, setTestingId] = useState<string>();

  const remove = useChange((id: string) => call(`/logpush/jobs/${id}`, { method: "DELETE" }), {
    done: t("obs.logpushDeleted"),
    invalidate: [["logpush-jobs"]],
    silentError: true,
  });

  const testJob = async (job: LogpushJob) => {
    setTestingId(job.id);
    try {
      const res = await call<{ ok: boolean; error?: string }>(`/logpush/jobs/${job.id}/test`, { method: "POST" });
      if (res.ok) {
        notifyDone(t("obs.logpushTestOk"));
      } else {
        notifyFailed(new Error(res.error ?? "Delivery failed"), t);
      }
      jobs.refetch();
    } catch (e) {
      notifyFailed(e, t);
    } finally {
      setTestingId(undefined);
    }
  };

  return (
    <Section
      title={t("obs.logpushTitle")}
      description={t("obs.logpushHelp")}
      count={jobs.data?.length}
      actions={
        <Button size="sm" icon={PlusIcon} onClick={() => setEditing("new")}>
          {t("obs.addLogpush")}
        </Button>
      }
      flush
    >
      <Async
        query={jobs}
        empty={(list) => list.length === 0}
        emptyState={
          <EmptyState
            icon={<PaperPlaneTiltIcon size={32} />}
            title={t("obs.noLogpush")}
            description={t("obs.noLogpushHelp")}
            action={
              <Button icon={PlusIcon} onClick={() => setEditing("new")}>
                {t("obs.addLogpush")}
              </Button>
            }
          />
        }
      >
        {(list) => (
          <Table>
            <Table.Header>
              <Table.Row>
                <Table.Head>{t("common.name")}</Table.Head>
                <Table.Head>{t("obs.dataset")}</Table.Head>
                <Table.Head>{t("obs.destination")}</Table.Head>
                <Table.Head>{t("obs.pushed")}</Table.Head>
                <Table.Head>{t("common.status")}</Table.Head>
                <Table.Head />
              </Table.Row>
            </Table.Header>
            <Table.Body>
              {list.map((job) => {
                const target =
                  job.destination_type === "r2"
                    ? `r2://${String(job.destination_conf.bucket ?? "")}/${String(job.destination_conf.prefix ?? "")}`
                    : String(job.destination_conf.url ?? "");
                return (
                  <Table.Row key={job.id}>
                    <Table.Cell className="font-medium">{job.name}</Table.Cell>
                    <Table.Cell>
                      <Badge variant="info">{t(`obs.datasets.${job.dataset}`)}</Badge>
                    </Table.Cell>
                    <Table.Cell>
                      <div className="flex flex-col gap-0.5">
                        <Mono className="text-xs">{target}</Mono>
                        {job.last_error && <span className="text-xs text-kumo-danger">{job.last_error}</span>}
                      </div>
                    </Table.Cell>
                    <Table.Cell className="whitespace-nowrap">
                      <div className="flex flex-col text-xs">
                        <span>{job.total_pushed}</span>
                        {job.last_pushed_at && <Time value={job.last_pushed_at} />}
                      </div>
                    </Table.Cell>
                    <Table.Cell className="whitespace-nowrap">
                      <Badge variant={job.enabled ? "success" : "neutral"} appearance="dot">
                        {job.enabled ? t("edge.enabled") : t("edge.disabled")}
                      </Badge>
                    </Table.Cell>
                    <Table.Cell className="w-px text-right whitespace-nowrap">
                      <div className="flex items-center justify-end gap-1">
                        <Button
                          size="sm"
                          variant="secondary"
                          loading={testingId === job.id}
                          onClick={() => testJob(job)}
                        >
                          {t("obs.testSend")}
                        </Button>
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          aria-label={t("common.edit")}
                          onClick={() => setEditing(job)}
                        >
                          <PencilSimpleIcon size={16} />
                        </Button>
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          aria-label={t("common.delete")}
                          onClick={() => setDeleting(job)}
                        >
                          <TrashIcon size={16} />
                        </Button>
                      </div>
                    </Table.Cell>
                  </Table.Row>
                );
              })}
            </Table.Body>
          </Table>
        )}
      </Async>
      {editing && (
        <LogpushDialog initial={editing === "new" ? undefined : editing} onClose={() => setEditing(undefined)} />
      )}
      <ConfirmDelete
        open={deleting !== undefined}
        onOpenChange={(o) => !o && setDeleting(undefined)}
        kind={t("kinds.logpushJob")}
        name={deleting?.name ?? ""}
        onConfirm={async () => {
          await remove.mutateAsync(deleting!.id);
        }}
      />
    </Section>
  );
}

function LogpushDialog({ initial, onClose }: { initial?: LogpushJob; onClose: () => void }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const buckets = useAccountQuery<{ buckets: Bucket[] }>(["r2"], "/r2/buckets");

  const [name, setName] = useState(initial?.name ?? "");
  const [dataset, setDataset] = useState<"http_requests" | "access_events" | "workers_trace_events">(
    initial?.dataset ?? "http_requests",
  );
  const [destType, setDestType] = useState<"http" | "r2">(initial?.destination_type ?? "r2");
  const [url, setUrl] = useState(String(initial?.destination_conf.url ?? ""));
  const [bucket, setBucket] = useState(String(initial?.destination_conf.bucket ?? ""));
  const [prefix, setPrefix] = useState(String(initial?.destination_conf.prefix ?? "logpush/"));
  const [secret, setSecret] = useState("");
  const [sampleRate, setSampleRate] = useState(String(initial?.sample_rate ?? 1.0));
  const [enabled, setEnabled] = useState(initial?.enabled ?? true);

  const save = useChange(
    () =>
      call(initial ? `/logpush/jobs/${initial.id}` : "/logpush/jobs", {
        method: initial ? "PUT" : "POST",
        json: {
          name: name.trim(),
          dataset,
          destination_type: destType,
          destination_conf:
            destType === "r2"
              ? { bucket: bucket.trim(), prefix: prefix.trim() || "logpush/" }
              : { url: url.trim() },
          secret: secret.trim() ? secret.trim() : undefined,
          sample_rate: Number(sampleRate) || 1.0,
          enabled,
        },
      }),
    { done: t("obs.logpushSaved"), invalidate: [["logpush-jobs"]], silentError: true },
  );

  const datasetItems = Object.fromEntries(DATASETS.map((d) => [d, t(`obs.datasets.${d}`)]));
  const destItems = Object.fromEntries(DEST_TYPES.map((d) => [d, t(`obs.destTypes.${d}`)]));
  const bucketList = buckets.data?.buckets ?? [];
  const bucketItems = Object.fromEntries(bucketList.map((b) => [b.name, b.name]));

  const disabled = !name.trim() || (destType === "http" ? !url.trim() : !bucket.trim());

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={initial ? t("obs.editLogpush") : t("obs.addLogpush")}
      description={t("obs.logpushDialogHelp")}
      submitLabel={t("common.save")}
      disabled={disabled}
      onSubmit={async () => {
        await save.mutateAsync();
      }}
    >
      <Input label={t("common.name")} value={name} onChange={(e) => setName(e.target.value)} />
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <Select
          label={t("obs.dataset")}
          value={dataset}
          onValueChange={(v) =>
            v && setDataset(String(v) as "http_requests" | "access_events" | "workers_trace_events")
          }
          items={datasetItems}
        >
          {DATASETS.map((d) => (
            <Select.Option key={d} value={d}>
              {t(`obs.datasets.${d}`)}
            </Select.Option>
          ))}
        </Select>
        <Select
          label={t("obs.destType")}
          value={destType}
          onValueChange={(v) => v && setDestType(String(v) as "http" | "r2")}
          items={destItems}
        >
          {DEST_TYPES.map((d) => (
            <Select.Option key={d} value={d}>
              {t(`obs.destTypes.${d}`)}
            </Select.Option>
          ))}
        </Select>
      </div>

      {destType === "r2" ? (
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
          {bucketList.length > 0 ? (
            <Select
              label={t("obs.r2Bucket")}
              value={bucket}
              onValueChange={(v) => v && setBucket(String(v))}
              items={bucketItems}
            >
              {bucketList.map((b) => (
                <Select.Option key={b.name} value={b.name}>
                  {b.name}
                </Select.Option>
              ))}
            </Select>
          ) : (
            <Input label={t("obs.r2Bucket")} value={bucket} onChange={(e) => setBucket(e.target.value)} />
          )}
          <Input label={t("obs.r2Prefix")} value={prefix} onChange={(e) => setPrefix(e.target.value)} />
        </div>
      ) : (
        <>
          <Input
            label={t("obs.httpUrl")}
            placeholder="https://logs.example.com/ingest"
            value={url}
            onChange={(e) => setUrl(e.target.value)}
          />
          <Input
            label={t("obs.httpSecret")}
            type="password"
            placeholder={initial?.has_secret ? t("obs.keepSecret") : ""}
            value={secret}
            onChange={(e) => setSecret(e.target.value)}
          />
        </>
      )}

      <Input
        label={t("obs.sampleRate")}
        type="number"
        min={0.01}
        max={1}
        step={0.05}
        value={sampleRate}
        onChange={(e) => setSampleRate(e.target.value)}
      />
      <Switch label={t("edge.enabled")} checked={enabled} onClick={() => setEnabled((v) => !v)} />
    </FormDialog>
  );
}

// ---- Tab 2: Alert Rules ----

function AlertsTab() {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const rules = useAccountQuery<AlertRule[]>(["alert-rules"], "/selvedge/alerts/rules");
  const webhooks = useAccountQuery<AlertWebhook[]>(["alert-webhooks"], "/selvedge/alerts/webhooks");
  const [editing, setEditing] = useState<AlertRule | "new">();
  const [deleting, setDeleting] = useState<AlertRule>();
  const [filter, setFilter] = useState("");

  const remove = useChange((id: string) => call(`/selvedge/alerts/rules/${id}`, { method: "DELETE" }), {
    done: t("obs.alertDeleted"),
    invalidate: [["alert-rules"]],
    silentError: true,
  });

  const toggleRule = useChange(
    (r: AlertRule) =>
      call(`/selvedge/alerts/rules/${r.id}`, {
        method: "PUT",
        json: {
          name: r.name,
          metric: r.metric,
          threshold: r.threshold,
          window_minutes: r.window_minutes,
          cooldown_minutes: r.cooldown_minutes,
          script_name: r.script_name ?? null,
          webhook_id: r.webhook_id,
          enabled: !r.enabled,
        },
      }),
    { invalidate: [["alert-rules"]] },
  );

  const whMap = new Map((webhooks.data ?? []).map((w) => [w.id, w.name]));
  const q = filter.trim().toLowerCase();

  return (
    <Section
      title={t("obs.alertsTitle")}
      description={t("obs.alertsHelp")}
      count={rules.data?.length}
      toolbar={
        (rules.data?.length ?? 0) > 0 ? (
          <SearchField value={filter} onChange={setFilter} placeholder={t("common.search")} />
        ) : undefined
      }
      actions={
        <Button size="sm" icon={PlusIcon} onClick={() => setEditing("new")}>
          {t("obs.addAlert")}
        </Button>
      }
      flush
    >
      <Async
        query={rules}
        empty={(list) => list.length === 0}
        emptyState={
          <EmptyState
            icon={<BellRingingIcon size={32} />}
            title={t("obs.noAlerts")}
            description={t("obs.noAlertsHelp")}
            action={
              <Button icon={PlusIcon} onClick={() => setEditing("new")}>
                {t("obs.addAlert")}
              </Button>
            }
          />
        }
      >
        {(list) => {
          const shown = q
            ? list.filter(
                (r) =>
                  r.name.toLowerCase().includes(q) ||
                  r.metric.toLowerCase().includes(q) ||
                  (r.script_name ?? "").toLowerCase().includes(q),
              )
            : list;
          if (shown.length === 0) return <EmptyState title={t("common.noMatches")} />;
          return (
            <Table>
              <Table.Header>
                <Table.Row>
                  <Table.Head>{t("common.name")}</Table.Head>
                  <Table.Head>{t("obs.metric")}</Table.Head>
                  <Table.Head>{t("obs.scope")}</Table.Head>
                  <Table.Head>{t("obs.webhook")}</Table.Head>
                  <Table.Head>{t("common.status")}</Table.Head>
                  <Table.Head />
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {shown.map((r) => (
                  <Table.Row key={r.id}>
                    <Table.Cell className="font-medium">{r.name}</Table.Cell>
                    <Table.Cell className="whitespace-nowrap">
                      <div className="flex items-center gap-1.5">
                        <Badge variant="warning">{t(`obs.metrics.${r.metric}`)}</Badge>
                        <Mono>{`>= ${r.threshold}`}</Mono>
                      </div>
                    </Table.Cell>
                    <Table.Cell className="text-kumo-subtle">{r.script_name ?? t("obs.allWorkers")}</Table.Cell>
                    <Table.Cell>{whMap.get(r.webhook_id) ?? r.webhook_id}</Table.Cell>
                    <Table.Cell className="whitespace-nowrap">
                      <Switch
                        aria-label={r.name}
                        checked={r.enabled}
                        transitioning={toggleRule.isPending}
                        onClick={() => toggleRule.mutate(r)}
                      />
                    </Table.Cell>
                    <Table.Cell className="w-px text-right whitespace-nowrap">
                      <div className="flex items-center justify-end gap-1">
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          aria-label={t("common.edit")}
                          onClick={() => setEditing(r)}
                        >
                          <PencilSimpleIcon size={16} />
                        </Button>
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          aria-label={t("common.delete")}
                          onClick={() => setDeleting(r)}
                        >
                          <TrashIcon size={16} />
                        </Button>
                      </div>
                    </Table.Cell>
                  </Table.Row>
                ))}
              </Table.Body>
            </Table>
          );
        }}
      </Async>
      {editing && (
        <AlertRuleDialog initial={editing === "new" ? undefined : editing} onClose={() => setEditing(undefined)} />
      )}
      <ConfirmDelete
        open={deleting !== undefined}
        onOpenChange={(o) => !o && setDeleting(undefined)}
        kind={t("kinds.alertRule")}
        name={deleting?.name ?? ""}
        onConfirm={async () => {
          await remove.mutateAsync(deleting!.id);
        }}
      />
    </Section>
  );
}

function AlertRuleDialog({ initial, onClose }: { initial?: AlertRule; onClose: () => void }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const webhooks = useAccountQuery<AlertWebhook[]>(["alert-webhooks"], "/selvedge/alerts/webhooks");
  const scripts = useAccountQuery<Script[]>(["scripts"], "/workers/scripts");

  const [name, setName] = useState(initial?.name ?? "");
  const [metric, setMetric] = useState<AlertRule["metric"]>(initial?.metric ?? "error_5xx_count");
  const [threshold, setThreshold] = useState(String(initial?.threshold ?? 10));
  const [cooldown, setCooldown] = useState(String(initial?.cooldown_minutes ?? 15));
  const [scriptName, setScriptName] = useState(initial?.script_name ?? "__all__");
  const [webhookId, setWebhookId] = useState(initial?.webhook_id ?? "");
  const [enabled, setEnabled] = useState(initial?.enabled ?? true);

  const save = useChange(
    () =>
      call(initial ? `/selvedge/alerts/rules/${initial.id}` : "/selvedge/alerts/rules", {
        method: initial ? "PUT" : "POST",
        json: {
          name: name.trim(),
          metric,
          threshold: Number(threshold) || 0,
          window_minutes: 60,
          cooldown_minutes: Number(cooldown) || 15,
          script_name: scriptName === "__all__" ? null : scriptName,
          webhook_id: webhookId,
          enabled,
        },
      }),
    { done: t("obs.alertSaved"), invalidate: [["alert-rules"]], silentError: true },
  );

  const metricItems = Object.fromEntries(METRICS.map((m) => [m, t(`obs.metrics.${m}`)]));
  const whList = webhooks.data ?? [];
  const whItems = Object.fromEntries(whList.map((w) => [w.id, w.name]));
  const scriptItems: Record<string, string> = {
    __all__: t("obs.allWorkers"),
    ...Object.fromEntries((scripts.data ?? []).map((s) => [s.id, s.id])),
  };

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={initial ? t("obs.editAlert") : t("obs.addAlert")}
      description={t("obs.alertDialogHelp")}
      submitLabel={t("common.save")}
      disabled={!name.trim() || !webhookId}
      onSubmit={async () => {
        await save.mutateAsync();
      }}
    >
      <Input label={t("common.name")} value={name} onChange={(e) => setName(e.target.value)} />
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <Select
          label={t("obs.metric")}
          value={metric}
          onValueChange={(v) => v && setMetric(String(v) as AlertRule["metric"])}
          items={metricItems}
        >
          {METRICS.map((m) => (
            <Select.Option key={m} value={m}>
              {t(`obs.metrics.${m}`)}
            </Select.Option>
          ))}
        </Select>
        <Input
          label={t("obs.threshold")}
          type="number"
          min={0}
          step="any"
          value={threshold}
          onChange={(e) => setThreshold(e.target.value)}
        />
      </div>
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <Select
          label={t("obs.scope")}
          value={scriptName}
          onValueChange={(v) => setScriptName(String(v || "__all__"))}
          items={scriptItems}
        >
          {Object.entries(scriptItems).map(([k, label]) => (
            <Select.Option key={k} value={k}>
              {label}
            </Select.Option>
          ))}
        </Select>
        <Input
          label={t("obs.cooldown")}
          type="number"
          min={1}
          max={1440}
          value={cooldown}
          onChange={(e) => setCooldown(e.target.value)}
        />
      </div>
      {whList.length === 0 ? (
        <p className="text-xs text-kumo-subtle">{t("obs.needWebhookHint")}</p>
      ) : (
        <Select
          label={t("obs.webhook")}
          value={webhookId}
          onValueChange={(v) => v && setWebhookId(String(v))}
          items={whItems}
        >
          {whList.map((w) => (
            <Select.Option key={w.id} value={w.id}>
              {w.name}
            </Select.Option>
          ))}
        </Select>
      )}
      <Switch label={t("edge.enabled")} checked={enabled} onClick={() => setEnabled((v) => !v)} />
    </FormDialog>
  );
}

// ---- Tab 3: Webhooks & Delivery History ----

function WebhooksTab() {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const webhooks = useAccountQuery<AlertWebhook[]>(["alert-webhooks"], "/selvedge/alerts/webhooks");
  const deliveries = useAccountQuery<AlertDelivery[]>(["alert-deliveries"], "/selvedge/alerts/deliveries?limit=50");
  const [adding, setAdding] = useState(false);
  const [deleting, setDeleting] = useState<AlertWebhook>();
  const [testingId, setTestingId] = useState<string>();
  const [deliveryStatus, setDeliveryStatus] = useState<"all" | "ok" | "failed">("all");
  const [deliveryFilter, setDeliveryFilter] = useState("");
  const [selectedDelivery, setSelectedDelivery] = useState<AlertDelivery>();

  const remove = useChange((id: string) => call(`/selvedge/alerts/webhooks/${id}`, { method: "DELETE" }), {
    done: t("obs.webhookDeleted"),
    invalidate: [["alert-webhooks"], ["alert-rules"]],
    silentError: true,
  });

  const testWebhook = async (wh: AlertWebhook) => {
    setTestingId(wh.id);
    try {
      const res = await call<{ ok: boolean; status_code?: number; error?: string }>(
        `/selvedge/alerts/webhooks/${wh.id}/test`,
        { method: "POST" },
      );
      if (res.ok) {
        notifyDone(t("obs.webhookTestOk", { status: res.status_code ?? 200 }));
      } else {
        notifyFailed(new Error(res.error ?? "Webhook failed"), t);
      }
    } catch (e) {
      notifyFailed(e, t);
    } finally {
      setTestingId(undefined);
    }
  };

  return (
    <div className="flex flex-col gap-6">
      <Section
        title={t("obs.webhooksTitle")}
        description={t("obs.webhooksHelp")}
        count={webhooks.data?.length}
        actions={
          <Button size="sm" icon={PlusIcon} onClick={() => setAdding(true)}>
            {t("obs.addWebhook")}
          </Button>
        }
        flush
      >
        <Async
          query={webhooks}
          empty={(list) => list.length === 0}
          emptyState={
            <EmptyState
              icon={<WebhooksLogoIcon size={32} />}
              title={t("obs.noWebhooks")}
              description={t("obs.noWebhooksHelp")}
              action={
                <Button icon={PlusIcon} onClick={() => setAdding(true)}>
                  {t("obs.addWebhook")}
                </Button>
              }
            />
          }
        >
          {(list) => (
            <Table>
              <Table.Header>
                <Table.Row>
                  <Table.Head>{t("common.name")}</Table.Head>
                  <Table.Head>{t("obs.webhookUrl")}</Table.Head>
                  <Table.Head>{t("obs.signing")}</Table.Head>
                  <Table.Head />
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {list.map((wh) => (
                  <Table.Row key={wh.id}>
                    <Table.Cell className="font-medium">{wh.name}</Table.Cell>
                    <Table.Cell>
                      <Mono className="text-xs">{wh.url}</Mono>
                    </Table.Cell>
                    <Table.Cell>
                      <Badge variant={wh.has_secret ? "success" : "neutral"}>
                        {wh.has_secret ? t("obs.hmacSigned") : t("obs.unsigned")}
                      </Badge>
                    </Table.Cell>
                    <Table.Cell className="w-px text-right whitespace-nowrap">
                      <div className="flex items-center justify-end gap-1">
                        <Button
                          size="sm"
                          variant="secondary"
                          loading={testingId === wh.id}
                          onClick={() => testWebhook(wh)}
                        >
                          {t("obs.testSend")}
                        </Button>
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          aria-label={t("common.delete")}
                          onClick={() => setDeleting(wh)}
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
        title={t("obs.deliveriesTitle")}
        description={t("obs.deliveriesHelp")}
        count={deliveries.data?.length}
        toolbar={
          (deliveries.data?.length ?? 0) > 0 ? (
            <div className="flex w-full flex-wrap items-center justify-between gap-2">
              <div className="flex items-center gap-1">
                {(["all", "ok", "failed"] as const).map((st) => (
                  <Button
                    key={st}
                    size="sm"
                    variant={deliveryStatus === st ? "primary" : "ghost"}
                    onClick={() => setDeliveryStatus(st)}
                  >
                    {st === "all" ? t("logs.all") : st === "ok" ? t("logs.ok") : t("obs.failed")}
                  </Button>
                ))}
              </div>
              <SearchField value={deliveryFilter} onChange={setDeliveryFilter} placeholder={t("common.search")} className="max-w-xs" />
            </div>
          ) : undefined
        }
        actions={
          <Button
            size="sm"
            variant="secondary"
            icon={ArrowsClockwiseIcon}
            loading={deliveries.isFetching}
            onClick={() => deliveries.refetch()}
          >
            {t("common.refresh")}
          </Button>
        }
        flush
      >
        <Async
          query={deliveries}
          empty={(list) => list.length === 0}
          emptyState={<EmptyState title={t("obs.noDeliveries")} />}
        >
          {(list) => {
            const dq = deliveryFilter.trim().toLowerCase();
            const shown = list.filter(
              (d) =>
                (deliveryStatus === "all" || (deliveryStatus === "ok" ? d.ok : !d.ok)) &&
                (!dq ||
                  d.rule_name.toLowerCase().includes(dq) ||
                  d.webhook_name.toLowerCase().includes(dq) ||
                  (d.error ?? "").toLowerCase().includes(dq)),
            );
            if (shown.length === 0) return <EmptyState title={t("common.noMatches")} />;
            return (
              <Table>
                <Table.Header>
                  <Table.Row>
                    <Table.Head>{t("obs.time")}</Table.Head>
                    <Table.Head>{t("obs.alertRule")}</Table.Head>
                    <Table.Head>{t("obs.webhook")}</Table.Head>
                    <Table.Head>{t("obs.observed")}</Table.Head>
                    <Table.Head>{t("common.status")}</Table.Head>
                  </Table.Row>
                </Table.Header>
                <Table.Body>
                  {shown.map((d) => (
                    <Table.Row key={d.id}>
                      <Table.Cell className="whitespace-nowrap">
                        <button
                          type="button"
                          className="text-left text-kumo-link hover:underline"
                          onClick={() => setSelectedDelivery(d)}
                        >
                          <Time value={d.created_at} />
                        </button>
                      </Table.Cell>
                      <Table.Cell className="font-medium">{d.rule_name}</Table.Cell>
                      <Table.Cell>{d.webhook_name}</Table.Cell>
                      <Table.Cell>
                        <Mono>{`${d.observed_value} / ${d.threshold}`}</Mono>
                      </Table.Cell>
                      <Table.Cell>
                        <div className="flex items-center gap-1.5">
                          <Badge variant={d.ok ? "success" : "error"}>
                            {d.status_code ? `HTTP ${d.status_code}` : d.ok ? "OK" : t("obs.failed")}
                          </Badge>
                          {d.error && <span className="max-w-xs truncate text-xs text-kumo-danger">{d.error}</span>}
                        </div>
                      </Table.Cell>
                    </Table.Row>
                  ))}
                </Table.Body>
              </Table>
            );
          }}
        </Async>
      </Section>

      {selectedDelivery && (
        <Drawer
          open
          onOpenChange={(o) => !o && setSelectedDelivery(undefined)}
          title={selectedDelivery.rule_name}
          description={<Time value={selectedDelivery.created_at} absolute />}
          actions={<CopyChip value={JSON.stringify(selectedDelivery, null, 2)} label={t("common.copy")} />}
          footer={
            <>
              <span />
              <Button type="button" variant="secondary" onClick={() => setSelectedDelivery(undefined)}>
                {t("common.close")}
              </Button>
            </>
          }
        >
          <div className="flex flex-col gap-5">
            <Facts
              items={[
                [t("common.id"), <Mono key="id">{selectedDelivery.id}</Mono>],
                [t("obs.alertRule"), selectedDelivery.rule_name],
                [t("obs.webhook"), selectedDelivery.webhook_name],
                [t("obs.observed"), <Mono key="obs">{`${selectedDelivery.observed_value} / ${selectedDelivery.threshold}`}</Mono>],
                [
                  t("common.status"),
                  <Badge key="st" variant={selectedDelivery.ok ? "success" : "error"}>
                    {selectedDelivery.status_code ? `HTTP ${selectedDelivery.status_code}` : selectedDelivery.ok ? "OK" : t("obs.failed")}
                  </Badge>,
                ],
              ]}
            />
            {selectedDelivery.error && (
              <div className="flex flex-col gap-1.5">
                <span className="text-sm font-medium text-kumo-danger">{t("obs.deliveryError")}</span>
                <pre className="overflow-auto rounded-lg border border-kumo-danger/40 bg-kumo-danger/5 p-3 font-mono text-xs text-kumo-danger">
                  {selectedDelivery.error}
                </pre>
              </div>
            )}
            <div className="flex flex-col gap-1.5">
              <span className="text-sm font-medium">{t("obs.deliveryPayload")}</span>
              <pre className="max-h-80 overflow-auto rounded-lg border border-kumo-hairline bg-kumo-canvas p-3 font-mono text-xs">
                {JSON.stringify(selectedDelivery, null, 2)}
              </pre>
            </div>
          </div>
        </Drawer>
      )}

      {adding && <AddWebhookDialog onClose={() => setAdding(false)} />}
      <ConfirmDelete
        open={deleting !== undefined}
        onOpenChange={(o) => !o && setDeleting(undefined)}
        kind={t("kinds.alertWebhook")}
        name={deleting?.name ?? ""}
        onConfirm={async () => {
          await remove.mutateAsync(deleting!.id);
        }}
      />
    </div>
  );
}

function AddWebhookDialog({ onClose }: { onClose: () => void }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [name, setName] = useState("");
  const [url, setUrl] = useState("");
  const [secret, setSecret] = useState("");

  const save = useChange(
    () =>
      call("/selvedge/alerts/webhooks", {
        method: "POST",
        json: { name: name.trim(), url: url.trim(), secret: secret.trim() || undefined },
      }),
    { done: t("obs.webhookSaved"), invalidate: [["alert-webhooks"]], silentError: true },
  );

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={t("obs.addWebhook")}
      description={t("obs.webhookDialogHelp")}
      submitLabel={t("common.create")}
      disabled={!name.trim() || !url.trim()}
      onSubmit={async () => {
        await save.mutateAsync();
      }}
    >
      <Input label={t("common.name")} placeholder="Ops Slack / PagerDuty" value={name} onChange={(e) => setName(e.target.value)} />
      <Input label={t("obs.webhookUrl")} placeholder="https://hooks.example.com/selvedge" value={url} onChange={(e) => setUrl(e.target.value)} />
      <Input
        label={t("obs.webhookSecret")}
        type="password"
        description={t("obs.webhookSecretHelp")}
        value={secret}
        onChange={(e) => setSecret(e.target.value)}
      />
    </FormDialog>
  );
}
