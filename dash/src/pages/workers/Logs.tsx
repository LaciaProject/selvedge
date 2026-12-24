import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { Input } from "@cloudflare/kumo/components/input";
import { Select } from "@cloudflare/kumo/components/select";
import { Table } from "@cloudflare/kumo/components/table";
import { ArrowsClockwiseIcon, CaretRightIcon, ClockCounterClockwiseIcon, PauseIcon, PlayIcon, TrashIcon } from "@phosphor-icons/react";
import { useQuery } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { Drawer } from "../../components/Drawer";
import { CopyChip, EmptyState, Facts, Mono, SearchField, Section, Time } from "../../components/ui";
import { errorText } from "../../lib/errors";
import { useFormat } from "../../lib/format";
import { useAccount, useAccountApi } from "../../lib/hooks";
import { eventText, isError, type TailEvent } from "../../lib/tail";
import type { TailSession, TelemetryQueryResult, WorkerInvocationLog } from "../../lib/types";
import { InvocationDrawer } from "../WorkersObservabilityTabs";

const KEEP = 1000;
const METHODS = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];
type Status = "all" | "ok" | "error";

export function Logs({ script }: { script: string }) {
  const { t } = useTranslation();
  const [mode, setMode] = useState<"live" | "history">("live");

  return (
    <div className="flex flex-col gap-4">
      <div className="flex items-center gap-2">
        <Button
          size="sm"
          variant={mode === "live" ? "primary" : "secondary"}
          icon={PlayIcon}
          onClick={() => setMode("live")}
        >
          {t("obs.liveTail")}
        </Button>
        <Button
          size="sm"
          variant={mode === "history" ? "primary" : "secondary"}
          icon={ClockCounterClockwiseIcon}
          onClick={() => setMode("history")}
        >
          {t("obs.historyLogs")}
        </Button>
      </div>
      {mode === "live" ? <LiveTailLogs script={script} /> : <HistoryLogs script={script} />}
    </div>
  );
}

