import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { Input } from "@cloudflare/kumo/components/input";
import { Switch } from "@cloudflare/kumo/components/switch";
import { PlusIcon, TrashIcon } from "@phosphor-icons/react";
import { useTranslation } from "react-i18next";

import type { ApiKeySlotSummary } from "../lib/types";

export type KeyPoolDraftRow = {
  /** Existing server slot id when editing; undefined for newly added rows. */
  id?: string;
  /** Masked preview of existing server secret (e.g. `sk-p…1234`). */
  masked?: string;
  label: string;
  /** Plaintext secret typed by the user (empty means "keep existing" when `id` is set). */
  secret: string;
  enabled: boolean;
};

export function initKeyPoolDraft(existing?: ApiKeySlotSummary[]): KeyPoolDraftRow[] {
  if (existing && existing.length > 0) {
    return existing.map((k) => ({
      id: k.id,
      masked: k.masked,
      label: k.label,
      secret: "",
      enabled: k.enabled,
    }));
  }
  return [{ label: "", secret: "", enabled: true }];
}

export function buildKeyPoolPayload(rows: KeyPoolDraftRow[]) {
  return rows
    .filter((r) => Boolean(r.id) || r.secret.trim().length > 0)
    .map((r, idx) => ({
      id: r.id,
      label: r.label.trim() || `Key #${idx + 1}`,
      secret: r.secret.trim() ? r.secret.trim() : null,
      enabled: r.enabled,
    }));
}

export function firstEnteredSecret(rows: KeyPoolDraftRow[]): string | null {
  for (const r of rows) {
    if (r.enabled && r.secret.trim()) return r.secret.trim();
  }
  return null;
}

export function AiKeyPoolEditor({
  rows,
  onChange,
  optional,
}: {
  rows: KeyPoolDraftRow[];
  onChange: (next: KeyPoolDraftRow[]) => void;
  optional?: boolean;
}) {
  const { t } = useTranslation();
  const activeCount = rows.filter((r) => r.enabled && (Boolean(r.id) || r.secret.trim().length > 0)).length;
  const multiMode = rows.length > 1 || rows.some((r) => Boolean(r.id));

  const updateRow = (idx: number, patch: Partial<KeyPoolDraftRow>) => {
    onChange(rows.map((r, i) => (i === idx ? { ...r, ...patch } : r)));
  };

  const addRow = () => {
    onChange([...rows, { label: `Key #${rows.length + 1}`, secret: "", enabled: true }]);
  };

  const removeRow = (idx: number) => {
    const next = rows.filter((_, i) => i !== idx);
    onChange(next.length > 0 ? next : [{ label: "", secret: "", enabled: true }]);
  };

  return (
    <div className="flex flex-col gap-2">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-sm font-medium text-kumo-default">
            {optional ? t("ai.apiKeyOptional") : t("ai.apiKeySecret")}
          </span>
          {activeCount > 1 && (
            <Badge variant="info" className="tabular-nums">
              {t("ai.keyPoolActiveHint", { count: activeCount })}
            </Badge>
          )}
        </div>
        <Button type="button" size="sm" variant="secondary" icon={PlusIcon} onClick={addRow}>
          {t("ai.addApiKey")}
        </Button>
      </div>

      {!multiMode ? (
        <Input
          aria-label={t("ai.apiKeySecret")}
          type="password"
          placeholder={t("ai.apiKeyPlaceholder")}
          value={rows[0]?.secret ?? ""}
          onChange={(e) => updateRow(0, { secret: e.target.value })}
        />
      ) : (
        <div className="flex flex-col gap-2 rounded-lg border border-kumo-hairline bg-kumo-canvas p-2.5">
          {rows.map((row, idx) => (
            <div
              key={row.id ?? `new-${idx}`}
              className="grid grid-cols-1 items-center gap-2 sm:grid-cols-[minmax(0,0.45fr)_minmax(0,1fr)_auto_auto]"
            >
              <Input
                aria-label={t("ai.keyLabelPlaceholder")}
                placeholder={`${t("ai.keyLabelPlaceholder")} #${idx + 1}`}
                value={row.label}
                onChange={(e) => updateRow(idx, { label: e.target.value })}
                className="w-full"
              />
              <Input
                aria-label={t("ai.apiKeySecret")}
                type="password"
                placeholder={
                  row.masked
                    ? t("ai.keyKeepMasked", { masked: row.masked })
                    : t("ai.apiKeyPlaceholder")
                }
                value={row.secret}
                onChange={(e) => updateRow(idx, { secret: e.target.value })}
                className="w-full"
              />
              <Switch
                aria-label={t("edge.enabled")}
                checked={row.enabled}
                onCheckedChange={(v) => updateRow(idx, { enabled: v })}
              />
              <Button
                type="button"
                size="sm"
                variant="ghost"
                shape="square"
                aria-label={t("common.remove")}
                onClick={() => removeRow(idx)}
              >
                <TrashIcon size={15} />
              </Button>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
