import { Badge } from "@cloudflare/kumo/components/badge";
import { Banner } from "@cloudflare/kumo/components/banner";
import { Button } from "@cloudflare/kumo/components/button";
import { InputArea } from "@cloudflare/kumo/components/input";
import { Table } from "@cloudflare/kumo/components/table";
import {
  ClockCounterClockwiseIcon,
  DownloadSimpleIcon,
  PlayIcon,
  TableIcon,
  TrashIcon,
  UploadSimpleIcon,
} from "@phosphor-icons/react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useNavigate, useParams, useSearch } from "@tanstack/react-router";
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { Crumbs } from "../../components/Crumbs";
import { ConfirmDelete } from "../../components/dialogs";
import { UrlTabs } from "../../components/TabbedPage";
import { ErrorBanner, Facts, Mono, Page, Section, Time } from "../../components/ui";
import { accountPath, api, ApiError } from "../../lib/api";
import { downloadCsv, downloadJson } from "../../lib/download";
import { errorText } from "../../lib/errors";
import { useFormat } from "../../lib/format";
import { useAccountApi, useAccountQuery, useChange } from "../../lib/hooks";
import { notifyDone, notifyFailed } from "../../lib/toast";
import type { D1Database, D1Raw } from "../../lib/types";
import {
  clearSqlHistory,
  loadSqlHistory,
  pushSqlHistory,
  quoteIdent,
  type SqlHistoryEntry,
} from "./sql";
import { TableStudio } from "./TableStudio";

export function Database() {
  const { t } = useTranslation();
  const { database } = useParams({ strict: false }) as { database: string };
  const search = useSearch({ strict: false }) as { tab?: string };
  const { account, call } = useAccountApi();
  const navigate = useNavigate();
  const info = useAccountQuery<D1Database>(["d1", database], `/d1/database/${database}`);
  const [deleting, setDeleting] = useState(false);
  const remove = useChange(() => call(`/d1/database/${database}`, { method: "DELETE" }), { invalidate: [["d1"]], silentError: true });
  const name = info.data?.name ?? database;
  return (
    <Page
      crumbs={<Crumbs items={[{ label: t("nav.d1"), href: `/accounts/${account}/d1` }]} current={name} />}
      title={name}
      description={<Mono className="text-kumo-subtle">{database}</Mono>}
      actions={
        <Button variant="secondary-destructive" icon={TrashIcon} onClick={() => setDeleting(true)}>
          {t("common.delete")}
        </Button>
      }
    >
      <UrlTabs
        current={search.tab}
        tabs={[
          { value: "console", label: t("d1.tabs.console"), render: () => <Console database={database} /> },
          { value: "tables", label: t("d1.tabs.tables"), render: () => <TableStudio database={database} /> },
          { value: "backup", label: t("d1.tabs.backup"), render: () => <Backup database={database} info={info.data} /> },
        ]}
      />
      <ConfirmDelete
        open={deleting}
        onOpenChange={setDeleting}
        kind={t("kinds.database")}
        name={name}
        onConfirm={async () => {
          await remove.mutateAsync();
          navigate({ to: "/accounts/$account/d1", params: { account } });
        }}
      />
    </Page>
  );
}

/** Results of statements, as `raw` returns them: columns and rows. */
function ResultTable({ result }: { result: D1Raw }) {
  const { t } = useTranslation();
  const { columns, rows } = result.results;
  if (columns.length === 0) {
    return (
      <p className="p-4 text-kumo-subtle">
        {t("d1.changes", { count: result.meta?.changes ?? 0 })}
      </p>
    );
  }
  return (
    <div className="overflow-x-auto">
      <Table>
        <Table.Header>
          <Table.Row>
            {columns.map((c, i) => (
              <Table.Head key={i}>{c}</Table.Head>
            ))}
          </Table.Row>
        </Table.Header>
        <Table.Body>
          {rows.map((r, i) => (
            <Table.Row key={i}>
              {r.map((v, j) => (
                <Table.Cell key={j}>
                  {v === null ? <span className="font-mono text-xs italic text-kumo-subtle">NULL</span> : <Mono>{typeof v === "object" ? JSON.stringify(v) : String(v)}</Mono>}
                </Table.Cell>
              ))}
            </Table.Row>
          ))}
        </Table.Body>
      </Table>
    </div>
  );
}