function HistoryLogs({ script }: { script: string }) {
  const { t } = useTranslation();
  const account = useAccount();
  const navigate = useNavigate();
  const { call } = useAccountApi();
  const [range, setRange] = useState("24h");
  const [search, setSearch] = useState("");
  const [outcome, setOutcome] = useState("all");
  const [selected, setSelected] = useState<WorkerInvocationLog>();

  const historyQuery = useQuery<TelemetryQueryResult>({
    queryKey: ["worker-history-logs", script, range, outcome, search],
    queryFn: () => {
      const hours = range === "1h" ? 1 : range === "6h" ? 6 : range === "7d" ? 168 : 24;
      const now = Date.now();
      return call<TelemetryQueryResult>("/workers/observability/telemetry/query", {
        method: "POST",
        json: {
          from_ms: now - hours * 3600_000,
          to_ms: now + 60_000,
          view: "invocations",
          script,
          outcome: outcome === "all" ? undefined : outcome,
          search: search.trim() || undefined,
          limit: 100,
        },
      });
    },
  });
  const rows = historyQuery.data?.invocations ?? [];
  const total = historyQuery.data?.total ?? 0;

  return (
    <Section
      title={t("obs.historyLogs")}
      description={t("obs.historyLogsHelp")}
      count={total}
      actions={
        <Button
          size="sm"
          variant="secondary"
          icon={ArrowsClockwiseIcon}
          loading={historyQuery.isFetching}
          onClick={() => void historyQuery.refetch()}
        >
          {t("common.refresh")}
        </Button>
      }
      toolbar={
        <div className="flex w-full flex-wrap items-center gap-2">
          <SearchField
            value={search}
            onChange={setSearch}
            placeholder={t("obs.searchPlaceholder")}
            className="min-w-48 max-w-none flex-1"
          />
          <div
            role="group"
            aria-label={t("obs.timeframe")}
            className="inline-flex items-center rounded-lg border border-kumo-line bg-kumo-canvas p-0.5"
          >
            {(["1h", "6h", "24h", "7d"] as const).map((r) => (
              <button
                key={r}
                type="button"
                onClick={() => setRange(r)}
                className={`rounded-md px-2.5 py-1 text-xs font-medium transition-colors ${
                  range === r
                    ? "bg-kumo-base text-kumo-default shadow-xs"
                    : "text-kumo-subtle hover:text-kumo-default"
                }`}
              >
                {r}
              </button>
            ))}
          </div>
          <div className="w-36">
            <Select
              aria-label={t("obs.outcome")}
              className="w-full"
              value={outcome}
              onValueChange={(v) => setOutcome(String(v))}
              items={{ all: t("obs.allOutcomes"), ok: "ok", exception: "exception" }}
            >
              <Select.Option value="all">{t("obs.allOutcomes")}</Select.Option>
              {(["ok", "exception"] as const).map((o) => (
                <Select.Option key={o} value={o}>
                  {o}
                </Select.Option>
              ))}
            </Select>
          </div>
        </div>
      }
      flush
    >
      {rows.length === 0 ? (
        <EmptyState title={t("obs.noLogs")} description={t("obs.noLogsHelp")} />
      ) : (
        <Table>
          <Table.Header>
            <Table.Row>
              <Table.Head>{t("obs.time")}</Table.Head>
              <Table.Head>{t("obs.request")}</Table.Head>
              <Table.Head>{t("common.status")}</Table.Head>
              <Table.Head>{t("obs.outcome")}</Table.Head>
              <Table.Head>{t("obs.duration")}</Table.Head>
            </Table.Row>
          </Table.Header>
          <Table.Body>
            {rows.map((inv) => (
              <Table.Row key={inv.id} className="cursor-pointer" onClick={() => setSelected(inv)}>
                <Table.Cell className="whitespace-nowrap text-xs">
                  <Time value={inv.occurred_at} />
                </Table.Cell>
                <Table.Cell>
                  <div className="flex items-center gap-1.5">
                    <Badge variant="neutral">{inv.method ?? inv.event_type}</Badge>
                    <Mono className="max-w-xs truncate text-xs">{inv.path ?? ""}</Mono>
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
      {selected && (
        <InvocationDrawer
          inv={selected}
          onClose={() => setSelected(undefined)}
          onOpenTrace={(traceId) =>
            navigate({
              to: `/accounts/${account}/observability`,
              search: { tab: "traces", trace: traceId },
            })
          }
        />
      )}
    </Section>
  );
}

function LiveTailLogs({ script }: { script: string }) {
  const { t } = useTranslation();
  const f = useFormat();
  const { call } = useAccountApi();
  const [running, setRunning] = useState(false);
  const [state, setState] = useState<"idle" | "connecting" | "live" | "error">("idle");
  const [problem, setProblem] = useState<string>();
  const [events, setEvents] = useState<TailEvent[]>([]);
  const [status, setStatus] = useState<Status>("all");
  const [method, setMethod] = useState("all");
  const [text, setText] = useState("");
  const [selectedEvent, setSelectedEvent] = useState<TailEvent>();
  const socket = useRef<WebSocket | null>(null);
  const wanted = useRef(false);
  // For connecting again from the socket's close handler.
  const reconnect = useRef<() => void>(() => {});

  const connect = useCallback(async () => {
    setState("connecting");
    setProblem(undefined);
    try {
      const session = await call<TailSession>(`/workers/scripts/${encodeURIComponent(script)}/tails`, {
        method: "POST",
        json: { filters: [] },
      });
      if (!wanted.current) return;
      const ws = new WebSocket(session.url, "trace-v1");
      socket.current = ws;
      ws.onopen = () => setState("live");
      ws.onmessage = async (m) => {
        const raw = typeof m.data === "string" ? m.data : await (m.data as Blob).text();
        try {
          const e = JSON.parse(raw) as TailEvent;
          setEvents((prev) => [e, ...prev].slice(0, KEEP));
        } catch {
          // Not an event.
        }
      };
      ws.onclose = () => {
        socket.current = null;
        // The session expired or the connection dropped: start another.
        if (wanted.current) {
          setState("connecting");
          setTimeout(() => wanted.current && reconnect.current(), 2000);
        } else {
          setState("idle");
        }
      };
    } catch (e) {
      setState("error");
      setProblem(errorText(e, t));
      wanted.current = false;
      setRunning(false);
    }
  }, [call, script, t]);

  useEffect(() => {
    reconnect.current = connect;
  }, [connect]);

  const toggle = () => {
    wanted.current = !running;
    setRunning(!running);
    if (wanted.current) connect();
    else socket.current?.close();
  };

  useEffect(
    () => () => {
      wanted.current = false;
      socket.current?.close();
    },
    [],
  );

  const needle = text.trim().toLowerCase();
  const shown = events.filter(
    (e) =>
      (status === "all" || (status === "error") === isError(e)) &&
      (method === "all" || e.event?.request?.method === method) &&
      (!needle || eventText(e).includes(needle)),
  );

  return (
    <Section
      title={t("logs.title")}
      description={t("logs.help")}
      actions={
        <>
          <Badge variant={state === "live" ? "success" : state === "error" ? "error" : "neutral"} appearance="dot">
            {t(`logs.state.${state}`)}
          </Badge>
          <Button
            size="sm"
            variant={running ? "secondary" : "primary"}
            icon={running ? PauseIcon : PlayIcon}
            onClick={toggle}
          >
            {running ? t("logs.stop") : t("logs.start")}
          </Button>
          <Button size="sm" variant="ghost" icon={TrashIcon} onClick={() => setEvents([])} disabled={events.length === 0}>
            {t("logs.clear")}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-4">
        <div className="flex flex-wrap gap-2">
          <Select
            aria-label={t("logs.status")}
            value={status}
            onValueChange={(v) => setStatus(v as Status)}
            items={{ all: t("logs.all"), ok: t("logs.ok"), error: t("logs.errors") }}
          >
            <Select.Option value="all">{t("logs.all")}</Select.Option>
            <Select.Option value="ok">{t("logs.ok")}</Select.Option>
            <Select.Option value="error">{t("logs.errors")}</Select.Option>
          </Select>
          <Select
            aria-label={t("logs.method")}
            value={method}
            onValueChange={(v) => setMethod(String(v))}
            items={{ all: t("logs.allMethods"), ...Object.fromEntries(METHODS.map((m) => [m, m])) }}
          >
            <Select.Option value="all">{t("logs.allMethods")}</Select.Option>
            {METHODS.map((m) => (
              <Select.Option key={m} value={m}>
                {m}
              </Select.Option>
            ))}
          </Select>
          <Input
            aria-label={t("logs.search")}
            placeholder={t("logs.search")}
            value={text}
            onChange={(e) => setText(e.target.value)}
            className="min-w-48 flex-1"
          />
        </div>
        {problem && <p className="text-kumo-danger">{problem}</p>}
        {shown.length === 0 ? (
          <EmptyState title={running ? t("logs.waiting") : t("logs.notRunning")} description={running ? t("logs.waitingHelp") : undefined} />
        ) : (
          <ol className="flex flex-col divide-y divide-kumo-hairline font-mono text-sm" aria-label={t("logs.title")}>
            {shown.map((e, i) => (
              <li key={`${e.eventTimestamp}-${i}`} className="py-1.5" data-testid="log-event">
                <button
                  type="button"
                  onClick={() => setSelectedEvent(e)}
                  className="flex w-full flex-col gap-1 rounded-md px-2 py-1 text-left transition-colors hover:bg-kumo-tint"
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-kumo-subtle" title={f.utc(e.eventTimestamp)}>
                        {f.time(e.eventTimestamp)}
                      </span>
                      <Badge variant={isError(e) ? "error" : "success"}>{e.outcome}</Badge>
                      <span className="break-all">{summary(e)}</span>
                    </div>
                    <CaretRightIcon size={14} className="shrink-0 text-kumo-subtle" />
                  </div>
                  {e.logs.map((l, j) => (
                    <div key={j} className={l.level === "error" ? "pl-4 text-kumo-danger" : "pl-4 text-kumo-strong"}>
                      {l.message.map((m) => (typeof m === "string" ? m : JSON.stringify(m))).join(" ")}
                    </div>
                  ))}
                  {e.exceptions.map((x, j) => (
                    <div key={`x${j}`} className="pl-4 text-kumo-danger">
                      {x.name}: {x.message}
                    </div>
                  ))}
                </button>
              </li>
            ))}
          </ol>
        )}
      </div>

      {selectedEvent && (
        <Drawer
          open
          onOpenChange={(o) => !o && setSelectedEvent(undefined)}
          title={summary(selectedEvent) || selectedEvent.outcome}
          description={f.utc(selectedEvent.eventTimestamp)}
          actions={<CopyChip value={JSON.stringify(selectedEvent, null, 2)} label={t("common.copy")} />}
          footer={
            <>
              <span />
              <Button type="button" variant="secondary" onClick={() => setSelectedEvent(undefined)}>
                {t("common.close")}
              </Button>
            </>
          }
        >
          <div className="flex flex-col gap-5">
            <Facts
              items={[
                [t("common.status"), <Badge key="o" variant={isError(selectedEvent) ? "error" : "success"}>{selectedEvent.outcome}</Badge>],
                ...(selectedEvent.event?.request
                  ? [
                      [t("logs.method"), <Mono key="m">{selectedEvent.event.request.method}</Mono>] as [string, React.ReactNode],
                      ["URL", <Mono key="u" className="break-all">{selectedEvent.event.request.url}</Mono>] as [string, React.ReactNode],
                    ]
                  : []),
                ...(selectedEvent.event?.response
                  ? [[t("logs.responseStatus"), String(selectedEvent.event.response.status)] as [string, string]]
                  : []),
              ]}
            />
            {selectedEvent.logs.length > 0 && (
              <div className="flex flex-col gap-2">
                <span className="text-sm font-medium">{t("logs.consoleOutput")}</span>
                <div className="flex flex-col gap-1.5 rounded-lg border border-kumo-hairline bg-kumo-canvas p-3 font-mono text-xs">
                  {selectedEvent.logs.map((l, idx) => (
                    <div key={idx} className="flex items-start gap-2">
                      <Badge variant={l.level === "error" ? "error" : l.level === "warn" ? "warning" : "neutral"}>
                        {l.level}
                      </Badge>
                      <span className="break-all">
                        {l.message.map((m) => (typeof m === "string" ? m : JSON.stringify(m))).join(" ")}
                      </span>
                    </div>
                  ))}
                </div>
              </div>
            )}
            {selectedEvent.exceptions.length > 0 && (
              <div className="flex flex-col gap-2">
                <span className="text-sm font-medium text-kumo-danger">{t("logs.exceptions")}</span>
                <pre className="overflow-auto rounded-lg border border-kumo-danger/40 bg-kumo-danger/5 p-3 font-mono text-xs text-kumo-danger">
                  {selectedEvent.exceptions.map((x) => `${x.name}: ${x.message}`).join("\n\n")}
                </pre>
              </div>
            )}
            <div className="flex flex-col gap-2">
              <span className="text-sm font-medium">{t("logs.rawEvent")}</span>
              <pre className="max-h-80 overflow-auto rounded-lg border border-kumo-hairline bg-kumo-canvas p-3 font-mono text-xs">
                {JSON.stringify(selectedEvent, null, 2)}
              </pre>
            </div>
          </div>
        </Drawer>
      )}
    </Section>
  );
}

function summary(e: TailEvent): string {
  const ev = e.event;
  if (ev?.request) {
    let path = ev.request.url;
    try {
      const u = new URL(ev.request.url);
      path = u.pathname + u.search;
    } catch {
      // Keep the URL as given.
    }
    return `${ev.request.method} ${path}${ev.response ? ` ${ev.response.status}` : ""}`;
  }
  if (ev?.cron) return `cron ${ev.cron}`;
  if (ev?.rpcMethod) return `rpc ${ev.rpcMethod}`;
  return "";
}
