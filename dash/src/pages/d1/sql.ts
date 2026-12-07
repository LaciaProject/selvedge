export const SQLITE_TYPES = ["TEXT", "INTEGER", "REAL", "NUMERIC", "BLOB"] as const;
export type SqliteType = (typeof SQLITE_TYPES)[number];

export type ColumnDraft = {
  name: string;
  type: SqliteType;
  primaryKey: boolean;
  autoIncrement: boolean;
  notNull: boolean;
  unique: boolean;
  defaultValue: string;
};

export type TableColumnInfo = {
  cid: number;
  name: string;
  type: string;
  notnull: number;
  dflt_value: unknown;
  pk: number;
};

export type FilterOp = "eq" | "neq" | "like" | "gt" | "lt" | "is_null" | "not_null";

/** Safely quote a SQLite identifier using standard double-quote escaping. */
export function quoteIdent(name: string): string {
  return `"${name.replaceAll('"', '""')}"`;
}

/** Validate a simple identifier name for visual builders. */
export function validIdent(name: string): boolean {
  const s = name.trim();
  return s.length > 0 && s.length <= 128 && !s.includes("\0") && !s.startsWith("sqlite_");
}

function formatDefaultLiteral(raw: string, type: SqliteType): string {
  const trimmed = raw.trim();
  if (!trimmed) return "";
  // Allow common SQLite expressions / keywords unquoted.
  const upper = trimmed.toUpperCase();
  if (
    upper === "NULL" ||
    upper === "CURRENT_TIMESTAMP" ||
    upper === "CURRENT_DATE" ||
    upper === "CURRENT_TIME" ||
    (trimmed.startsWith("(") && trimmed.endsWith(")")) ||
    (trimmed.startsWith("'") && trimmed.endsWith("'"))
  ) {
    return trimmed;
  }
  if ((type === "INTEGER" || type === "REAL" || type === "NUMERIC") && /^-?\d+(?:\.\d+)?$/.test(trimmed)) {
    return trimmed;
  }
  return `'${trimmed.replaceAll("'", "''")}'`;
}

/** Build a `CREATE TABLE` DDL statement from visual column drafts. */
export function buildCreateTableSql(tableName: string, columns: ColumnDraft[]): string {
  const validCols = columns.filter((c) => c.name.trim() !== "");
  const pkCols = validCols.filter((c) => c.primaryKey);
  const inlinePk = pkCols.length === 1;

  const lines = validCols.map((c) => {
    const parts = [quoteIdent(c.name.trim()), c.type];
    if (inlinePk && c.primaryKey) {
      parts.push("PRIMARY KEY");
      if (c.autoIncrement && c.type === "INTEGER") {
        parts.push("AUTOINCREMENT");
      }
    }
    if (c.notNull && !(inlinePk && c.primaryKey)) {
      parts.push("NOT NULL");
    }
    if (c.unique && !(inlinePk && c.primaryKey)) {
      parts.push("UNIQUE");
    }
    const def = formatDefaultLiteral(c.defaultValue, c.type);
    if (def) {
      parts.push(`DEFAULT ${def}`);
    }
    return `  ${parts.join(" ")}`;
  });

  if (pkCols.length > 1) {
    lines.push(`  PRIMARY KEY (${pkCols.map((c) => quoteIdent(c.name.trim())).join(", ")})`);
  }

  return `CREATE TABLE ${quoteIdent(tableName.trim())} (\n${lines.join(",\n")}\n);`;
}

/** Build an `ALTER TABLE ... ADD COLUMN` statement from a column draft. */
export function buildAddColumnSql(tableName: string, col: ColumnDraft): string {
  const parts = [quoteIdent(col.name.trim()), col.type];
  if (col.notNull) parts.push("NOT NULL");
  const def = formatDefaultLiteral(col.defaultValue, col.type);
  if (def) parts.push(`DEFAULT ${def}`);
  return `ALTER TABLE ${quoteIdent(tableName)} ADD COLUMN ${parts.join(" ")};`;
}