const SQL_SNIPPETS = [
  { labelKey: "d1.studio.snippetTables", sql: "SELECT type, name, sql FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%' ORDER BY name;" },
  { labelKey: "d1.studio.snippetCreate", sql: "CREATE TABLE items (\n  id INTEGER PRIMARY KEY AUTOINCREMENT,\n  title TEXT NOT NULL,\n  created_at TEXT DEFAULT CURRENT_TIMESTAMP\n);" },
] as const;

function Console({ database }: { database: string }) {
  const { t } = useTranslation();
  const f = useFormat();
  const { account } = useAccountApi();
  const qc = useQueryClient();
  const [sql, setSql] = useState("SELECT name FROM sqlite_schema WHERE type = 'table';");
  const [running, setRunning] = useState(false);
  const [results, setResults] = useState<D1Raw[]>();
  const [error, setError] = useState<unknown>();
  const [showHistory, setShowHistory] = useState(false);
  const [history, setHistory] = useState<SqlHistoryEntry[]>(() => loadSqlHistory(database));

  const tablesQuick = useQuery({
    queryKey: [account, "d1-schema", database],
    queryFn: async () => {
      const r = await api<D1Raw[]>(accountPath(account, `/d1/database/${database}/raw`), {
        method: "POST",
        json: {
          sql: "SELECT type, name, sql FROM sqlite_schema WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '_cf_%' ORDER BY type ASC, name ASC",
        },
      });
      return r[0].results.rows.map(([type, name, def]) => ({
        type: String(type),
        name: String(name),
        sql: def === null ? null : String(def),
      }));
    },
  });

  const run = async (queryText = sql) => {
    const trimmed = queryText.trim();
    if (!trimmed) return;
    setRunning(true);
    setError(undefined);
    try {
      const out = await api<D1Raw[]>(accountPath(account, `/d1/database/${database}/raw`), {
        method: "POST",
        json: { sql: trimmed },
      });
      setResults(out);
      setHistory(pushSqlHistory(database, trimmed));
      qc.invalidateQueries({ queryKey: [account, "d1-schema", database] });
    } catch (e) {
      setResults(undefined);
      setError(e);
    } finally {
      setRunning(false);
    }
  };

  const quickTables = tablesQuick.data ?? [];

  return (
    <div className="flex flex-col gap-4">
      <div className="grid grid-cols-1 items-start gap-4 lg:grid-cols-[minmax(0,1fr)_280px]">
        <Section
          title={t("d1.query")}
          description={t("d1.queryHelp")}
          actions={
            <Button
              type="button"
              size="sm"
              variant={showHistory ? "primary" : "secondary"}
              icon={ClockCounterClockwiseIcon}
              onClick={() => setShowHistory((s) => !s)}
            >
              {t("d1.studio.history")} ({history.length})
            </Button>
          }
        >
          <form
            className="flex flex-col gap-3"
            onSubmit={(e) => {
              e.preventDefault();
              run();
            }}
          >
            <div className="flex flex-wrap items-center gap-1.5">
              {SQL_SNIPPETS.map((sn) => (
                <Button key={sn.labelKey} type="button" size="sm" variant="ghost" onClick={() => setSql(sn.sql)}>
                  {t(sn.labelKey)}
                </Button>
              ))}
            </div>
            <InputArea
              aria-label={t("d1.query")}
              value={sql}
              onValueChange={setSql}
              rows={7}
              spellCheck={false}
              className="font-mono"
              onKeyDown={(e) => {
                if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
                  e.preventDefault();
                  run();
                }
              }}
            />
            <div className="flex flex-wrap items-center gap-3">
              <Button type="submit" variant="primary" icon={PlayIcon} loading={running} disabled={!sql.trim()}>
                {t("d1.run")}
              </Button>
              <span className="text-sm text-kumo-subtle">{t("d1.runShortcut")}</span>
            </div>
          </form>
        </Section>

        {/* Right Quick Schema / History Sidebar */}
        {showHistory ? (
          <Section
            title={t("d1.studio.history")}
            actions={
              history.length > 0 ? (
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  onClick={() => {
                    clearSqlHistory(database);
                    setHistory([]);
                  }}
                >
                  {t("common.clear")}
                </Button>
              ) : undefined
            }
            flush
          >
            {history.length === 0 ? (
              <p className="p-4 text-sm text-kumo-subtle">{t("d1.studio.noHistory")}</p>
            ) : (
              <div className="flex max-h-80 flex-col divide-y divide-kumo-hairline overflow-y-auto">
                {history.map((item, i) => (
                  <button
                    key={i}
                    type="button"
                    onClick={() => setSql(item.sql)}
                    className="flex flex-col gap-1 px-3 py-2.5 text-left transition-colors hover:bg-kumo-tint"
                  >
                    <span className="line-clamp-2 font-mono text-xs text-kumo-default">{item.sql}</span>
                    <span className="text-[11px] text-kumo-subtle">
                      <Time value={item.at} />
                    </span>
                  </button>
                ))}
              </div>
            )}
          </Section>
        ) : (
          <Section title={t("d1.studio.quickTables")} count={quickTables.length} flush>
            {quickTables.length === 0 ? (
              <p className="p-4 text-sm text-kumo-subtle">{t("d1.noTables")}</p>
            ) : (
              <div className="flex max-h-80 flex-col divide-y divide-kumo-hairline overflow-y-auto">
                {quickTables.map((tb) => (
                  <button
                    key={tb.name}
                    type="button"
                    onClick={() => setSql(`SELECT * FROM ${quoteIdent(tb.name)} LIMIT 50;`)}
                    className="flex items-center justify-between gap-2 px-3 py-2 text-left text-xs transition-colors hover:bg-kumo-tint"
                  >
                    <span className="flex min-w-0 items-center gap-1.5 font-mono text-kumo-default">
                      <TableIcon size={14} className="shrink-0 text-kumo-subtle" />
                      <span className="truncate">{tb.name}</span>
                    </span>
                    <Badge variant="neutral">{tb.type}</Badge>
                  </button>
                ))}
              </div>
            )}
          </Section>
        )}
      </div>

      {error !== undefined && <ErrorBanner error={error} />}
      {results?.map((r, i) => (
        <Section
          key={i}
          title={t("d1.statement", { number: i + 1 })}
          actions={
            <div className="flex flex-wrap items-center gap-2">
              {r.meta && (
                <span className="text-sm text-kumo-subtle">
                  {t("d1.stats", {
                    rows: f.number(r.results.rows.length),
                    read: f.number(r.meta.rows_read ?? 0),
                    written: f.number(r.meta.rows_written ?? 0),
                    ms: f.number(Math.round((r.meta.duration ?? 0) * 100) / 100),
                  })}
                </span>
              )}
              {r.results.columns.length > 0 && r.results.rows.length > 0 && (
                <>
                  <Button
                    type="button"
                    size="sm"
                    variant="ghost"
                    icon={DownloadSimpleIcon}
                    onClick={() => downloadCsv(r.results.columns, r.results.rows, `query-${i + 1}.csv`)}
                  >
                    CSV
                  </Button>
                  <Button
                    type="button"
                    size="sm"
                    variant="ghost"
                    icon={DownloadSimpleIcon}
                    onClick={() => {
                      const objs = r.results.rows.map((row) =>
                        Object.fromEntries(r.results.columns.map((c, idx) => [c, row[idx]])),
                      );
                      downloadJson(objs, `query-${i + 1}.json`);
                    }}
                  >
                    JSON
                  </Button>
                </>
              )}
            </div>
          }
          flush
        >
          <ResultTable result={r} />
        </Section>
      ))}
    </div>
  );
}

