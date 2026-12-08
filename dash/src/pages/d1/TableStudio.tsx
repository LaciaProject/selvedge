import { Badge } from "@cloudflare/kumo/components/badge";
import { Banner } from "@cloudflare/kumo/components/banner";
import { Button } from "@cloudflare/kumo/components/button";
import { Code } from "@cloudflare/kumo/components/code";
import { Input, InputArea } from "@cloudflare/kumo/components/input";
import { Select } from "@cloudflare/kumo/components/select";
import { Switch } from "@cloudflare/kumo/components/switch";
import { Table } from "@cloudflare/kumo/components/table";
import {
  ArrowClockwiseIcon,
  ArrowDownIcon,
  ArrowUpIcon,
  CaretLeftIcon,
  CaretRightIcon,
  DownloadSimpleIcon,
  EyeIcon,
  FunnelIcon,
  PencilSimpleIcon,
  PlusIcon,
  TableIcon,
  TrashIcon,
  WarningCircleIcon,
} from "@phosphor-icons/react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";

import { BulkBar, RowCheck } from "../../components/BulkBar";
import { ConfirmDelete, FormDialog } from "../../components/dialogs";
import { Drawer } from "../../components/Drawer";
import { Async, CopyChip, EmptyState, ErrorBanner, Loading, Mono, SearchField, Section } from "../../components/ui";
import { accountPath, api } from "../../lib/api";
import { downloadCsv, downloadJson } from "../../lib/download";
import { errorText } from "../../lib/errors";
import { useFormat } from "../../lib/format";
import { useAccountApi } from "../../lib/hooks";
import { notifyDone, notifyFailed } from "../../lib/toast";
import type { D1Raw } from "../../lib/types";
import {
  buildAddColumnSql,
  buildCreateIndexSql,
  buildCreateTableSql,
  buildWhereClause,
  type ColumnDraft,
  type FilterOp,
  formatCellPreview,
  parseCellInput,
  quoteIdent,
  SQLITE_TYPES,
  type SqliteType,
  type TableColumnInfo,
  validIdent,
} from "./sql";

export type SchemaObject = {
  type: "table" | "view" | string;
  name: string;
  sql: string | null;
};

type SubTab = "data" | "schema" | "indexes";

const PAGE_SIZE = 50;
const ROWID_ALIAS = "__selvedge_rowid__";

async function runD1Raw(account: string, database: string, sql: string, params: unknown[] = []): Promise<D1Raw> {
  const res = await api<D1Raw[]>(accountPath(account, `/d1/database/${database}/raw`), {
    method: "POST",
    json: { sql, params },
  });
  return res[0];
}

export function TableStudio({ database }: { database: string }) {
  const { t } = useTranslation();
  const { account } = useAccountApi();
  const qc = useQueryClient();
  const [tableFilter, setTableFilter] = useState("");
  const [selectedName, setSelectedName] = useState<string>();
  const [creatingTable, setCreatingTable] = useState(false);

  const schema = useQuery({
    queryKey: [account, "d1-schema", database],
    queryFn: async () => {
      const r = await runD1Raw(
        account,
        database,
        "SELECT type, name, sql FROM sqlite_schema WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '_cf_%' ORDER BY type ASC, name ASC",
      );
      return r.results.rows.map(([type, name, sql]) => ({
        type: String(type),
        name: String(name),
        sql: sql === null ? null : String(sql),
      })) as SchemaObject[];
    },
  });

  const objects = schema.data ?? [];
  const q = tableFilter.trim().toLowerCase();
  const visibleObjects = q ? objects.filter((o) => o.name.toLowerCase().includes(q)) : objects;
  const active = objects.find((o) => o.name === selectedName) ?? objects[0];

  const refreshSchema = async () => {
    await Promise.all([
      qc.invalidateQueries({ queryKey: [account, "d1-schema", database] }),
      qc.invalidateQueries({ queryKey: [account, "d1-stats", database] }),
    ]);
  };

  return (
    <div className="flex flex-col gap-4">
      <div className="grid grid-cols-1 items-start gap-4 lg:grid-cols-[270px_minmax(0,1fr)]">
        {/* Left: Table & View Tree */}
        <Section
          title={t("d1.studio.objects")}
          count={objects.length}
          actions={
            <div className="flex items-center gap-1">
              <Button
                size="sm"
                variant="ghost"
                shape="square"
                aria-label={t("common.refresh")}
                onClick={refreshSchema}
              >
                <ArrowClockwiseIcon size={15} />
              </Button>
              <Button size="sm" variant="primary" icon={PlusIcon} onClick={() => setCreatingTable(true)}>
                {t("d1.studio.createTable")}
              </Button>
            </div>
          }
          toolbar={
            objects.length > 0 ? (
              <SearchField
                value={tableFilter}
                onChange={setTableFilter}
                placeholder={t("d1.studio.filterTables")}
                className="max-w-none"
              />
            ) : undefined
          }
          flush
        >
          <Async
            query={schema}
            empty={(list) => list.length === 0}
            emptyState={
              <EmptyState
                icon={<TableIcon size={28} />}
                title={t("d1.noTables")}
                description={t("d1.studio.noTablesHelp")}
                action={
                  <Button size="sm" icon={PlusIcon} onClick={() => setCreatingTable(true)}>
                    {t("d1.studio.createTable")}
                  </Button>
                }
              />
            }
          >
            {() =>
              visibleObjects.length === 0 ? (
                <EmptyState title={t("common.noMatches")} />
              ) : (
                <div className="flex flex-col divide-y divide-kumo-hairline">
                  {visibleObjects.map((obj) => {
                    const isActive = active?.name === obj.name;
                    return (
                      <button
                        key={`${obj.type}-${obj.name}`}
                        type="button"
                        onClick={() => setSelectedName(obj.name)}
                        className={
                          isActive
                            ? "flex w-full items-center justify-between gap-2 bg-kumo-brand/10 px-4 py-2.5 text-left text-sm font-medium text-kumo-default"
                            : "flex w-full items-center justify-between gap-2 px-4 py-2.5 text-left text-sm text-kumo-subtle transition-colors hover:bg-kumo-tint hover:text-kumo-default"
                        }
                      >
                        <span className="flex min-w-0 items-center gap-2">
                          {obj.type === "view" ? (
                            <EyeIcon size={15} className="shrink-0" />
                          ) : (
                            <TableIcon size={15} className="shrink-0" />
                          )}
                          <span className="truncate font-mono text-xs">{obj.name}</span>
                        </span>
                        {obj.type === "view" && <Badge variant="neutral">{t("d1.studio.view")}</Badge>}
                      </button>
                    );
                  })}
                </div>
              )
            }
          </Async>
        </Section>

        {/* Right: Table Data / Schema / Indexes Workspace */}
        {active ? (
          <TableWorkspace
            key={active.name}
            database={database}
            object={active}
            onDropped={() => {
              setSelectedName(undefined);
              refreshSchema();
            }}
            onSchemaChanged={refreshSchema}
          />
        ) : (
          <Section title={t("d1.studio.explorer")}>
            <EmptyState
              icon={<TableIcon size={32} />}
              title={t("d1.studio.selectOrCreate")}
              description={t("d1.studio.noTablesHelp")}
              action={
                <Button icon={PlusIcon} onClick={() => setCreatingTable(true)}>
                  {t("d1.studio.createTable")}
                </Button>
              }
            />
          </Section>
        )}
      </div>

      <CreateTableDialog
        open={creatingTable}
        onOpenChange={setCreatingTable}
        database={database}
        onCreated={async (name) => {
          setSelectedName(name);
          await refreshSchema();
        }}
      />
    </div>
  );
}

