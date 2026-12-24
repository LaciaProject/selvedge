import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { Input, InputArea } from "@cloudflare/kumo/components/input";
import { Select } from "@cloudflare/kumo/components/select";
import { Switch } from "@cloudflare/kumo/components/switch";
import { Table } from "@cloudflare/kumo/components/table";
import {
  ArrowsClockwiseIcon,
  BookmarkSimpleIcon,
  BugIcon,
  CheckCircleIcon,
  EyeSlashIcon,
  GitBranchIcon,
  MagnifyingGlassIcon,
  PencilSimpleIcon,
  PlusIcon,
  TrashIcon,
} from "@phosphor-icons/react";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { ConfirmDelete, FormDialog } from "../components/dialogs";
import { Drawer } from "../components/Drawer";
import { Async, CopyChip, EmptyState, Facts, Mono, SearchField, Section, Time } from "../components/ui";
import { useAccountApi, useAccountQuery, useChange } from "../lib/hooks";
import { notifyDone, notifyFailed } from "../lib/toast";
import type {
  ObservabilityDestination,
  SavedObservabilityQuery,
  Script,
  TelemetryQueryResult,
  TraceDetail,
  TraceSummary,
  WorkerInvocationLog,
  WorkerIssue,
} from "../lib/types";

const RANGE_OPTIONS = [
  { value: "1h", ms: 3600_000 },
  { value: "6h", ms: 6 * 3600_000 },
  { value: "24h", ms: 24 * 3600_000 },
  { value: "7d", ms: 7 * 24 * 3600_000 },
] as const;