function Backup({ database, info }: { database: string; info?: D1Database }) {
  const { t } = useTranslation();
  const f = useFormat();
  const { account, call } = useAccountApi();
  const [exporting, setExporting] = useState(false);
  const [importing, setImporting] = useState(false);
  const [importError, setImportError] = useState<string>();
  const file = useRef<HTMLInputElement>(null);

  const liveStats = useQuery({
    queryKey: [account, "d1-stats", database],
    queryFn: async () => {
      const [pc, ps, tbl] = await Promise.all([
        api<D1Raw[]>(accountPath(account, `/d1/database/${database}/raw`), { method: "POST", json: { sql: "PRAGMA page_count;" } }),
        api<D1Raw[]>(accountPath(account, `/d1/database/${database}/raw`), { method: "POST", json: { sql: "PRAGMA page_size;" } }),
        api<D1Raw[]>(accountPath(account, `/d1/database/${database}/raw`), {
          method: "POST",
          json: { sql: "SELECT COUNT(*) FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '_cf_%';" },
        }),
      ]);
      const pages = Number(pc[0]?.results.rows[0]?.[0] ?? 0);
      const pageSize = Number(ps[0]?.results.rows[0]?.[0] ?? 0);
      const tables = Number(tbl[0]?.results.rows[0]?.[0] ?? 0);
      return { bytes: pages * pageSize, tables };
    },
  });

  const doExport = async () => {
    setExporting(true);
    try {
      const r = await call<{ status: string; result?: { signed_url: string; filename: string }; error?: string }>(
        `/d1/database/${database}/export`,
        { method: "POST", json: { output_format: "polling", dump_options: {} } },
      );
      if (r.status !== "complete" || !r.result) throw new ApiError(500, 0, r.error ?? "export failed");
      const a = document.createElement("a");
      a.href = new URL(r.result.signed_url).pathname;
      a.download = r.result.filename;
      a.click();
    } catch (e) {
      notifyFailed(e, t);
    } finally {
      setExporting(false);
    }
  };

  const doImport = async (pickedFile: File) => {
    setImporting(true);
    setImportError(undefined);
    try {
      const body = await pickedFile.arrayBuffer();
      const { default: SparkMD5 } = await import("spark-md5");
      const etag = SparkMD5.ArrayBuffer.hash(body);
      const init = await call<{ upload_url: string; filename: string }>(`/d1/database/${database}/import`, {
        method: "POST",
        json: { action: "init", etag },
      });
      const up = await fetch(new URL(init.upload_url).pathname, { method: "PUT", body, credentials: "same-origin" });
      if (!up.ok) throw new ApiError(up.status, 0, up.statusText);
      const done = await call<{ status: string; error?: string; result?: { num_queries?: number } }>(
        `/d1/database/${database}/import`,
        { method: "POST", json: { action: "ingest", etag, filename: init.filename } },
      );
      if (done.status !== "complete") throw new ApiError(400, 0, done.error ?? "import failed");
      notifyDone(t("d1.imported", { count: done.result?.num_queries ?? 0 }));
      liveStats.refetch();
    } catch (e) {
      setImportError(errorText(e, t));
    } finally {
      setImporting(false);
      if (file.current) file.current.value = "";
    }
  };

  const dbSize = liveStats.data?.bytes ?? info?.file_size ?? 0;
  const tableCount = liveStats.data?.tables ?? info?.num_tables ?? 0;

  return (
    <div className="flex flex-col gap-6">
      {info && (
        <Section title={t("d1.details")}>
          <Facts
            items={[
              [t("d1.size"), f.bytes(dbSize)],
              [t("d1.tableCount"), f.number(tableCount)],
              [t("common.created"), <Time key="c" value={info.created_at} absolute />],
            ]}
          />
        </Section>
      )}
      <Section title={t("d1.export")} description={t("d1.exportHelp")}>
        <Button icon={DownloadSimpleIcon} loading={exporting} onClick={doExport}>
          {t("d1.exportButton")}
        </Button>
      </Section>
      <Section title={t("d1.import")} description={t("d1.importHelp")}>
        <div className="flex flex-col gap-3">
          {importError && <Banner variant="error" description={importError} />}
          <div>
            <input ref={file} type="file" accept=".sql" className="hidden" onChange={(e) => e.target.files?.[0] && doImport(e.target.files[0])} />
            <Button icon={UploadSimpleIcon} loading={importing} onClick={() => file.current?.click()}>
              {t("d1.importButton")}
            </Button>
          </div>
        </div>
      </Section>
    </div>
  );
}
