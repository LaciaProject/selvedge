import { Switch } from "@cloudflare/kumo/components/switch";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";

import type { AccessLevel, TokenPermissions } from "../lib/types";

export const RESOURCE_KEYS = [
  "workers",
  "kv",
  "d1",
  "r2",
  "queues",
  "containers",
  "edge",
  "access",
  "observability",
  "ai_gateway",
  "account",
] as const;

export type ResourceKey = (typeof RESOURCE_KEYS)[number];

export function emptyTokenPermissions(): TokenPermissions {
  return {
    workers: "none",
    kv: "none",
    d1: "none",
    r2: "none",
    queues: "none",
    containers: "none",
    edge: "none",
    access: "none",
    observability: "none",
    ai_gateway: "none",
    account: "none",
    ai_gateway_run: false,
    ai_gateway_ids: [],
  };
}

export function presetPermissions(
  preset: "full" | "deploy" | "read" | "ai_gateway" | "r2_only",
): TokenPermissions {
  if (preset === "full") {
    return {
      workers: "write",
      kv: "write",
      d1: "write",
      r2: "write",
      queues: "write",
      containers: "write",
      edge: "write",
      access: "write",
      observability: "write",
      ai_gateway: "write",
      account: "write",
      ai_gateway_run: true,
      ai_gateway_ids: [],
    };
  }
  if (preset === "deploy") {
    return {
      workers: "write",
      kv: "write",
      d1: "write",
      r2: "write",
      queues: "write",
      containers: "write",
      edge: "write",
      access: "write",
      observability: "write",
      ai_gateway: "write",
      account: "read",
      ai_gateway_run: true,
      ai_gateway_ids: [],
    };
  }
  if (preset === "read") {
    return {
      workers: "read",
      kv: "read",
      d1: "read",
      r2: "read",
      queues: "read",
      containers: "read",
      edge: "read",
      access: "read",
      observability: "read",
      ai_gateway: "read",
      account: "read",
      ai_gateway_run: true,
      ai_gateway_ids: [],
    };
  }
  if (preset === "ai_gateway") {
    return { ...emptyTokenPermissions(), ai_gateway_run: true };
  }
  return { ...emptyTokenPermissions(), r2: "write" };
}

export function isPermissionsEmpty(p: TokenPermissions): boolean {
  return !p.ai_gateway_run && RESOURCE_KEYS.every((k) => p[k] === "none");
}

export function permissionsEqual(a: TokenPermissions, b: TokenPermissions): boolean {
  if (a.ai_gateway_run !== b.ai_gateway_run) return false;
  if (a.ai_gateway_ids.length !== b.ai_gateway_ids.length) return false;
  if (a.ai_gateway_ids.some((id, i) => id !== b.ai_gateway_ids[i])) return false;
  return RESOURCE_KEYS.every((k) => a[k] === b[k]);
}

export function summarizeTokenPermissions(p: TokenPermissions | undefined, t: TFunction): string[] {
  if (!p) return [];
  const items: string[] = [];
  if (p.ai_gateway_run) {
    const gwScope =
      p.ai_gateway_ids.length > 0 ? p.ai_gateway_ids.join(", ") : t("governance.permissions.allGateways");
    items.push(`${t("governance.permissions.aiRunShort")} (${gwScope})`);
  }
  for (const key of RESOURCE_KEYS) {
    const lvl = p[key];
    if (lvl !== "none") {
      items.push(`${t(`governance.permissions.resources.${key}`)} · ${t(`governance.permissions.levels.${lvl}`)}`);
    }
  }
  return items;
}

const LEVELS: AccessLevel[] = ["none", "read", "write"];