export function InvocationDrawer({
  inv,
  onClose,
  onOpenTrace,
}: {
  inv: WorkerInvocationLog;
  onClose: () => void;
  onOpenTrace?: (traceId: string) => void;
}) {
  const { t } = useTranslation();
  return (
    <Drawer
      open
      onOpenChange={(o) => !o && onClose()}
      title={`${inv.method ?? inv.event_type} ${inv.path ?? inv.script_name}`}
      description={inv.occurred_at}
      actions={
        <div className="flex items-center gap-2">
          {inv.trace_id && onOpenTrace && (
            <Button size="sm" variant="secondary" icon={GitBranchIcon} onClick={() => onOpenTrace(inv.trace_id!)}>
              {t("obs.viewTrace")}
            </Button>
          )}
          <CopyChip value={JSON.stringify(inv, null, 2)} label={t("common.copy")} />
        </div>
      }
      footer={
        <>
          <span />
          <Button type="button" variant="secondary" onClick={onClose}>
            {t("common.close")}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-5">
        <Facts
          items={[
            [t("obs.worker"), <Mono key="s">{inv.script_name}</Mono>],
            [
              t("obs.outcome"),
              <Badge key="o" variant={inv.has_exception || inv.outcome !== "ok" ? "error" : "success"}>
                {inv.outcome}
              </Badge>,
            ],
            [t("common.status"), inv.status != null ? String(inv.status) : "—"],
            [t("obs.duration"), `${inv.duration_ms} ms`],
            [t("obs.invocationId"), <Mono key="id" className="text-xs">{inv.id}</Mono>],
            ...(inv.trace_id
              ? [[t("obs.traceId"), <Mono key="tr" className="text-xs">{inv.trace_id}</Mono>] as [string, React.ReactNode]]
              : []),
          ]}
        />

        {inv.exceptions_json.length > 0 && (
          <div className="flex flex-col gap-2">
            <span className="text-sm font-medium text-kumo-danger">{t("logs.exceptions")}</span>
            <pre className="max-h-60 overflow-auto rounded-lg border border-kumo-danger/40 bg-kumo-danger/5 p-3 font-mono text-xs text-kumo-danger">
              {inv.exceptions_json
                .map((x) => `${x.name ?? "Error"}: ${x.message ?? ""}${x.stack ? `\n${x.stack}` : ""}`)
                .join("\n\n")}
            </pre>
          </div>
        )}

        {inv.logs_json.length > 0 && (
          <div className="flex flex-col gap-2">
            <span className="text-sm font-medium">{t("logs.consoleOutput")}</span>
            <div className="flex flex-col gap-1.5 rounded-lg border border-kumo-hairline bg-kumo-canvas p-3 font-mono text-xs">
              {inv.logs_json.map((l, idx) => (
                <div key={idx} className="flex items-start gap-2">
                  <Badge variant={l.level === "error" ? "error" : l.level === "warn" ? "warning" : "neutral"}>
                    {l.level ?? "log"}
                  </Badge>
                  <span className="break-all">
                    {(l.message ?? []).map((m) => (typeof m === "string" ? m : JSON.stringify(m))).join(" ")}
                  </span>
                </div>
              ))}
            </div>
          </div>
        )}

        <div className="flex flex-col gap-2">
          <span className="text-sm font-medium">{t("obs.requestMeta")}</span>
          <pre className="max-h-60 overflow-auto rounded-lg border border-kumo-hairline bg-kumo-canvas p-3 font-mono text-xs">
            {JSON.stringify(inv.request_meta, null, 2)}
          </pre>
        </div>
      </div>
    </Drawer>
  );
}

// ---- Tab: Query Builder (Logs & Calculations) ----

export function QueryBuilderTab({ onOpenTrace }: { onOpenTrace: (traceId: string) => void }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const scripts = useAccountQuery<Script[]>(["scripts"], "/workers/scripts");
  const savedQueries = useAccountQuery<SavedObservabilityQuery[]>(
    ["obs-saved-queries"],
    "/workers/observability/queries",
  );

  const [range, setRange] = useState<string>("24h");
  const [view, setView] = useState<"invocations" | "calculations">("invocations");
  const [groupBy, setGroupBy] = useState<"hour" | "script" | "status" | "outcome">("hour");
  const [script, setScript] = useState<string>("all");
  const [statusClass, setStatusClass] = useState<string>("all");
  const [outcome, setOutcome] = useState<string>("all");
  const [search, setSearch] = useState<string>("");
  const [onlyErrors, setOnlyErrors] = useState(false);

  const [selected, setSelected] = useState<WorkerInvocationLog>();
  const [saveDialog, setSaveDialog] = useState(false);
  const [saveName, setSaveName] = useState("");

  const query = useQuery<TelemetryQueryResult>({
    queryKey: ["obs-telemetry", range, view, groupBy, script, statusClass, outcome, search, onlyErrors],
    queryFn: () => {
      const ms = RANGE_OPTIONS.find((r) => r.value === range)?.ms ?? 24 * 3600_000;
      const now = Date.now();
      return call<TelemetryQueryResult>("/workers/observability/telemetry/query", {
        method: "POST",
        json: {
          from_ms: now - ms,
          to_ms: now + 60_000,
          view,
          group_by: groupBy,
          script: script === "all" ? undefined : script,
          status_class: statusClass === "all" ? undefined : statusClass,
          outcome: outcome === "all" ? undefined : outcome,
          search: search.trim() || undefined,
          has_exception: onlyErrors ? true : undefined,
          limit: 100,
        },
      });
    },
  });
  const result = query.data;
  const loading = query.isFetching;

  const saveQuery = useChange(
    () =>
      call("/workers/observability/queries", {
        method: "POST",
        json: {
          name: saveName.trim(),
          query: { range, view, groupBy, script, statusClass, outcome, search, onlyErrors },
        },
      }),
    {
      done: t("obs.querySaved"),
      invalidate: [["obs-saved-queries"]],
    },
  );

  const deleteSaved = useChange(
    (id: string) => call(`/workers/observability/queries/${id}`, { method: "DELETE" }),
    { done: t("obs.queryDeleted"), invalidate: [["obs-saved-queries"]] },
  );

  const applySaved = (q: Record<string, unknown>) => {
    if (typeof q.range === "string") setRange(q.range);
    if (q.view === "invocations" || q.view === "calculations") setView(q.view);
    if (q.groupBy === "hour" || q.groupBy === "script" || q.groupBy === "status" || q.groupBy === "outcome") {
      setGroupBy(q.groupBy);
    }
    if (typeof q.script === "string") setScript(q.script);
    if (typeof q.statusClass === "string") setStatusClass(q.statusClass);
    if (typeof q.outcome === "string") setOutcome(q.outcome);
    if (typeof q.search === "string") setSearch(q.search);
    if (typeof q.onlyErrors === "boolean") setOnlyErrors(q.onlyErrors);
  };

  const maxCount = Math.max(1, ...(result?.calculations.map((c) => c.count) ?? [1]));

  return (
    <div className="flex flex-col gap-4">
      <Section
        title={t("obs.queryBuilderTitle")}
        description={t("obs.queryBuilderHelp")}
        count={result?.total}
        actions={
          <div className="flex items-center gap-2">
            <Button size="sm" variant="secondary" icon={BookmarkSimpleIcon} onClick={() => setSaveDialog(true)}>
              {t("obs.saveQuery")}
            </Button>
            <Button size="sm" icon={ArrowsClockwiseIcon} loading={loading} onClick={() => void query.refetch()}>
              {t("obs.runQuery")}
            </Button>
          </div>
        }
        toolbar={
          <div className="flex w-full flex-col gap-2.5">
            <div className="flex flex-wrap items-center gap-2">
              <SearchField
                value={search}
                onChange={setSearch}
                placeholder={t("obs.searchPlaceholder")}
                className="min-w-52 max-w-none flex-1"
              />
              <div
                role="group"
                aria-label={t("obs.timeframe")}
                className="inline-flex items-center rounded-lg border border-kumo-line bg-kumo-canvas p-0.5"
              >
                {RANGE_OPTIONS.map((r) => (
                  <button
                    key={r.value}
                    type="button"
                    onClick={() => setRange(r.value)}
                    className={`rounded-md px-2.5 py-1 text-xs font-medium transition-colors ${
                      range === r.value
                        ? "bg-kumo-base text-kumo-default shadow-xs"
                        : "text-kumo-subtle hover:text-kumo-default"
                    }`}
                  >
                    {r.value}
                  </button>
                ))}
              </div>
              <Switch label={t("obs.onlyExceptions")} checked={onlyErrors} onCheckedChange={setOnlyErrors} />
            </div>

            <div className="flex flex-wrap items-center gap-2">
              <div className="w-36">
                <Select
                  aria-label={t("obs.view")}
                  className="w-full"
                  value={view}
                  onValueChange={(v) => setView(v as "invocations" | "calculations")}
                  items={{
                    invocations: t("obs.views.invocations"),
                    calculations: t("obs.views.calculations"),
                  }}
                >
                  <Select.Option value="invocations">{t("obs.views.invocations")}</Select.Option>
                  <Select.Option value="calculations">{t("obs.views.calculations")}</Select.Option>
                </Select>
              </div>
              {view === "calculations" && (
                <div className="w-36">
                  <Select
                    aria-label={t("obs.groupBy")}
                    className="w-full"
                    value={groupBy}
                    onValueChange={(v) => setGroupBy(v as "hour" | "script" | "status" | "outcome")}
                    items={{
                      hour: t("obs.groups.hour"),
                      script: t("obs.groups.script"),
                      status: t("obs.groups.status"),
                      outcome: t("obs.groups.outcome"),
                    }}
                  >
                    <Select.Option value="hour">{t("obs.groups.hour")}</Select.Option>
                    <Select.Option value="script">{t("obs.groups.script")}</Select.Option>
                    <Select.Option value="status">{t("obs.groups.status")}</Select.Option>
                    <Select.Option value="outcome">{t("obs.groups.outcome")}</Select.Option>
                  </Select>
                </div>
              )}
              <div className="w-44">
                <Select
                  aria-label={t("obs.worker")}
                  className="w-full"
                  value={script}
                  onValueChange={(v) => setScript(String(v))}
                  items={{
                    all: t("obs.allWorkers"),
                    ...Object.fromEntries((scripts.data ?? []).map((s) => [s.id, s.id])),
                  }}
                >
                  <Select.Option value="all">{t("obs.allWorkers")}</Select.Option>
                  {(scripts.data ?? []).map((s) => (
                    <Select.Option key={s.id} value={s.id}>
                      {s.id}
                    </Select.Option>
                  ))}
                </Select>
              </div>
              <div className="w-36">
                <Select
                  aria-label={t("common.status")}
                  className="w-full"
                  value={statusClass}
                  onValueChange={(v) => setStatusClass(String(v))}
                  items={{ all: t("obs.allStatuses"), "2xx": "2xx", "3xx": "3xx", "4xx": "4xx", "5xx": "5xx" }}
                >
                  <Select.Option value="all">{t("obs.allStatuses")}</Select.Option>
                  {(["2xx", "3xx", "4xx", "5xx"] as const).map((cls) => (
                    <Select.Option key={cls} value={cls}>
                      {cls}
                    </Select.Option>
                  ))}
                </Select>
              </div>
              <div className="w-36">
                <Select
                  aria-label={t("obs.outcome")}
                  className="w-full"
                  value={outcome}
                  onValueChange={(v) => setOutcome(String(v))}
                  items={{ all: t("obs.allOutcomes"), ok: "ok", exception: "exception", canceled: "canceled" }}
                >
                  <Select.Option value="all">{t("obs.allOutcomes")}</Select.Option>
                  {(["ok", "exception", "canceled"] as const).map((o) => (
                    <Select.Option key={o} value={o}>
                      {o}
                    </Select.Option>
                  ))}
                </Select>
              </div>
            </div>

            {savedQueries.data && savedQueries.data.length > 0 && (
              <div className="flex flex-wrap items-center gap-1.5 border-t border-kumo-hairline pt-2 text-xs">
                <span className="text-kumo-subtle">{t("obs.savedQueries")}:</span>
                {savedQueries.data.map((sq) => (
                  <span
                    key={sq.id}
                    className="inline-flex items-center gap-1 rounded-full border border-kumo-line bg-kumo-canvas px-2.5 py-0.5"
                  >
                    <button
                      type="button"
                      className="font-medium hover:text-kumo-brand"
                      onClick={() => applySaved(sq.query_json)}
                    >
                      {sq.name}
                    </button>
                    <button
                      type="button"
                      aria-label={t("common.delete")}
                      className="text-kumo-subtle hover:text-kumo-danger"
                      onClick={() => deleteSaved.mutate(sq.id)}
                    >
                      {"×"}
                    </button>
                  </span>
                ))}
              </div>
            )}
          </div>
        }
        flush
      >
        {view === "calculations" ? (
          !result || result.calculations.length === 0 ? (
            <EmptyState icon={<MagnifyingGlassIcon size={32} />} title={t("obs.noLogs")} description={t("obs.noLogsHelp")} />
          ) : (
            <Table>
              <Table.Header>
                <Table.Row>
                  <Table.Head>{t("obs.group")}</Table.Head>
                  <Table.Head>{t("obs.count")}</Table.Head>
                  <Table.Head>{t("logs.errors")}</Table.Head>
                  <Table.Head>{"Avg"}</Table.Head>
                  <Table.Head>{"p50"}</Table.Head>
                  <Table.Head>{"p95"}</Table.Head>
                  <Table.Head>{"p99"}</Table.Head>
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {result.calculations.map((b) => (
                  <Table.Row key={b.group}>
                    <Table.Cell>
                      <Mono className="text-xs">{b.group}</Mono>
                    </Table.Cell>
                    <Table.Cell>
                      <div className="flex items-center gap-2">
                        <span className="w-14 text-right font-mono text-xs tabular-nums">{b.count}</span>
                        <div className="h-2 w-28 overflow-hidden rounded-full bg-kumo-tint">
                          <div
                            className="h-full rounded-full bg-kumo-brand"
                            style={{ width: `${Math.max(4, Math.round((b.count / maxCount) * 100))}%` }}
                          />
                        </div>
                      </div>
                    </Table.Cell>
                    <Table.Cell>
                      <Badge variant={b.errors > 0 ? "error" : "neutral"}>{b.errors}</Badge>
                    </Table.Cell>
                    <Table.Cell className="font-mono text-xs tabular-nums">{`${b.avg_duration_ms.toFixed(1)} ms`}</Table.Cell>
                    <Table.Cell className="font-mono text-xs tabular-nums">{`${b.p50_duration_ms.toFixed(1)} ms`}</Table.Cell>
                    <Table.Cell className="font-mono text-xs tabular-nums">{`${b.p95_duration_ms.toFixed(1)} ms`}</Table.Cell>
                    <Table.Cell className="font-mono text-xs tabular-nums">{`${b.p99_duration_ms.toFixed(1)} ms`}</Table.Cell>
                  </Table.Row>
                ))}
              </Table.Body>
            </Table>
          )
        ) : !result || result.invocations.length === 0 ? (
          <EmptyState icon={<MagnifyingGlassIcon size={32} />} title={t("obs.noLogs")} description={t("obs.noLogsHelp")} />
        ) : (
          <Table>
            <Table.Header>
              <Table.Row>
                <Table.Head>{t("obs.time")}</Table.Head>
                <Table.Head>{t("obs.worker")}</Table.Head>
                <Table.Head>{t("obs.request")}</Table.Head>
                <Table.Head>{t("common.status")}</Table.Head>
                <Table.Head>{t("obs.outcome")}</Table.Head>
                <Table.Head>{t("obs.duration")}</Table.Head>
              </Table.Row>
            </Table.Header>
            <Table.Body>
              {result.invocations.map((inv) => (
                <Table.Row key={inv.id} className="cursor-pointer" onClick={() => setSelected(inv)}>
                  <Table.Cell className="whitespace-nowrap text-xs">
                    <Time value={inv.occurred_at} />
                  </Table.Cell>
                  <Table.Cell>
                    <Mono className="text-xs font-medium">{inv.script_name}</Mono>
                  </Table.Cell>
                  <Table.Cell>
                    <div className="flex flex-col gap-0.5">
                      <div className="flex items-center gap-1.5">
                        <Badge variant="neutral">{inv.method ?? inv.event_type}</Badge>
                        <Mono className="max-w-xs truncate text-xs">{inv.path ?? ""}</Mono>
                      </div>
                      {inv.logs_json.length > 0 && (
                        <span className="truncate text-xs text-kumo-subtle">
                          {`${inv.logs_json.length} logs`}
                        </span>
                      )}
                    </div>
                  </Table.Cell>
                  <Table.Cell>
                    <Badge
                      variant={
                        inv.status && inv.status >= 500
                          ? "error"
                          : inv.status && inv.status >= 400
                            ? "warning"
                            : "neutral"
                      }
                    >
                      {inv.status ?? "—"}
                    </Badge>
                  </Table.Cell>
                  <Table.Cell>
                    <Badge variant={inv.has_exception || inv.outcome !== "ok" ? "error" : "success"}>
                      {inv.outcome}
                    </Badge>
                  </Table.Cell>
                  <Table.Cell className="whitespace-nowrap font-mono text-xs tabular-nums">{`${inv.duration_ms} ms`}</Table.Cell>
                </Table.Row>
              ))}
            </Table.Body>
          </Table>
        )}
      </Section>

      {selected && (
        <InvocationDrawer inv={selected} onClose={() => setSelected(undefined)} onOpenTrace={onOpenTrace} />
      )}

      {saveDialog && (
        <FormDialog
          open
          onOpenChange={(o) => !o && setSaveDialog(false)}
          title={t("obs.saveQuery")}
          submitLabel={t("common.save")}
          disabled={!saveName.trim()}
          onSubmit={async () => {
            await saveQuery.mutateAsync();
            setSaveName("");
          }}
        >
          <Input
            label={t("common.name")}
            value={saveName}
            onChange={(e) => setSaveName(e.target.value)}
            required
          />
        </FormDialog>
      )}
    </div>
  );
}

// ---- Tab: Distributed Traces + Waterfall Drawer ----

export function TracesTab({
  initialTraceId,
  onClearInitialTrace,
}: {
  initialTraceId?: string;
  onClearInitialTrace?: () => void;
}) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const scripts = useAccountQuery<Script[]>(["scripts"], "/workers/scripts");
  const [script, setScript] = useState("all");
  const [selectedTraceId, setSelectedTraceId] = useState<string | undefined>();
  const activeTraceId = selectedTraceId ?? initialTraceId;

  const queryPath =
    script === "all"
      ? "/workers/observability/traces?limit=100"
      : `/workers/observability/traces?limit=100&script=${encodeURIComponent(script)}`;
  const traces = useAccountQuery<TraceSummary[]>(["obs-traces", script], queryPath);

  const detailQuery = useQuery<TraceDetail>({
    queryKey: ["obs-trace-detail", activeTraceId],
    enabled: Boolean(activeTraceId),
    queryFn: () => call<TraceDetail>(`/workers/observability/traces/${encodeURIComponent(activeTraceId!)}`),
  });
  const traceDetail = detailQuery.data;
  const loadingDetail = detailQuery.isLoading;

  const closeDrawer = () => {
    setSelectedTraceId(undefined);
    onClearInitialTrace?.();
  };

  return (
    <Section
      title={t("obs.tracesTitle")}
      description={t("obs.tracesHelp")}
      count={traces.data?.length}
      actions={
        <div className="flex items-center gap-2">
          <Select
            aria-label={t("obs.worker")}
            value={script}
            onValueChange={(v) => setScript(String(v))}
            items={{
              all: t("obs.allWorkers"),
              ...Object.fromEntries((scripts.data ?? []).map((s) => [s.id, s.id])),
            }}
          >
            <Select.Option value="all">{t("obs.allWorkers")}</Select.Option>
            {(scripts.data ?? []).map((s) => (
              <Select.Option key={s.id} value={s.id}>
                {s.id}
              </Select.Option>
            ))}
          </Select>
          <Button size="sm" variant="secondary" icon={ArrowsClockwiseIcon} onClick={() => traces.refetch()}>
            {t("common.refresh")}
          </Button>
        </div>
      }
      flush
    >
      <Async
        query={traces}
        empty={(list) => list.length === 0}
        emptyState={
          <EmptyState icon={<GitBranchIcon size={32} />} title={t("obs.noTraces")} description={t("obs.noTracesHelp")} />
        }
      >
        {(list) => (
          <Table>
            <Table.Header>
              <Table.Row>
                <Table.Head>{t("obs.time")}</Table.Head>
                <Table.Head>{t("obs.worker")}</Table.Head>
                <Table.Head>{t("obs.operation")}</Table.Head>
                <Table.Head>{t("obs.spans")}</Table.Head>
                <Table.Head>{t("common.status")}</Table.Head>
                <Table.Head>{t("obs.duration")}</Table.Head>
              </Table.Row>
            </Table.Header>
            <Table.Body>
              {list.map((tr) => (
                <Table.Row
                  key={tr.trace_id}
                  className="cursor-pointer hover:bg-kumo-tint"
                  onClick={() => setSelectedTraceId(tr.trace_id)}
                >
                  <Table.Cell className="whitespace-nowrap text-xs">
                    <Time value={tr.occurred_at} />
                  </Table.Cell>
                  <Table.Cell>
                    <Mono className="text-xs">{tr.script_name}</Mono>
                  </Table.Cell>
                  <Table.Cell>
                    <div className="flex flex-col">
                      <Mono className="text-xs">{tr.root_operation}</Mono>
                      <span className="font-mono text-[11px] text-kumo-subtle">{tr.trace_id.slice(0, 16)}…</span>
                    </div>
                  </Table.Cell>
                  <Table.Cell>{tr.span_count}</Table.Cell>
                  <Table.Cell>
                    <Badge variant={tr.status_code === "error" ? "error" : "success"}>{tr.status_code}</Badge>
                  </Table.Cell>
                  <Table.Cell className="whitespace-nowrap font-mono text-xs">
                    {`${(tr.total_duration_us / 1000).toFixed(2)} ms`}
                  </Table.Cell>
                </Table.Row>
              ))}
            </Table.Body>
          </Table>
        )}
      </Async>

      {activeTraceId && (
        <Drawer
          open
          onOpenChange={(o) => !o && closeDrawer()}
          title={t("obs.traceWaterfall")}
          description={activeTraceId}
          actions={<CopyChip value={activeTraceId} label={t("obs.traceId")} />}
          footer={
            <>
              <span />
              <Button type="button" variant="secondary" onClick={closeDrawer}>
                {t("common.close")}
              </Button>
            </>
          }
        >
          {loadingDetail || !traceDetail ? (
            <p className="text-sm text-kumo-subtle">{t("common.loading")}</p>
          ) : traceDetail.spans.length === 0 ? (
            <EmptyState title={t("obs.noTraces")} description={t("obs.noTracesHelp")} />
          ) : (
            <TraceWaterfall detail={traceDetail} />
          )}
        </Drawer>
      )}
    </Section>
  );
}