function TableWorkspace({
  database,
  object,
  onDropped,
  onSchemaChanged,
}: {
  database: string;
  object: SchemaObject;
  onDropped: () => void;
  onSchemaChanged: () => void;
}) {
  const { t } = useTranslation();
  const f = useFormat();
  const { account } = useAccountApi();
  const qc = useQueryClient();
  const [subTab, setSubTab] = useState<SubTab>("data");
  const [dropping, setDropping] = useState(false);
  const [addingRow, setAddingRow] = useState(false);

  const isView = object.type === "view";

  const columnsQuery = useQuery({
    queryKey: [account, "d1-table-cols", database, object.name],
    queryFn: async (): Promise<TableColumnInfo[]> => {
      const r = await runD1Raw(account, database, `PRAGMA table_info(${quoteIdent(object.name)})`);
      return r.results.rows.map(([cid, name, type, notnull, dflt_value, pk]) => ({
        cid: Number(cid),
        name: String(name),
        type: String(type ?? ""),
        notnull: Number(notnull),
        dflt_value,
        pk: Number(pk),
      }));
    },
  });

  const countQuery = useQuery({
    queryKey: [account, "d1-table-count", database, object.name],
    queryFn: async () => {
      const r = await runD1Raw(account, database, `SELECT COUNT(*) FROM ${quoteIdent(object.name)}`);
      return Number(r.results.rows[0]?.[0] ?? 0);
    },
  });

  const invalidateTable = () => {
    qc.invalidateQueries({ queryKey: [account, "d1-table-rows", database, object.name] });
    qc.invalidateQueries({ queryKey: [account, "d1-table-count", database, object.name] });
    qc.invalidateQueries({ queryKey: [account, "d1-table-cols", database, object.name] });
    qc.invalidateQueries({ queryKey: [account, "d1-table-indexes", database, object.name] });
  };

  const dropObject = async () => {
    const kind = isView ? "VIEW" : "TABLE";
    await runD1Raw(account, database, `DROP ${kind} ${quoteIdent(object.name)}`);
    notifyDone(t("d1.studio.dropped", { name: object.name }));
    onDropped();
  };

  const columns = columnsQuery.data ?? [];

  return (
    <div className="flex min-w-0 flex-col gap-4">
      <Section
        title={
          <span className="flex flex-wrap items-center gap-2">
            <Mono className="text-base font-semibold">{object.name}</Mono>
            <Badge variant="neutral">{isView ? t("d1.studio.view") : t("d1.studio.table")}</Badge>
            {countQuery.data !== undefined && (
              <Badge variant="info" className="tabular-nums">
                {t("d1.studio.rowCount", { count: countQuery.data })}
              </Badge>
            )}
          </span>
        }
        actions={
          <div className="flex flex-wrap items-center gap-2">
            {!isView && (
              <Button size="sm" variant="primary" icon={PlusIcon} onClick={() => setAddingRow(true)} disabled={columns.length === 0}>
                {t("d1.studio.addRow")}
              </Button>
            )}
            <Button size="sm" variant="secondary-destructive" icon={TrashIcon} onClick={() => setDropping(true)}>
              {isView ? t("d1.studio.dropView") : t("d1.studio.dropTable")}
            </Button>
          </div>
        }
        toolbar={
          <div className="flex w-full flex-wrap items-center justify-between gap-2">
            <div className="inline-flex items-center rounded-md border border-kumo-line bg-kumo-canvas p-0.5">
              {(["data", "schema", "indexes"] as const)
                .filter((tab) => !(isView && tab === "indexes"))
                .map((tab) => (
                  <button
                    key={tab}
                    type="button"
                    onClick={() => setSubTab(tab)}
                    className={
                      subTab === tab
                        ? "rounded bg-kumo-base px-3 py-1 text-xs font-medium text-kumo-default shadow-xs"
                        : "rounded px-3 py-1 text-xs text-kumo-subtle transition-colors hover:text-kumo-default"
                    }
                  >
                    {t(`d1.studio.subTabs.${tab}`)}
                  </button>
                ))}
            </div>
            {countQuery.data !== undefined && (
              <span className="text-xs text-kumo-subtle tabular-nums">
                {t("d1.studio.columnCount", { count: columns.length })} · {f.number(countQuery.data)}{" "}
                {t("d1.studio.rowsUnit")}
              </span>
            )}
          </div>
        }
        flush
      >
        {subTab === "data" && (
          <TableDataGrid
            database={database}
            tableName={object.name}
            isView={isView}
            columns={columns}
            onChanged={invalidateTable}
          />
        )}
        {subTab === "schema" && (
          <TableSchemaView
            database={database}
            object={object}
            columns={columns}
            isPending={columnsQuery.isPending}
            error={columnsQuery.error}
            onColumnAdded={() => {
              invalidateTable();
              onSchemaChanged();
            }}
          />
        )}
        {subTab === "indexes" && !isView && (
          <TableIndexesView database={database} tableName={object.name} columns={columns} />
        )}
      </Section>

      {addingRow && !isView && (
        <RowEditorDrawer
          open={addingRow}
          onOpenChange={setAddingRow}
          database={database}
          tableName={object.name}
          columns={columns}
          mode="insert"
          onSaved={invalidateTable}
        />
      )}

      <ConfirmDelete
        open={dropping}
        onOpenChange={setDropping}
        kind={isView ? t("d1.studio.view") : t("d1.studio.table")}
        name={object.name}
        onConfirm={dropObject}
      />
    </div>
  );
}

type LoadedPage = {
  columns: string[];
  rows: unknown[][];
  rowids: (number | string | null)[];
  hasRowid: boolean;
  total: number;
};