export function TokenPermissionEditor({
  value,
  onChange,
  canCreateFull,
  gateways,
}: {
  value: TokenPermissions;
  onChange: (next: TokenPermissions) => void;
  canCreateFull: boolean;
  gateways: string[];
}) {
  const { t } = useTranslation();
  const presets: { id: "full" | "deploy" | "read" | "ai_gateway" | "r2_only"; label: string }[] = [
    ...(canCreateFull ? [{ id: "full" as const, label: t("governance.scopes.full") }] : []),
    { id: "deploy", label: t("governance.scopes.deploy") },
    { id: "read", label: t("governance.scopes.read") },
    { id: "ai_gateway", label: t("governance.scopes.ai_gateway") },
    { id: "r2_only", label: t("governance.permissions.presetR2") },
  ];

  const toggleGateway = (id: string) => {
    const exists = value.ai_gateway_ids.includes(id);
    const nextIds = exists
      ? value.ai_gateway_ids.filter((g) => g !== id)
      : [...value.ai_gateway_ids, id];
    onChange({ ...value, ai_gateway_ids: nextIds });
  };

  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-col gap-1.5">
        <span className="text-sm font-medium text-kumo-default">{t("governance.permissions.templates")}</span>
        <div className="flex flex-wrap gap-1.5">
          {presets.map((pr) => {
            const active = permissionsEqual(value, presetPermissions(pr.id));
            return (
              <button
                key={pr.id}
                type="button"
                onClick={() => onChange(presetPermissions(pr.id))}
                className={`rounded-md border px-2.5 py-1 text-xs font-medium transition-colors ${
                  active
                    ? "border-kumo-brand bg-kumo-brand/10 text-kumo-brand"
                    : "border-kumo-line bg-kumo-base text-kumo-subtle hover:text-kumo-default"
                }`}
              >
                {pr.label}
              </button>
            );
          })}
        </div>
      </div>

      <div className="flex flex-col gap-2.5 rounded-lg border border-kumo-hairline bg-kumo-canvas p-3">
        <Switch
          label={t("governance.permissions.aiRunLabel")}
          checked={value.ai_gateway_run}
          onCheckedChange={(checked) =>
            onChange({ ...value, ai_gateway_run: checked, ai_gateway_ids: checked ? value.ai_gateway_ids : [] })
          }
        />
        {value.ai_gateway_run && gateways.length > 0 && (
          <div className="flex flex-wrap items-center gap-1.5 border-t border-kumo-hairline pt-2 text-xs">
            <span className="text-kumo-subtle">{t("governance.permissions.gatewayScope")}</span>
            <button
              type="button"
              onClick={() => onChange({ ...value, ai_gateway_ids: [] })}
              className={`rounded-md border px-2 py-0.5 text-xs transition-colors ${
                value.ai_gateway_ids.length === 0
                  ? "border-kumo-brand bg-kumo-brand/10 font-medium text-kumo-brand"
                  : "border-kumo-line bg-kumo-base text-kumo-subtle hover:text-kumo-default"
              }`}
            >
              {t("governance.permissions.allGateways")}
            </button>
            {gateways.map((gwId) => {
              const selected = value.ai_gateway_ids.includes(gwId);
              return (
                <button
                  key={gwId}
                  type="button"
                  onClick={() => toggleGateway(gwId)}
                  className={`rounded-md border px-2 py-0.5 font-mono text-xs transition-colors ${
                    selected
                      ? "border-kumo-brand bg-kumo-brand/10 font-medium text-kumo-brand"
                      : "border-kumo-line bg-kumo-base text-kumo-subtle hover:text-kumo-default"
                  }`}
                >
                  {gwId}
                </button>
              );
            })}
          </div>
        )}
      </div>

      <div className="flex flex-col gap-1.5">
        <div className="flex items-center justify-between gap-2">
          <span className="text-sm font-medium text-kumo-default">{t("governance.permissions.matrixTitle")}</span>
          <button
            type="button"
            onClick={() => onChange(emptyTokenPermissions())}
            className="text-xs text-kumo-subtle hover:text-kumo-default"
          >
            {t("common.clear")}
          </button>
        </div>
        <div className="divide-y divide-kumo-hairline overflow-hidden rounded-lg border border-kumo-hairline bg-kumo-base">
          {RESOURCE_KEYS.map((key) => {
            const current = value[key];
            return (
              <div key={key} className="flex items-center justify-between gap-3 px-3 py-2">
                <span className="text-xs font-medium text-kumo-default">
                  {t(`governance.permissions.resources.${key}`)}
                </span>
                <div className="inline-grid grid-cols-3 gap-0.5 rounded-md border border-kumo-hairline bg-kumo-canvas p-0.5">
                  {LEVELS.map((lvl) => {
                    const disabled = key === "account" && lvl === "write" && !canCreateFull;
                    const active = current === lvl;
                    return (
                      <button
                        key={lvl}
                        type="button"
                        disabled={disabled}
                        onClick={() => onChange({ ...value, [key]: lvl })}
                        className={`rounded px-2 py-0.5 text-[11px] font-medium transition-colors ${
                          active
                            ? lvl === "write"
                              ? "bg-kumo-brand text-white"
                              : lvl === "read"
                                ? "bg-kumo-base text-kumo-default shadow-xs ring-1 ring-kumo-line"
                                : "bg-kumo-base text-kumo-subtle shadow-xs ring-1 ring-kumo-line"
                            : disabled
                              ? "cursor-not-allowed text-kumo-subtle/40"
                              : "text-kumo-subtle hover:text-kumo-default"
                        }`}
                      >
                        {t(`governance.permissions.levels.${lvl}`)}
                      </button>
                    );
                  })}
                </div>
              </div>
            );
          })}
        </div>
      </div>
    </div>
  );
}