function TraceWaterfall({ detail }: { detail: TraceDetail }) {
  const { t } = useTranslation();
  const minStart = Math.min(...detail.spans.map((s) => s.start_time_us));
  const maxEnd = Math.max(...detail.spans.map((s) => s.start_time_us + Math.max(1, s.duration_us)));
  const totalUs = Math.max(1, maxEnd - minStart);

  return (
    <div className="flex flex-col gap-5">
      <div className="flex items-center justify-between rounded-md border border-kumo-hairline bg-kumo-canvas px-3 py-1.5 font-mono text-[11px] text-kumo-subtle tabular-nums">
        <span>{"0 ms"}</span>
        <span>{`${(totalUs / 2000).toFixed(2)} ms`}</span>
        <span>{`${(totalUs / 1000).toFixed(2)} ms`}</span>
      </div>
      <div className="flex flex-col gap-2">
        {detail.spans.map((sp) => {
          const leftPct = Math.max(0, Math.min(98, ((sp.start_time_us - minStart) / totalUs) * 100));
          const widthPct = Math.max(2, Math.min(100 - leftPct, (Math.max(1, sp.duration_us) / totalUs) * 100));
          return (
            <div key={sp.span_id} className="rounded-lg border border-kumo-hairline bg-kumo-base p-3">
              <div className="flex items-center justify-between gap-2 text-xs">
                <div className="flex min-w-0 items-center gap-2">
                  <Badge variant={sp.status_code === "error" ? "error" : "info"}>{sp.service_name}</Badge>
                  <Mono className="truncate">{sp.operation}</Mono>
                </div>
                <span className="shrink-0 font-mono text-kumo-subtle tabular-nums">{`${(sp.duration_us / 1000).toFixed(2)} ms`}</span>
              </div>
              <div className="relative mt-2.5 h-2 w-full overflow-hidden rounded-full bg-kumo-tint">
                <div
                  className={
                    sp.status_code === "error"
                      ? "absolute top-0 h-full rounded-full bg-kumo-danger"
                      : "absolute top-0 h-full rounded-full bg-kumo-brand"
                  }
                  style={{ left: `${leftPct}%`, width: `${widthPct}%` }}
                />
              </div>
              {Object.keys(sp.attributes).length > 0 && (
                <div className="mt-1.5 flex flex-wrap gap-1.5 font-mono text-[11px] text-kumo-subtle">
                  {Object.entries(sp.attributes).map(([k, v]) => (
                    <span key={k}>
                      {k}={String(v)}
                    </span>
                  ))}
                </div>
              )}
            </div>
          );
        })}
      </div>

      {detail.invocations.length > 0 && (
        <div className="flex flex-col gap-2">
          <span className="text-sm font-medium">{t("obs.linkedInvocations")}</span>
          {detail.invocations.map((inv) => (
            <div key={inv.id} className="rounded-lg border border-kumo-hairline bg-kumo-canvas p-3 text-xs">
              <div className="flex items-center justify-between">
                <Mono>
                  {inv.script_name}: {inv.method ?? inv.event_type} {inv.path ?? ""}
                </Mono>
                <Badge variant={inv.has_exception ? "error" : "success"}>{inv.outcome}</Badge>
              </div>
              {inv.logs_json.map((l, i) => (
                <div key={i} className="mt-1 font-mono text-kumo-subtle">
                  [{l.level ?? "log"}] {(l.message ?? []).map((m) => (typeof m === "string" ? m : JSON.stringify(m))).join(" ")}
                </div>
              ))}
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

// ---- Tab: Automatic Error Clustering (Issues) ----

export function IssuesTab() {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [statusFilter, setStatusFilter] = useState<string>("open");
  const [selected, setSelected] = useState<WorkerIssue>();

  const issues = useAccountQuery<WorkerIssue[]>(
    ["obs-issues", statusFilter],
    `/workers/observability/issues?status=${encodeURIComponent(statusFilter)}&limit=100`,
  );

  const setStatus = useChange(
    ({ id, status }: { id: string; status: "open" | "resolved" | "ignored" }) =>
      call(`/workers/observability/issues/${id}`, { method: "PATCH", json: { status } }),
    { done: t("obs.issueUpdated"), invalidate: [["obs-issues"]] },
  );

  return (
    <Section
      title={t("obs.issuesTitle")}
      description={t("obs.issuesHelp")}
      count={issues.data?.length}
      actions={
        <Select
          aria-label={t("common.status")}
          value={statusFilter}
          onValueChange={(v) => setStatusFilter(String(v))}
          items={{
            open: t("obs.issueStates.open"),
            resolved: t("obs.issueStates.resolved"),
            ignored: t("obs.issueStates.ignored"),
            all: t("logs.all"),
          }}
        >
          <Select.Option value="open">{t("obs.issueStates.open")}</Select.Option>
          <Select.Option value="resolved">{t("obs.issueStates.resolved")}</Select.Option>
          <Select.Option value="ignored">{t("obs.issueStates.ignored")}</Select.Option>
          <Select.Option value="all">{t("logs.all")}</Select.Option>
        </Select>
      }
      flush
    >
      <Async
        query={issues}
        empty={(list) => list.length === 0}
        emptyState={<EmptyState icon={<BugIcon size={32} />} title={t("obs.noIssues")} description={t("obs.noIssuesHelp")} />}
      >
        {(list) => (
          <Table>
            <Table.Header>
              <Table.Row>
                <Table.Head>{t("obs.exception")}</Table.Head>
                <Table.Head>{t("obs.worker")}</Table.Head>
                <Table.Head>{t("obs.occurrences")}</Table.Head>
                <Table.Head>{t("obs.lastSeen")}</Table.Head>
                <Table.Head>{t("common.status")}</Table.Head>
                <Table.Head />
              </Table.Row>
            </Table.Header>
            <Table.Body>
              {list.map((iss) => (
                <Table.Row key={iss.id} className="cursor-pointer hover:bg-kumo-tint" onClick={() => setSelected(iss)}>
                  <Table.Cell>
                    <div className="flex flex-col gap-0.5">
                      <span className="font-medium text-kumo-danger">{iss.exception_name}</span>
                      <span className="max-w-md truncate font-mono text-xs text-kumo-subtle">{iss.message_sample}</span>
                    </div>
                  </Table.Cell>
                  <Table.Cell>
                    <Mono className="text-xs">{iss.script_name}</Mono>
                  </Table.Cell>
                  <Table.Cell className="font-mono text-xs">{iss.occurrences}</Table.Cell>
                  <Table.Cell className="whitespace-nowrap text-xs">
                    <Time value={iss.last_seen_at} />
                  </Table.Cell>
                  <Table.Cell>
                    <Badge
                      variant={
                        iss.status === "open" ? "error" : iss.status === "resolved" ? "success" : "neutral"
                      }
                    >
                      {t(`obs.issueStates.${iss.status}`)}
                    </Badge>
                  </Table.Cell>
                  <Table.Cell className="w-px text-right whitespace-nowrap" onClick={(e) => e.stopPropagation()}>
                    <div className="flex items-center justify-end gap-1">
                      {iss.status !== "resolved" && (
                        <Button
                          size="sm"
                          variant="secondary"
                          icon={CheckCircleIcon}
                          onClick={() => setStatus.mutate({ id: iss.id, status: "resolved" })}
                        >
                          {t("obs.resolve")}
                        </Button>
                      )}
                      {iss.status !== "ignored" && (
                        <Button
                          size="sm"
                          variant="ghost"
                          icon={EyeSlashIcon}
                          onClick={() => setStatus.mutate({ id: iss.id, status: "ignored" })}
                        >
                          {t("obs.ignore")}
                        </Button>
                      )}
                    </div>
                  </Table.Cell>
                </Table.Row>
              ))}
            </Table.Body>
          </Table>
        )}
      </Async>

      {selected && (
        <Drawer
          open
          onOpenChange={(o) => !o && setSelected(undefined)}
          title={`${selected.exception_name} (${selected.script_name})`}
          description={selected.last_seen_at}
          footer={
            <>
              <div className="flex gap-2">
                {selected.status !== "resolved" && (
                  <Button
                    size="sm"
                    onClick={() => {
                      setStatus.mutate({ id: selected.id, status: "resolved" });
                      setSelected(undefined);
                    }}
                  >
                    {t("obs.resolve")}
                  </Button>
                )}
                {selected.status !== "open" && (
                  <Button
                    size="sm"
                    variant="secondary"
                    onClick={() => {
                      setStatus.mutate({ id: selected.id, status: "open" });
                      setSelected(undefined);
                    }}
                  >
                    {t("obs.reopen")}
                  </Button>
                )}
              </div>
              <Button type="button" variant="secondary" onClick={() => setSelected(undefined)}>
                {t("common.close")}
              </Button>
            </>
          }
        >
          <div className="flex flex-col gap-4">
            <Facts
              items={[
                [t("obs.worker"), <Mono key="w">{selected.script_name}</Mono>],
                [t("obs.occurrences"), String(selected.occurrences)],
                [t("obs.firstSeen"), <Time key="fs" value={selected.first_seen_at} />],
                [t("obs.lastSeen"), <Time key="ls" value={selected.last_seen_at} />],
              ]}
            />
            <div className="flex flex-col gap-2">
              <span className="text-sm font-medium">{t("obs.stackSample")}</span>
              <pre className="max-h-96 overflow-auto rounded-lg border border-kumo-danger/40 bg-kumo-danger/5 p-3 font-mono text-xs text-kumo-danger">
                {selected.stack_sample ?? selected.message_sample}
              </pre>
            </div>
          </div>
        </Drawer>
      )}
    </Section>
  );
}

// ---- Tab: OpenTelemetry (OTLP) Destinations ----

export function DestinationsTab() {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const dests = useAccountQuery<ObservabilityDestination[]>(
    ["obs-destinations"],
    "/workers/observability/destinations",
  );
  const [editing, setEditing] = useState<ObservabilityDestination | "new">();
  const [deleting, setDeleting] = useState<ObservabilityDestination>();
  const [testingSlug, setTestingSlug] = useState<string>();

  const remove = useChange(
    (slug: string) => call(`/workers/observability/destinations/${encodeURIComponent(slug)}`, { method: "DELETE" }),
    { done: t("obs.destDeleted"), invalidate: [["obs-destinations"]], silentError: true },
  );

  const testDest = async (d: ObservabilityDestination) => {
    setTestingSlug(d.slug);
    try {
      const res = await call<{ ok: boolean; error?: string }>(
        `/workers/observability/destinations/${encodeURIComponent(d.slug)}/test`,
        { method: "POST" },
      );
      if (res.ok) notifyDone(t("obs.destTestOk"));
      else notifyFailed(new Error(res.error ?? "OTLP export failed"), t);
      dests.refetch();
    } catch (e) {
      notifyFailed(e, t);
    } finally {
      setTestingSlug(undefined);
    }
  };

  return (
    <Section
      title={t("obs.destsTitle")}
      description={t("obs.destsHelp")}
      count={dests.data?.length}
      actions={
        <Button size="sm" icon={PlusIcon} onClick={() => setEditing("new")}>
          {t("obs.addDest")}
        </Button>
      }
      flush
    >
      <Async
        query={dests}
        empty={(list) => list.length === 0}
        emptyState={
          <EmptyState
            title={t("obs.noDests")}
            description={t("obs.noDestsHelp")}
            action={
              <Button icon={PlusIcon} onClick={() => setEditing("new")}>
                {t("obs.addDest")}
              </Button>
            }
          />
        }
      >
        {(list) => (
          <Table>
            <Table.Header>
              <Table.Row>
                <Table.Head>{"Slug"}</Table.Head>
                <Table.Head>{t("obs.signals")}</Table.Head>
                <Table.Head>{t("obs.endpoint")}</Table.Head>
                <Table.Head>{t("obs.pushed")}</Table.Head>
                <Table.Head>{t("common.status")}</Table.Head>
                <Table.Head />
              </Table.Row>
            </Table.Header>
            <Table.Body>
              {list.map((d) => (
                <Table.Row key={d.id}>
                  <Table.Cell>
                    <Mono className="font-medium">{d.slug}</Mono>
                  </Table.Cell>
                  <Table.Cell>
                    <div className="flex gap-1">
                      {d.signals.map((s) => (
                        <Badge key={s} variant="info">
                          {s}
                        </Badge>
                      ))}
                    </div>
                  </Table.Cell>
                  <Table.Cell>
                    <div className="flex flex-col gap-0.5">
                      <Mono className="text-xs">{d.endpoint}</Mono>
                      {d.last_error && <span className="text-xs text-kumo-danger">{d.last_error}</span>}
                    </div>
                  </Table.Cell>
                  <Table.Cell className="whitespace-nowrap text-xs">
                    <div className="flex flex-col">
                      <span>{d.delivered_count}</span>
                      {d.last_success_at && <Time value={d.last_success_at} />}
                    </div>
                  </Table.Cell>
                  <Table.Cell>
                    <Badge variant={d.enabled ? "success" : "neutral"} appearance="dot">
                      {d.enabled ? t("edge.enabled") : t("edge.disabled")}
                    </Badge>
                  </Table.Cell>
                  <Table.Cell className="w-px text-right whitespace-nowrap">
                    <div className="flex items-center justify-end gap-1">
                      <Button
                        size="sm"
                        variant="secondary"
                        loading={testingSlug === d.slug}
                        onClick={() => void testDest(d)}
                      >
                        {t("obs.testSend")}
                      </Button>
                      <Button
                        size="sm"
                        variant="ghost"
                        shape="square"
                        aria-label={t("common.edit")}
                        onClick={() => setEditing(d)}
                      >
                        <PencilSimpleIcon size={16} />
                      </Button>
                      <Button
                        size="sm"
                        variant="ghost"
                        shape="square"
                        aria-label={t("common.delete")}
                        onClick={() => setDeleting(d)}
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

      {editing && (
        <DestinationDialog
          initial={editing === "new" ? undefined : editing}
          onClose={() => setEditing(undefined)}
        />
      )}
      <ConfirmDelete
        open={deleting !== undefined}
        onOpenChange={(o) => !o && setDeleting(undefined)}
        kind="OTLP Destination"
        name={deleting?.slug ?? ""}
        onConfirm={async () => {
          await remove.mutateAsync(deleting!.slug);
        }}
      />
    </Section>
  );
}

function DestinationDialog({
  initial,
  onClose,
}: {
  initial?: ObservabilityDestination;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [slug, setSlug] = useState(initial?.slug ?? "");
  const [endpoint, setEndpoint] = useState(initial?.endpoint ?? "");
  const [logsSig, setLogsSig] = useState(initial ? initial.signals.includes("logs") : true);
  const [tracesSig, setTracesSig] = useState(initial ? initial.signals.includes("traces") : true);
  const [headersJson, setHeadersJson] = useState("");
  const [enabled, setEnabled] = useState(initial?.enabled ?? true);

  const save = useChange(
    () => {
      const signals: string[] = [];
      if (logsSig) signals.push("logs");
      if (tracesSig) signals.push("traces");
      let headers: Record<string, string> | undefined;
      if (headersJson.trim()) {
        headers = JSON.parse(headersJson) as Record<string, string>;
      }
      const body = { slug: slug.trim(), kind: "otlp", protocol: "http/json", endpoint: endpoint.trim(), signals, headers, enabled };
      return initial
        ? call(`/workers/observability/destinations/${encodeURIComponent(initial.slug)}`, { method: "PATCH", json: body })
        : call("/workers/observability/destinations", { method: "POST", json: body });
    },
    { done: t("obs.destSaved"), invalidate: [["obs-destinations"]] },
  );

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={initial ? t("obs.editDest") : t("obs.addDest")}
      description={t("obs.destDialogHelp")}
      submitLabel={t("common.save")}
      disabled={!slug.trim() || !endpoint.trim() || (!logsSig && !tracesSig)}
      onSubmit={async () => {
        await save.mutateAsync();
      }}
    >
      <div className="flex flex-col gap-3">
        <Input
          label="Slug"
          placeholder="grafana-otlp"
          value={slug}
          onChange={(e) => setSlug(e.target.value)}
          disabled={Boolean(initial)}
          required
        />
        <Input
          label={t("obs.endpoint")}
          placeholder="https://otlp-gateway.example.com/otlp"
          value={endpoint}
          onChange={(e) => setEndpoint(e.target.value)}
          required
        />
        <div className="flex gap-4">
          <Switch label="Logs (/v1/logs)" checked={logsSig} onCheckedChange={setLogsSig} />
          <Switch label="Traces (/v1/traces)" checked={tracesSig} onCheckedChange={setTracesSig} />
        </div>
        <InputArea
          label={t("obs.otlpHeaders")}
          placeholder={initial?.has_headers ? t("obs.keepSecret") : '{"Authorization": "Bearer ..."}'}
          value={headersJson}
          onValueChange={setHeadersJson}
          rows={3}
        />
        <Switch label={t("edge.enabled")} checked={enabled} onCheckedChange={setEnabled} />
      </div>
    </FormDialog>
  );
}