function TableDataGrid({
  database,
  tableName,
  isView,
  columns,
  onChanged,
}: {
  database: string;
  tableName: string;
  isView: boolean;
  columns: TableColumnInfo[];
  onChanged: () => void;
}) {
  const { t } = useTranslation();
  const f = useFormat();
  const { account } = useAccountApi();

  const [page, setPage] = useState(0);
  const [sortCol, setSortCol] = useState<string>();
  const [sortDir, setSortDir] = useState<"ASC" | "DESC">("ASC");

  // Filter draft vs applied filter
  const [filterColDraft, setFilterColDraft] = useState("");
  const [filterOpDraft, setFilterOpDraft] = useState<FilterOp>("like");
  const [filterValDraft, setFilterValDraft] = useState("");
  const [appliedFilter, setAppliedFilter] = useState<{ col: string; op: FilterOp; val: string }>();

  const [selected, setSelected] = useState<Set<number>>(new Set());
  const [editingIdx, setEditingIdx] = useState<number>();
  const [confirmBulkDelete, setConfirmBulkDelete] = useState(false);

  const pkCols = useMemo(
    () => columns.filter((c) => c.pk > 0).sort((a, b) => a.pk - b.pk),
    [columns],
  );

  const dataQuery = useQuery({
    queryKey: [account, "d1-table-rows", database, tableName, page, sortCol, sortDir, appliedFilter],
    queryFn: async (): Promise<LoadedPage> => {
      const where = appliedFilter
        ? buildWhereClause(appliedFilter.col, appliedFilter.op, appliedFilter.val)
        : { clause: "", params: [] };
      const orderSql = sortCol ? ` ORDER BY ${quoteIdent(sortCol)} ${sortDir}` : "";
      const offset = page * PAGE_SIZE;

      const countRes = await runD1Raw(
        account,
        database,
        `SELECT COUNT(*) FROM ${quoteIdent(tableName)}${where.clause}`,
        where.params,
      );
      const total = Number(countRes.results.rows[0]?.[0] ?? 0);

      if (!isView) {
        try {
          const r = await runD1Raw(
            account,
            database,
            `SELECT rowid AS ${ROWID_ALIAS}, * FROM ${quoteIdent(tableName)}${where.clause}${orderSql} LIMIT ? OFFSET ?`,
            [...where.params, PAGE_SIZE, offset],
          );
          const idx = r.results.columns.indexOf(ROWID_ALIAS);
          const cols = r.results.columns.filter((_, i) => i !== idx);
          const rowids = r.results.rows.map((row) => (idx >= 0 ? (row[idx] as number | string | null) : null));
          const rows = r.results.rows.map((row) => row.filter((_, i) => i !== idx));
          return { columns: cols, rows, rowids, hasRowid: idx >= 0, total };
        } catch {
          // WITHOUT ROWID tables fall back to plain SELECT *.
        }
      }

      const r = await runD1Raw(
        account,
        database,
        `SELECT * FROM ${quoteIdent(tableName)}${where.clause}${orderSql} LIMIT ? OFFSET ?`,
        [...where.params, PAGE_SIZE, offset],
      );
      return {
        columns: r.results.columns,
        rows: r.results.rows,
        rowids: r.results.rows.map(() => null),
        hasRowid: false,
        total,
      };
    },
  });

  const data = dataQuery.data;
  const canMutateRow = !isView && Boolean(data?.hasRowid || pkCols.length > 0);

  const toggleSort = (col: string) => {
    setPage(0);
    setSelected(new Set());
    if (sortCol !== col) {
      setSortCol(col);
      setSortDir("ASC");
    } else if (sortDir === "ASC") {
      setSortDir("DESC");
    } else {
      setSortCol(undefined);
    }
  };

  const buildRowLocator = (rowIndex: number): { clause: string; params: unknown[] } | null => {
    if (!data) return null;
    if (data.hasRowid && data.rowids[rowIndex] !== null && data.rowids[rowIndex] !== undefined) {
      return { clause: "rowid = ?", params: [data.rowids[rowIndex]] };
    }
    if (pkCols.length > 0) {
      const row = data.rows[rowIndex];
      const parts: string[] = [];
      const params: unknown[] = [];
      for (const pk of pkCols) {
        const colIdx = data.columns.indexOf(pk.name);
        if (colIdx < 0) return null;
        const val = row[colIdx];
        if (val === null) {
          parts.push(`${quoteIdent(pk.name)} IS NULL`);
        } else {
          parts.push(`${quoteIdent(pk.name)} = ?`);
          params.push(val);
        }
      }
      return { clause: parts.join(" AND "), params };
    }
    return null;
  };

  const deleteRowIndices = async (indices: number[]) => {
    if (!data || indices.length === 0) return;
    if (data.hasRowid) {
      const ids = indices.map((i) => data.rowids[i]).filter((v) => v !== null && v !== undefined);
      if (ids.length === 0) return;
      const placeholders = ids.map(() => "?").join(", ");
      await runD1Raw(account, database, `DELETE FROM ${quoteIdent(tableName)} WHERE rowid IN (${placeholders})`, ids);
    } else {
      for (const idx of indices) {
        const loc = buildRowLocator(idx);
        if (!loc) continue;
        await runD1Raw(account, database, `DELETE FROM ${quoteIdent(tableName)} WHERE ${loc.clause}`, loc.params);
      }
    }
    notifyDone(t("d1.studio.rowsDeleted", { count: indices.length }));
    setSelected(new Set());
    onChanged();
  };

  const colOptions = useMemo(
    () => ({ "": t("d1.studio.selectColumn"), ...Object.fromEntries(columns.map((c) => [c.name, c.name])) }),
    [columns, t],
  );
  const opOptions: Record<FilterOp, string> = {
    like: "LIKE",
    eq: "=",
    neq: "!=",
    gt: ">",
    lt: "<",
    is_null: "IS NULL",
    not_null: "IS NOT NULL",
  };

  const needsFilterValue = filterOpDraft !== "is_null" && filterOpDraft !== "not_null";
  const pageCount = data ? Math.max(1, Math.ceil(data.total / PAGE_SIZE)) : 1;
  const allChecked = Boolean(data && data.rows.length > 0 && selected.size === data.rows.length);

  return (
    <div className="flex flex-col">
      {/* Filter & Export Bar */}
      <form
        className="flex flex-wrap items-center gap-2 border-b border-kumo-hairline bg-kumo-canvas/50 px-4 py-2.5"
        onSubmit={(e) => {
          e.preventDefault();
          setPage(0);
          setSelected(new Set());
          if (filterColDraft) {
            setAppliedFilter({ col: filterColDraft, op: filterOpDraft, val: filterValDraft });
          } else {
            setAppliedFilter(undefined);
          }
        }}
      >
        <FunnelIcon size={15} className="shrink-0 text-kumo-subtle" />
        <Select
          aria-label={t("d1.studio.filterColumn")}
          value={filterColDraft}
          onValueChange={(v) => setFilterColDraft(String(v))}
          items={colOptions}
        >
          <Select.Option value="">{t("d1.studio.selectColumn")}</Select.Option>
          {columns.map((c) => (
            <Select.Option key={c.name} value={c.name}>
              {c.name}
            </Select.Option>
          ))}
        </Select>
        <Select
          aria-label={t("d1.studio.filterOp")}
          value={filterOpDraft}
          onValueChange={(v) => setFilterOpDraft(v as FilterOp)}
          items={opOptions}
        >
          {Object.entries(opOptions).map(([k, label]) => (
            <Select.Option key={k} value={k}>
              {label}
            </Select.Option>
          ))}
        </Select>
        {needsFilterValue && (
          <Input
            aria-label={t("d1.studio.filterValue")}
            placeholder={t("d1.studio.filterValue")}
            value={filterValDraft}
            onChange={(e) => setFilterValDraft(e.target.value)}
            className="min-w-36 flex-1 sm:max-w-xs"
          />
        )}
        <Button type="submit" size="sm" variant="secondary" disabled={!filterColDraft}>
          {t("d1.studio.applyFilter")}
        </Button>
        {appliedFilter && (
          <Button
            type="button"
            size="sm"
            variant="ghost"
            onClick={() => {
              setFilterColDraft("");
              setFilterValDraft("");
              setAppliedFilter(undefined);
              setPage(0);
              setSelected(new Set());
            }}
          >
            {t("common.clear")}
          </Button>
        )}
        <div className="ml-auto flex items-center gap-1.5">
          <Button
            type="button"
            size="sm"
            variant="ghost"
            icon={DownloadSimpleIcon}
            disabled={!data || data.rows.length === 0}
            onClick={() => data && downloadCsv(data.columns, data.rows, `${tableName}.csv`)}
          >
            CSV
          </Button>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            icon={DownloadSimpleIcon}
            disabled={!data || data.rows.length === 0}
            onClick={() => {
              if (!data) return;
              const objs = data.rows.map((r) => Object.fromEntries(data.columns.map((c, i) => [c, r[i]])));
              downloadJson(objs, `${tableName}.json`);
            }}
          >
            JSON
          </Button>
        </div>
      </form>

      {/* Bulk selection bar */}
      {canMutateRow && (
        <BulkBar count={selected.size} onClear={() => setSelected(new Set())}>
          <Button
            type="button"
            size="sm"
            variant="secondary-destructive"
            icon={TrashIcon}
            onClick={() => setConfirmBulkDelete(true)}
          >
            {t("bulk.deleteSelected")}
          </Button>
        </BulkBar>
      )}

      {dataQuery.isPending ? (
        <Loading />
      ) : dataQuery.isError ? (
        <div className="p-4">
          <ErrorBanner error={dataQuery.error} onRetry={() => dataQuery.refetch()} />
        </div>
      ) : !data || data.rows.length === 0 ? (
        <EmptyState
          title={appliedFilter ? t("common.noMatches") : t("d1.studio.noRows")}
          description={appliedFilter ? undefined : t("d1.studio.noRowsHelp")}
        />
      ) : (
        <>
          <div className="overflow-x-auto">
            <Table>
              <Table.Header>
                <Table.Row>
                  {canMutateRow && (
                    <Table.Head className="w-9">
                      <RowCheck
                        checked={allChecked}
                        indeterminate={selected.size > 0 && !allChecked}
                        label={t("bulk.selectAll")}
                        onChange={(checked) => {
                          if (checked) {
                            setSelected(new Set(data.rows.map((_, i) => i)));
                          } else {
                            setSelected(new Set());
                          }
                        }}
                      />
                    </Table.Head>
                  )}
                  {data.columns.map((col) => {
                    const isSorted = sortCol === col;
                    return (
                      <Table.Head key={col}>
                        <button
                          type="button"
                          onClick={() => toggleSort(col)}
                          className="inline-flex items-center gap-1 font-mono text-xs hover:text-kumo-default"
                        >
                          <span>{col}</span>
                          {isSorted &&
                            (sortDir === "ASC" ? <ArrowUpIcon size={12} /> : <ArrowDownIcon size={12} />)}
                        </button>
                      </Table.Head>
                    );
                  })}
                  {canMutateRow && <Table.Head />}
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {data.rows.map((row, rIdx) => {
                  const isChecked = selected.has(rIdx);
                  return (
                    <Table.Row key={data.hasRowid ? String(data.rowids[rIdx] ?? rIdx) : rIdx} className="group">
                      {canMutateRow && (
                        <Table.Cell className="w-9">
                          <RowCheck
                            checked={isChecked}
                            label={t("bulk.selectRow", { index: rIdx + 1 })}
                            onChange={(checked) => {
                              setSelected((prev) => {
                                const next = new Set(prev);
                                if (checked) next.add(rIdx);
                                else next.delete(rIdx);
                                return next;
                              });
                            }}
                          />
                        </Table.Cell>
                      )}
                      {row.map((val, cIdx) => (
                        <Table.Cell key={cIdx} className="max-w-72">
                          {val === null ? (
                            <span className="font-mono text-xs italic text-kumo-subtle">NULL</span>
                          ) : (
                            <span className="block truncate font-mono text-xs" title={formatCellPreview(val)}>
                              {formatCellPreview(val)}
                            </span>
                          )}
                        </Table.Cell>
                      ))}
                      {canMutateRow && (
                        <Table.Cell className="w-px whitespace-nowrap text-right">
                          <div className="inline-flex items-center gap-1 opacity-75 transition-opacity group-hover:opacity-100">
                            <Button
                              type="button"
                              size="sm"
                              variant="ghost"
                              shape="square"
                              aria-label={t("d1.studio.editRow")}
                              onClick={() => setEditingIdx(rIdx)}
                            >
                              <PencilSimpleIcon size={15} />
                            </Button>
                            <Button
                              type="button"
                              size="sm"
                              variant="ghost"
                              shape="square"
                              aria-label={t("d1.studio.deleteRow")}
                              onClick={async () => {
                                try {
                                  await deleteRowIndices([rIdx]);
                                } catch (e) {
                                  notifyFailed(e, t);
                                }
                              }}
                            >
                              <TrashIcon size={15} />
                            </Button>
                          </div>
                        </Table.Cell>
                      )}
                    </Table.Row>
                  );
                })}
              </Table.Body>
            </Table>
          </div>
          {/* Pagination */}
          <div className="flex flex-wrap items-center justify-between gap-2 border-t border-kumo-hairline px-4 py-2.5 text-xs text-kumo-subtle">
            <span className="tabular-nums">
              {t("d1.studio.showingRange", {
                from: f.number(page * PAGE_SIZE + 1),
                to: f.number(Math.min((page + 1) * PAGE_SIZE, data.total)),
                total: f.number(data.total),
              })}
            </span>
            <div className="flex items-center gap-1.5">
              <Button
                type="button"
                size="sm"
                variant="secondary"
                icon={CaretLeftIcon}
                disabled={page === 0}
                onClick={() => {
                  setPage((p) => Math.max(0, p - 1));
                  setSelected(new Set());
                }}
              >
                {t("common.previous")}
              </Button>
              <span className="px-2 tabular-nums">
                {page + 1} / {pageCount}
              </span>
              <Button
                type="button"
                size="sm"
                variant="secondary"
                icon={CaretRightIcon}
                disabled={page + 1 >= pageCount}
                onClick={() => {
                  setPage((p) => p + 1);
                  setSelected(new Set());
                }}
              >
                {t("common.next")}
              </Button>
            </div>
          </div>
        </>
      )}

      {editingIdx !== undefined && data && (
        <RowEditorDrawer
          open
          onOpenChange={(o) => !o && setEditingIdx(undefined)}
          database={database}
          tableName={tableName}
          columns={columns}
          mode="edit"
          initialValues={Object.fromEntries(data.columns.map((c, i) => [c, data.rows[editingIdx][i]]))}
          locator={buildRowLocator(editingIdx) ?? undefined}
          onSaved={() => {
            setEditingIdx(undefined);
            onChanged();
          }}
        />
      )}

      <FormDialog
        open={confirmBulkDelete}
        onOpenChange={setConfirmBulkDelete}
        title={t("d1.studio.deleteRowsTitle", { count: selected.size })}
        description={t("d1.studio.deleteRowsHelp", { count: selected.size, table: tableName })}
        submitLabel={t("bulk.deleteSelected")}
        destructive
        onSubmit={async () => {
          await deleteRowIndices(Array.from(selected));
        }}
      />
    </div>
  );
}

