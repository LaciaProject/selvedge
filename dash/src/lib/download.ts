/** Trigger a client-side file download from a Blob. */
export function downloadBlob(blob: Blob, filename: string) {
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  a.click();
  setTimeout(() => URL.revokeObjectURL(url), 10_000);
}

/** Trigger a client-side text file download. */
export function downloadText(content: string, filename: string, mime = "text/plain;charset=utf-8") {
  downloadBlob(new Blob([content], { type: mime }), filename);
}

/** Serialize data as pretty-printed JSON and trigger a download. */
export function downloadJson(data: unknown, filename: string) {
  downloadText(JSON.stringify(data, null, 2), filename, "application/json;charset=utf-8");
}

function escapeCsvCell(value: unknown): string {
  if (value === null || value === undefined) return "";
  const raw = typeof value === "object" ? JSON.stringify(value) : String(value);
  if (/[",\r\n]/.test(raw)) {
    return `"${raw.replaceAll('"', '""')}"`;
  }
  return raw;
}

/** Convert tabular columns + rows to RFC 4180 CSV text. */
export function toCsv(columns: string[], rows: unknown[][]): string {
  const header = columns.map(escapeCsvCell).join(",");
  const body = rows.map((r) => r.map(escapeCsvCell).join(","));
  return [header, ...body].join("\r\n");
}

/** Export tabular columns + rows as a `.csv` file. */
export function downloadCsv(columns: string[], rows: unknown[][], filename: string) {
  downloadText(toCsv(columns, rows), filename, "text/csv;charset=utf-8");
}