/** Build a `CREATE [UNIQUE] INDEX` statement. */
export function buildCreateIndexSql(tableName: string, indexName: string, columns: string[], unique: boolean): string {
  const cols = columns.map((c) => quoteIdent(c)).join(", ");
  return `CREATE ${unique ? "UNIQUE " : ""}INDEX ${quoteIdent(indexName.trim())} ON ${quoteIdent(tableName)} (${cols});`;
}

/** Convert a form string value into a typed SQLite bind parameter. */
export function parseCellInput(raw: string, colType: string, isNull: boolean): unknown {
  if (isNull) return null;
  const upper = (colType || "").toUpperCase();
  const trimmed = raw.trim();
  if (upper.includes("INT") && /^-?\d+$/.test(trimmed)) {
    const n = Number(trimmed);
    if (Number.isSafeInteger(n)) return n;
  }
  if ((upper.includes("REAL") || upper.includes("FLOA") || upper.includes("DOUB") || upper.includes("NUM")) && /^-?\d+(?:\.\d+)?$/.test(trimmed)) {
    const n = Number(trimmed);
    if (Number.isFinite(n)) return n;
  }
  return raw;
}

/** Build a parameterized WHERE clause for the visual data filter bar. */
export function buildWhereClause(column: string, op: FilterOp, value: string): { clause: string; params: unknown[] } {
  if (!column) return { clause: "", params: [] };
  const id = quoteIdent(column);
  switch (op) {
    case "is_null":
      return { clause: ` WHERE ${id} IS NULL`, params: [] };
    case "not_null":
      return { clause: ` WHERE ${id} IS NOT NULL`, params: [] };
    case "eq":
      return { clause: ` WHERE ${id} = ?`, params: [value] };
    case "neq":
      return { clause: ` WHERE ${id} != ?`, params: [value] };
    case "like":
      return { clause: ` WHERE CAST(${id} AS TEXT) LIKE ?`, params: [value.includes("%") ? value : `%${value}%`] };
    case "gt":
      return { clause: ` WHERE ${id} > ?`, params: [/^-?\d+(?:\.\d+)?$/.test(value.trim()) ? Number(value) : value] };
    case "lt":
      return { clause: ` WHERE ${id} < ?`, params: [/^-?\d+(?:\.\d+)?$/.test(value.trim()) ? Number(value) : value] };
  }
}

export function formatCellPreview(v: unknown): string {
  if (v === null || v === undefined) return "NULL";
  if (typeof v === "object") return JSON.stringify(v);
  return String(v);
}

const HISTORY_LIMIT = 20;

export type SqlHistoryEntry = {
  sql: string;
  at: string;
};

function historyKey(database: string): string {
  return `selvedge.d1.history.${database}`;
}

export function loadSqlHistory(database: string): SqlHistoryEntry[] {
  try {
    const raw = localStorage.getItem(historyKey(database));
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter(
      (e): e is SqlHistoryEntry => Boolean(e && typeof e.sql === "string" && typeof e.at === "string"),
    );
  } catch {
    return [];
  }
}

export function pushSqlHistory(database: string, sql: string): SqlHistoryEntry[] {
  const normalized = sql.trim();
  if (!normalized) return loadSqlHistory(database);
  const prev = loadSqlHistory(database).filter((e) => e.sql.trim() !== normalized);
  const next = [{ sql: normalized, at: new Date().toISOString() }, ...prev].slice(0, HISTORY_LIMIT);
  try {
    localStorage.setItem(historyKey(database), JSON.stringify(next));
  } catch {
    // Ignore storage quota / private-mode errors.
  }
  return next;
}

export function clearSqlHistory(database: string): void {
  try {
    localStorage.removeItem(historyKey(database));
  } catch {
    // Ignore storage errors.
  }
}