function RowEditorDrawer({
  open,
  onOpenChange,
  database,
  tableName,
  columns,
  mode,
  initialValues,
  locator,
  onSaved,
}: {
  open: boolean;
  onOpenChange: (o: boolean) => void;
  database: string;
  tableName: string;
  columns: TableColumnInfo[];
  mode: "insert" | "edit";
  initialValues?: Record<string, unknown>;
  locator?: { clause: string; params: unknown[] };
  onSaved: () => void;
}) {
  const { t } = useTranslation();
  const { account } = useAccountApi();

  const [values, setValues] = useState<Record<string, string>>(() => {
    const init: Record<string, string> = {};
    for (const c of columns) {
      const v = initialValues?.[c.name];
      if (v === undefined || v === null) init[c.name] = "";
      else if (typeof v === "object") init[c.name] = JSON.stringify(v);
      else init[c.name] = String(v);
    }
    return init;
  });

  const [nullFlags, setNullFlags] = useState<Record<string, boolean>>(() => {
    const init: Record<string, boolean> = {};
    for (const c of columns) {
      if (mode === "edit") {
        init[c.name] = initialValues?.[c.name] === null;
      } else {
        // On insert, auto-nullable or auto-PK columns start unset unless typed
        init[c.name] = false;
      }
    }
    return init;
  });

  const [saving, setSaving] = useState(false);
  const [err, setErr] = useState<string>();

  const save = async () => {
    setSaving(true);
    setErr(undefined);
    try {
      if (mode === "insert") {
        const colsToInsert: string[] = [];
        const params: unknown[] = [];
        for (const c of columns) {
          const isNull = Boolean(nullFlags[c.name]);
          const raw = values[c.name] ?? "";
          // Skip blank auto-increment PK or columns with defaults when user left them empty and didn't explicitly check NULL.
          if (!isNull && raw === "" && (c.pk > 0 || c.dflt_value !== null)) {
            continue;
          }
          colsToInsert.push(quoteIdent(c.name));
          params.push(parseCellInput(raw, c.type, isNull));
        }
        if (colsToInsert.length === 0) {
          await runD1Raw(account, database, `INSERT INTO ${quoteIdent(tableName)} DEFAULT VALUES`);
        } else {
          const placeholders = colsToInsert.map(() => "?").join(", ");
          await runD1Raw(
            account,
            database,
            `INSERT INTO ${quoteIdent(tableName)} (${colsToInsert.join(", ")}) VALUES (${placeholders})`,
            params,
          );
        }
        notifyDone(t("d1.studio.rowInserted"));
      } else {
        if (!locator) throw new Error("Row locator unavailable");
        const sets = columns.map((c) => `${quoteIdent(c.name)} = ?`);
        const params = columns.map((c) => parseCellInput(values[c.name] ?? "", c.type, Boolean(nullFlags[c.name])));
        await runD1Raw(
          account,
          database,
          `UPDATE ${quoteIdent(tableName)} SET ${sets.join(", ")} WHERE ${locator.clause}`,
          [...params, ...locator.params],
        );
        notifyDone(t("d1.studio.rowUpdated"));
      }
      onSaved();
      onOpenChange(false);
    } catch (e) {
      setErr(errorText(e, t));
    } finally {
      setSaving(false);
    }
  };

  return (
    <Drawer
      open={open}
      onOpenChange={onOpenChange}
      busy={saving}
      title={mode === "insert" ? t("d1.studio.addRowTitle", { table: tableName }) : t("d1.studio.editRowTitle", { table: tableName })}
      description={mode === "insert" ? t("d1.studio.addRowHelp") : undefined}
      footer={
        <>
          <span />
          <div className="flex items-center gap-2">
            <Button type="button" variant="secondary" disabled={saving} onClick={() => onOpenChange(false)}>
              {t("common.cancel")}
            </Button>
            <Button type="button" variant="primary" loading={saving} onClick={save}>
              {mode === "insert" ? t("d1.studio.insertRow") : t("common.save")}
            </Button>
          </div>
        </>
      }
    >
      <div className="flex flex-col gap-4">
        {err && <Banner variant="error" icon={<WarningCircleIcon weight="fill" />} description={err} />}
        {columns.map((c) => {
          const isNull = Boolean(nullFlags[c.name]);
          const val = values[c.name] ?? "";
          const multiline = val.includes("\n") || val.length > 80;
          return (
            <div key={c.name} className="flex flex-col gap-1.5 rounded-lg border border-kumo-hairline bg-kumo-canvas/40 p-3">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex flex-wrap items-center gap-1.5">
                  <Mono className="text-sm font-medium">{c.name}</Mono>
                  <Badge variant="neutral">{c.type || "ANY"}</Badge>
                  {c.pk > 0 && <Badge variant="info">PK</Badge>}
                  {c.notnull === 1 && <Badge variant="warning">{t("d1.studio.notNull")}</Badge>}
                </div>
                {c.notnull === 0 && (
                  <label className="inline-flex cursor-pointer items-center gap-1.5 text-xs text-kumo-subtle">
                    <input
                      type="checkbox"
                      checked={isNull}
                      onChange={(e) => setNullFlags((prev) => ({ ...prev, [c.name]: e.target.checked }))}
                      className="size-3.5 accent-kumo-brand"
                    />
                    <span>NULL</span>
                  </label>
                )}
              </div>
              {multiline ? (
                <InputArea
                  aria-label={c.name}
                  value={isNull ? "" : val}
                  onValueChange={(v) => {
                    setNullFlags((prev) => ({ ...prev, [c.name]: false }));
                    setValues((prev) => ({ ...prev, [c.name]: v }));
                  }}
                  rows={4}
                  disabled={isNull}
                  placeholder={isNull ? "NULL" : c.dflt_value !== null ? `Default: ${String(c.dflt_value)}` : ""}
                  className="font-mono text-xs"
                />
              ) : (
                <Input
                  aria-label={c.name}
                  value={isNull ? "" : val}
                  onChange={(e) => {
                    setNullFlags((prev) => ({ ...prev, [c.name]: false }));
                    setValues((prev) => ({ ...prev, [c.name]: e.target.value }));
                  }}
                  disabled={isNull}
                  placeholder={isNull ? "NULL" : c.dflt_value !== null ? `Default: ${String(c.dflt_value)}` : ""}
                />
              )}
            </div>
          );
        })}
      </div>
    </Drawer>
  );
}

function TableSchemaView({
  database,
  object,
  columns,
  isPending,
  error,
  onColumnAdded,
}: {
  database: string;
  object: SchemaObject;
  columns: TableColumnInfo[];
  isPending: boolean;
  error: unknown;
  onColumnAdded: () => void;
}) {
  const { t } = useTranslation();
  const [addingCol, setAddingCol] = useState(false);

  if (isPending) return <Loading />;
  if (error) {
    return (
      <div className="p-4">
        <ErrorBanner error={error} />
      </div>
    );
  }

  return (
    <div className="flex flex-col gap-4 p-4">
      <div className="flex items-center justify-between gap-2">
        <span className="text-sm font-medium">{t("d1.studio.columns")}</span>
        {object.type !== "view" && (
          <Button size="sm" variant="secondary" icon={PlusIcon} onClick={() => setAddingCol(true)}>
            {t("d1.studio.addColumn")}
          </Button>
        )}
      </div>
      <div className="overflow-x-auto rounded-lg border border-kumo-hairline">
        <Table>
          <Table.Header>
            <Table.Row>
              <Table.Head>#</Table.Head>
              <Table.Head>{t("common.name")}</Table.Head>
              <Table.Head>{t("common.type")}</Table.Head>
              <Table.Head>{t("d1.studio.constraints")}</Table.Head>
              <Table.Head>{t("d1.studio.defaultValue")}</Table.Head>
            </Table.Row>
          </Table.Header>
          <Table.Body>
            {columns.map((c) => (
              <Table.Row key={c.cid}>
                <Table.Cell className="text-kumo-subtle tabular-nums">{c.cid}</Table.Cell>
                <Table.Cell>
                  <Mono>{c.name}</Mono>
                </Table.Cell>
                <Table.Cell>
                  <Badge variant="neutral">{c.type || "ANY"}</Badge>
                </Table.Cell>
                <Table.Cell>
                  <div className="flex flex-wrap gap-1">
                    {c.pk > 0 && <Badge variant="info">{t("d1.studio.primaryKey")}</Badge>}
                    {c.notnull === 1 && <Badge variant="warning">{t("d1.studio.notNull")}</Badge>}
                    {c.pk === 0 && c.notnull === 0 && <span className="text-kumo-subtle">—</span>}
                  </div>
                </Table.Cell>
                <Table.Cell>
                  {c.dflt_value === null ? (
                    <span className="text-kumo-subtle">—</span>
                  ) : (
                    <Mono>{String(c.dflt_value)}</Mono>
                  )}
                </Table.Cell>
              </Table.Row>
            ))}
          </Table.Body>
        </Table>
      </div>
      {object.sql && (
        <div className="flex flex-col gap-2">
          <div className="flex items-center justify-between gap-2">
            <span className="text-sm font-medium">{t("d1.definition")}</span>
            <CopyChip value={object.sql} label={t("common.copy")} />
          </div>
          <Code lang="ts" code={object.sql} />
        </div>
      )}
      <AddColumnDialog
        open={addingCol}
        onOpenChange={setAddingCol}
        database={database}
        tableName={object.name}
        onAdded={onColumnAdded}
      />
    </div>
  );
}

type IndexRow = {
  name: string;
  unique: boolean;
  origin: string;
  columns: string[];
};

function TableIndexesView({
  database,
  tableName,
  columns,
}: {
  database: string;
  tableName: string;
  columns: TableColumnInfo[];
}) {
  const { t } = useTranslation();
  const { account } = useAccountApi();
  const qc = useQueryClient();
  const [creating, setCreating] = useState(false);
  const [dropping, setDropping] = useState<string>();

  const indexes = useQuery({
    queryKey: [account, "d1-table-indexes", database, tableName],
    queryFn: async (): Promise<IndexRow[]> => {
      const list = await runD1Raw(account, database, `PRAGMA index_list(${quoteIdent(tableName)})`);
      const out: IndexRow[] = [];
      for (const row of list.results.rows) {
        const name = String(row[1]);
        const unique = Number(row[2]) === 1;
        const origin = String(row[3] ?? "c");
        const info = await runD1Raw(account, database, `PRAGMA index_info(${quoteIdent(name)})`);
        const cols = info.results.rows.map((r) => String(r[2] ?? "")).filter(Boolean);
        out.push({ name, unique, origin, columns: cols });
      }
      return out;
    },
  });

  const refresh = () => qc.invalidateQueries({ queryKey: [account, "d1-table-indexes", database, tableName] });

  return (
    <div className="flex flex-col gap-4 p-4">
      <div className="flex items-center justify-between gap-2">
        <span className="text-sm font-medium">{t("d1.studio.indexes")}</span>
        <Button size="sm" variant="secondary" icon={PlusIcon} onClick={() => setCreating(true)} disabled={columns.length === 0}>
          {t("d1.studio.createIndex")}
        </Button>
      </div>
      <Async
        query={indexes}
        empty={(list) => list.length === 0}
        emptyState={<EmptyState title={t("d1.studio.noIndexes")} />}
      >
        {(list) => (
          <div className="overflow-x-auto rounded-lg border border-kumo-hairline">
            <Table>
              <Table.Header>
                <Table.Row>
                  <Table.Head>{t("common.name")}</Table.Head>
                  <Table.Head>{t("d1.studio.columns")}</Table.Head>
                  <Table.Head>{t("d1.studio.unique")}</Table.Head>
                  <Table.Head />
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {list.map((idx) => (
                  <Table.Row key={idx.name}>
                    <Table.Cell>
                      <Mono>{idx.name}</Mono>
                    </Table.Cell>
                    <Table.Cell>
                      <div className="flex flex-wrap gap-1">
                        {idx.columns.map((c) => (
                          <Badge key={c} variant="neutral">
                            {c}
                          </Badge>
                        ))}
                      </div>
                    </Table.Cell>
                    <Table.Cell>
                      {idx.unique ? <Badge variant="info">UNIQUE</Badge> : <span className="text-kumo-subtle">—</span>}
                    </Table.Cell>
                    <Table.Cell className="w-px text-right whitespace-nowrap">
                      {idx.origin === "c" && (
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          aria-label={t("d1.studio.dropIndex")}
                          onClick={() => setDropping(idx.name)}
                        >
                          <TrashIcon size={15} />
                        </Button>
                      )}
                    </Table.Cell>
                  </Table.Row>
                ))}
              </Table.Body>
            </Table>
          </div>
        )}
      </Async>

      <CreateIndexDialog
        open={creating}
        onOpenChange={setCreating}
        database={database}
        tableName={tableName}
        columns={columns}
        onCreated={refresh}
      />

      <ConfirmDelete
        open={dropping !== undefined}
        onOpenChange={(o) => !o && setDropping(undefined)}
        kind={t("d1.studio.indexKind")}
        name={dropping ?? ""}
        onConfirm={async () => {
          await runD1Raw(account, database, `DROP INDEX ${quoteIdent(dropping!)}`);
          notifyDone(t("d1.studio.dropped", { name: dropping! }));
          refresh();
        }}
      />
    </div>
  );
}

const DEFAULT_COLUMNS: ColumnDraft[] = [
  { name: "id", type: "INTEGER", primaryKey: true, autoIncrement: true, notNull: true, unique: false, defaultValue: "" },
  { name: "name", type: "TEXT", primaryKey: false, autoIncrement: false, notNull: true, unique: false, defaultValue: "" },
  {
    name: "created_at",
    type: "TEXT",
    primaryKey: false,
    autoIncrement: false,
    notNull: true,
    unique: false,
    defaultValue: "CURRENT_TIMESTAMP",
  },
];

function CreateTableDialog({
  open,
  onOpenChange,
  database,
  onCreated,
}: {
  open: boolean;
  onOpenChange: (o: boolean) => void;
  database: string;
  onCreated: (tableName: string) => Promise<void> | void;
}) {
  const { t } = useTranslation();
  const { account } = useAccountApi();
  const [tableName, setTableName] = useState("");
  const [cols, setCols] = useState<ColumnDraft[]>(DEFAULT_COLUMNS);

  const validCols = cols.filter((c) => validIdent(c.name));
  const uniqueNames = new Set(validCols.map((c) => c.name.trim().toLowerCase())).size === validCols.length;
  const canSubmit = validIdent(tableName) && validCols.length > 0 && validCols.length === cols.length && uniqueNames;
  const previewSql = canSubmit ? buildCreateTableSql(tableName, cols) : "";

  const updateCol = (idx: number, patch: Partial<ColumnDraft>) => {
    setCols((prev) => prev.map((c, i) => (i === idx ? { ...c, ...patch } : c)));
  };

  return (
    <FormDialog
      open={open}
      onOpenChange={(o) => {
        onOpenChange(o);
        if (!o) {
          setTableName("");
          setCols(DEFAULT_COLUMNS);
        }
      }}
      title={t("d1.studio.createTable")}
      description={t("d1.studio.createTableHelp")}
      size="xl"
      submitLabel={t("common.create")}
      disabled={!canSubmit}
      onSubmit={async () => {
        await runD1Raw(account, database, previewSql);
        notifyDone(t("d1.studio.tableCreated", { name: tableName.trim() }));
        await onCreated(tableName.trim());
      }}
    >
      <Input
        label={t("d1.studio.tableName")}
        placeholder="users"
        value={tableName}
        onChange={(e) => setTableName(e.target.value)}
        autoComplete="off"
      />

      <div className="flex flex-col gap-2">
        <div className="flex items-center justify-between">
          <span className="text-sm font-medium">{t("d1.studio.columns")}</span>
          <Button
            type="button"
            size="sm"
            variant="secondary"
            icon={PlusIcon}
            onClick={() =>
              setCols((prev) => [
                ...prev,
                { name: "", type: "TEXT", primaryKey: false, autoIncrement: false, notNull: false, unique: false, defaultValue: "" },
              ])
            }
          >
            {t("d1.studio.addColumn")}
          </Button>
        </div>

        <div className="flex max-h-72 flex-col gap-2 overflow-y-auto pr-1">
          {cols.map((col, idx) => (
            <div key={idx} className="flex flex-col gap-2 rounded-lg border border-kumo-hairline bg-kumo-canvas/50 p-3">
              <div className="grid grid-cols-1 gap-2 sm:grid-cols-[1fr_130px_1fr_auto]">
                <Input
                  aria-label={t("d1.studio.columnName")}
                  placeholder={t("d1.studio.columnName")}
                  value={col.name}
                  onChange={(e) => updateCol(idx, { name: e.target.value })}
                />
                <Select
                  aria-label={t("common.type")}
                  value={col.type}
                  onValueChange={(v) => updateCol(idx, { type: v as SqliteType })}
                  items={Object.fromEntries(SQLITE_TYPES.map((ty) => [ty, ty]))}
                >
                  {SQLITE_TYPES.map((ty) => (
                    <Select.Option key={ty} value={ty}>
                      {ty}
                    </Select.Option>
                  ))}
                </Select>
                <Input
                  aria-label={t("d1.studio.defaultValue")}
                  placeholder={t("d1.studio.defaultPlaceholder")}
                  value={col.defaultValue}
                  onChange={(e) => updateCol(idx, { defaultValue: e.target.value })}
                />
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  shape="square"
                  disabled={cols.length <= 1}
                  aria-label={t("common.remove")}
                  onClick={() => setCols((prev) => prev.filter((_, i) => i !== idx))}
                >
                  <TrashIcon size={15} />
                </Button>
              </div>
              <div className="flex flex-wrap items-center gap-4 text-xs text-kumo-subtle">
                <label className="inline-flex cursor-pointer items-center gap-1.5">
                  <input
                    type="checkbox"
                    checked={col.primaryKey}
                    onChange={(e) => updateCol(idx, { primaryKey: e.target.checked })}
                    className="size-3.5 accent-kumo-brand"
                  />
                  <span>{t("d1.studio.primaryKey")}</span>
                </label>
                {col.primaryKey && col.type === "INTEGER" && (
                  <label className="inline-flex cursor-pointer items-center gap-1.5">
                    <input
                      type="checkbox"
                      checked={col.autoIncrement}
                      onChange={(e) => updateCol(idx, { autoIncrement: e.target.checked })}
                      className="size-3.5 accent-kumo-brand"
                    />
                    <span>AUTOINCREMENT</span>
                  </label>
                )}
                <label className="inline-flex cursor-pointer items-center gap-1.5">
                  <input
                    type="checkbox"
                    checked={col.notNull}
                    onChange={(e) => updateCol(idx, { notNull: e.target.checked })}
                    className="size-3.5 accent-kumo-brand"
                  />
                  <span>{t("d1.studio.notNull")}</span>
                </label>
                <label className="inline-flex cursor-pointer items-center gap-1.5">
                  <input
                    type="checkbox"
                    checked={col.unique}
                    onChange={(e) => updateCol(idx, { unique: e.target.checked })}
                    className="size-3.5 accent-kumo-brand"
                  />
                  <span>UNIQUE</span>
                </label>
              </div>
            </div>
          ))}
        </div>
      </div>

      {previewSql && (
        <div className="flex flex-col gap-1">
          <span className="text-xs font-medium text-kumo-subtle">{t("d1.studio.sqlPreview")}</span>
          <pre className="max-h-36 overflow-auto rounded-md border border-kumo-hairline bg-kumo-canvas p-3 font-mono text-xs">
            {previewSql}
          </pre>
        </div>
      )}
    </FormDialog>
  );
}

function AddColumnDialog({
  open,
  onOpenChange,
  database,
  tableName,
  onAdded,
}: {
  open: boolean;
  onOpenChange: (o: boolean) => void;
  database: string;
  tableName: string;
  onAdded: () => void;
}) {
  const { t } = useTranslation();
  const { account } = useAccountApi();
  const [col, setCol] = useState<ColumnDraft>({
    name: "",
    type: "TEXT",
    primaryKey: false,
    autoIncrement: false,
    notNull: false,
    unique: false,
    defaultValue: "",
  });

  // SQLite requires a DEFAULT when adding a NOT NULL column to a table with rows.
  const canSubmit = validIdent(col.name) && (!col.notNull || col.defaultValue.trim() !== "");
  const sql = canSubmit ? buildAddColumnSql(tableName, col) : "";

  return (
    <FormDialog
      open={open}
      onOpenChange={(o) => {
        onOpenChange(o);
        if (!o) {
          setCol({
            name: "",
            type: "TEXT",
            primaryKey: false,
            autoIncrement: false,
            notNull: false,
            unique: false,
            defaultValue: "",
          });
        }
      }}
      title={t("d1.studio.addColumnTitle", { table: tableName })}
      submitLabel={t("common.add")}
      disabled={!canSubmit}
      onSubmit={async () => {
        await runD1Raw(account, database, sql);
        notifyDone(t("d1.studio.columnAdded", { name: col.name.trim() }));
        onAdded();
      }}
    >
      <Input
        label={t("d1.studio.columnName")}
        value={col.name}
        onChange={(e) => setCol((c) => ({ ...c, name: e.target.value }))}
        autoComplete="off"
      />
      <Select
        label={t("common.type")}
        value={col.type}
        onValueChange={(v) => setCol((c) => ({ ...c, type: v as SqliteType }))}
        items={Object.fromEntries(SQLITE_TYPES.map((ty) => [ty, ty]))}
      >
        {SQLITE_TYPES.map((ty) => (
          <Select.Option key={ty} value={ty}>
            {ty}
          </Select.Option>
        ))}
      </Select>
      <Input
        label={t("d1.studio.defaultValue")}
        description={col.notNull ? t("d1.studio.notNullDefaultHint") : undefined}
        placeholder={t("d1.studio.defaultPlaceholder")}
        value={col.defaultValue}
        onChange={(e) => setCol((c) => ({ ...c, defaultValue: e.target.value }))}
      />
      <Switch
        label="NOT NULL"
        checked={col.notNull}
        onClick={() => setCol((c) => ({ ...c, notNull: !c.notNull }))}
      />
      {sql && (
        <pre className="overflow-auto rounded-md border border-kumo-hairline bg-kumo-canvas p-3 font-mono text-xs">
          {sql}
        </pre>
      )}
    </FormDialog>
  );
}

function CreateIndexDialog({
  open,
  onOpenChange,
  database,
  tableName,
  columns,
  onCreated,
}: {
  open: boolean;
  onOpenChange: (o: boolean) => void;
  database: string;
  tableName: string;
  columns: TableColumnInfo[];
  onCreated: () => void;
}) {
  const { t } = useTranslation();
  const { account } = useAccountApi();
  const [name, setName] = useState("");
  const [unique, setUnique] = useState(false);
  const [picked, setPicked] = useState<string[]>([]);

  const canSubmit = validIdent(name) && picked.length > 0;
  const sql = canSubmit ? buildCreateIndexSql(tableName, name, picked, unique) : "";

  return (
    <FormDialog
      open={open}
      onOpenChange={(o) => {
        onOpenChange(o);
        if (!o) {
          setName("");
          setUnique(false);
          setPicked([]);
        }
      }}
      title={t("d1.studio.createIndex")}
      submitLabel={t("common.create")}
      disabled={!canSubmit}
      onSubmit={async () => {
        await runD1Raw(account, database, sql);
        notifyDone(t("d1.studio.indexCreated", { name: name.trim() }));
        onCreated();
      }}
    >
      <Input
        label={t("common.name")}
        placeholder={`idx_${tableName}_col`}
        value={name}
        onChange={(e) => setName(e.target.value)}
        autoComplete="off"
      />
      <div className="flex flex-col gap-2">
        <span className="text-sm font-medium">{t("d1.studio.columns")}</span>
        <div className="flex flex-wrap gap-2">
          {columns.map((c) => {
            const active = picked.includes(c.name);
            return (
              <Button
                key={c.name}
                type="button"
                size="sm"
                variant={active ? "primary" : "secondary"}
                onClick={() =>
                  setPicked((prev) => (prev.includes(c.name) ? prev.filter((x) => x !== c.name) : [...prev, c.name]))
                }
              >
                <Mono>{c.name}</Mono>
              </Button>
            );
          })}
        </div>
      </div>
      <Switch label="UNIQUE" checked={unique} onClick={() => setUnique((u) => !u)} />
      {sql && (
        <pre className="overflow-auto rounded-md border border-kumo-hairline bg-kumo-canvas p-3 font-mono text-xs">
          {sql}
        </pre>
      )}
    </FormDialog>
  );
}
