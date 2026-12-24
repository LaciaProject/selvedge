import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { Input } from "@cloudflare/kumo/components/input";
import { Select } from "@cloudflare/kumo/components/select";
import { Switch } from "@cloudflare/kumo/components/switch";
import { Table } from "@cloudflare/kumo/components/table";
import { PencilSimpleIcon, PlusIcon, ShieldCheckIcon, TrashIcon, XIcon } from "@phosphor-icons/react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { ConfirmDelete, FormDialog } from "./dialogs";
import { Async, EmptyState, Mono, Section } from "./ui";
import { useAccountApi, useAccountQuery, useChange } from "../lib/hooks";
import type { AiGateway, AiGatewayPolicy, AiPolicyIdentityRule, Token } from "../lib/types";

const IDENTITY_TYPES: AiPolicyIdentityRule["type"][] = [
  "everyone",
  "email",
  "email_domain",
  "group",
  "api_token",
  "service_token",
  "metadata",
];

const MODEL_PRESETS = ["*", "openai/*", "anthropic/*", "deepseek/*", "google-ai-studio/*"] as const;

function fmtUsd(micros: number): string {
  const usd = micros / 1_000_000;
  if (usd === 0) return "$0.00";
  if (usd < 0.01) return `$${usd.toFixed(4)}`;
  return `$${usd.toFixed(2)}`;
}

export function AiPoliciesTab({ gw }: { gw: AiGateway }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const policies = useAccountQuery<AiGatewayPolicy[]>(
    ["ai-policies", gw.id],
    `/ai-gateway/gateways/${encodeURIComponent(gw.id)}/policies`,
  );
  const tokens = useAccountQuery<Token[]>(["tokens"], "/selvedge/tokens");
  const [creating, setCreating] = useState(false);
  const [editing, setEditing] = useState<AiGatewayPolicy>();
  const [deleting, setDeleting] = useState<AiGatewayPolicy>();

  const remove = useChange(
    (id: string) => call(`/ai-gateway/gateways/${encodeURIComponent(gw.id)}/policies/${encodeURIComponent(id)}`, { method: "DELETE" }),
    { done: t("ai.policiesTab.deleted"), invalidate: [["ai-policies", gw.id]], silentError: true },
  );

  const createBaseline = useChange(
    () =>
      call(`/ai-gateway/gateways/${encodeURIComponent(gw.id)}/policies`, {
        method: "POST",
        json: {
          name: "Default baseline (Everyone)",
          priority: 1000,
          action: "allow",
          enabled: true,
          identities: [{ type: "everyone", value: "" }],
          models: ["*"],
          spend_limit_micros: 10_000_000,
          spend_window: "daily",
          spend_scope: "per_identity",
        },
      }),
    { done: t("ai.policiesTab.saved"), invalidate: [["ai-policies", gw.id]] },
  );

  const tokenNameById = Object.fromEntries((tokens.data ?? []).map((tk) => [tk.id, tk.name]));
  const activeCount = (policies.data ?? []).filter((p) => p.enabled).length;

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-kumo-hairline bg-kumo-canvas px-4 py-3 text-xs text-kumo-subtle">
        <div className="flex items-center gap-2">
          <Badge variant={activeCount > 0 ? "info" : "neutral"}>
            {activeCount > 0 ? t("ai.policiesTab.enforcingBadge") : t("ai.policiesTab.openBadge")}
          </Badge>
          <span>{t("ai.policiesTab.denyByDefaultHint")}</span>
        </div>
        {activeCount === 0 && (
          <Button
            size="sm"
            variant="secondary"
            loading={createBaseline.isPending}
            onClick={() => createBaseline.mutate()}
          >
            {t("ai.policiesTab.createBaseline")}
          </Button>
        )}
      </div>

      <Section
        title={t("ai.policiesTab.title")}
        description={t("ai.policiesTab.help")}
        count={policies.data?.length}
        actions={
          <Button size="sm" variant="primary" icon={PlusIcon} onClick={() => setCreating(true)}>
            {t("ai.policiesTab.add")}
          </Button>
        }
        flush
      >
        <Async
          query={policies}
          empty={(arr) => arr.length === 0}
          emptyState={
            <EmptyState
              icon={<ShieldCheckIcon size={28} />}
              title={t("ai.policiesTab.empty")}
              description={t("ai.policiesTab.emptyHelp")}
              action={
                <Button size="sm" variant="primary" icon={PlusIcon} onClick={() => setCreating(true)}>
                  {t("ai.policiesTab.add")}
                </Button>
              }
            />
          }
        >
          {(list) => (
            <Table>
              <Table.Header>
                <Table.Row>
                  <Table.Head>{t("ai.policiesTab.priority")}</Table.Head>
                  <Table.Head>{t("common.name")}</Table.Head>
                  <Table.Head>{t("ai.policiesTab.action")}</Table.Head>
                  <Table.Head>{t("ai.policiesTab.identities")}</Table.Head>
                  <Table.Head>{t("ai.policiesTab.models")}</Table.Head>
                  <Table.Head>{t("ai.policiesTab.spendLimit")}</Table.Head>
                  <Table.Head>{t("common.status")}</Table.Head>
                  <Table.Head />
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {list.map((p) => (
                  <Table.Row key={p.id}>
                    <Table.Cell className="tabular-nums text-kumo-subtle">{p.priority}</Table.Cell>
                    <Table.Cell className="font-medium">{p.name}</Table.Cell>
                    <Table.Cell>
                      <Badge variant={p.action === "allow" ? "success" : "destructive"}>
                        {t(`ai.policiesTab.actions.${p.action}`)}
                      </Badge>
                    </Table.Cell>
                    <Table.Cell>
                      <div className="flex flex-wrap gap-1">
                        {p.identities.map((id, i) => {
                          const displayVal =
                            id.type === "api_token" && tokenNameById[id.value]
                              ? tokenNameById[id.value]
                              : id.value;
                          return (
                            <span
                              key={`${id.type}-${id.value}-${i}`}
                              className="rounded border border-kumo-hairline bg-kumo-canvas px-1.5 py-0.5 text-[11px] text-kumo-default"
                            >
                              {id.type === "everyone"
                                ? t("ai.policiesTab.idTypes.everyone")
                                : `${t(`ai.policiesTab.idTypes.${id.type}`)}: ${displayVal}`}
                            </span>
                          );
                        })}
                      </div>
                    </Table.Cell>
                    <Table.Cell>
                      <div className="flex flex-wrap gap-1">
                        {p.models.slice(0, 3).map((m) => (
                          <Mono
                            key={m}
                            className="rounded border border-kumo-hairline bg-kumo-canvas px-1.5 py-0.5 text-[11px]"
                          >
                            {m}
                          </Mono>
                        ))}
                        {p.models.length > 3 && (
                          <span className="text-xs text-kumo-subtle">{`+${p.models.length - 3}`}</span>
                        )}
                      </div>
                    </Table.Cell>
                    <Table.Cell className="text-xs tabular-nums">
                      {p.action === "allow" && p.spend_limit_micros != null ? (
                        <div className="flex flex-col gap-0.5">
                          <span className="font-medium text-kumo-default">
                            {`${fmtUsd(p.spend_limit_micros)} / ${t(`ai.policiesTab.windows.${p.spend_window}`)}`}
                          </span>
                          <span className="text-[11px] text-kumo-subtle">
                            {`${t(`ai.policiesTab.scopes.${p.spend_scope}`)} · ${fmtUsd(p.current_spent_micros)}`}
                          </span>
                        </div>
                      ) : (
                        <span className="text-kumo-subtle">{"—"}</span>
                      )}
                    </Table.Cell>
                    <Table.Cell>
                      <Badge variant={p.enabled ? "success" : "neutral"}>
                        {p.enabled ? t("edge.enabled") : t("edge.disabled")}
                      </Badge>
                    </Table.Cell>
                    <Table.Cell className="w-px text-right whitespace-nowrap">
                      <div className="flex items-center justify-end gap-1">
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          aria-label={t("common.edit")}
                          onClick={() => setEditing(p)}
                        >
                          <PencilSimpleIcon size={15} />
                        </Button>
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          aria-label={t("common.delete")}
                          onClick={() => setDeleting(p)}
                        >
                          <TrashIcon size={15} />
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

      {creating && (
        <AiPolicyDialog gwId={gw.id} tokens={tokens.data ?? []} onClose={() => setCreating(false)} />
      )}
      {editing && (
        <AiPolicyDialog
          gwId={gw.id}
          initial={editing}
          tokens={tokens.data ?? []}
          onClose={() => setEditing(undefined)}
        />
      )}
      <ConfirmDelete
        open={deleting !== undefined}
        onOpenChange={(o) => !o && setDeleting(undefined)}
        kind={t("ai.policiesTab.kind")}
        name={deleting?.name ?? ""}
        onConfirm={async () => {
          await remove.mutateAsync(deleting!.id);
        }}
      />
    </div>
  );
}

function AiPolicyDialog({
  gwId,
  initial,
  tokens,
  onClose,
}: {
  gwId: string;
  initial?: AiGatewayPolicy;
  tokens: Token[];
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [name, setName] = useState(initial?.name ?? "");
  const [priority, setPriority] = useState(String(initial?.priority ?? 100));
  const [action, setAction] = useState<"allow" | "deny">(initial?.action ?? "allow");
  const [enabled, setEnabled] = useState(initial?.enabled ?? true);
  const [identities, setIdentities] = useState<AiPolicyIdentityRule[]>(
    initial?.identities?.length ? initial.identities : [{ type: "everyone", value: "" }],
  );
  const [models, setModels] = useState<string[]>(initial?.models?.length ? initial.models : ["*"]);
  const [modelDraft, setModelDraft] = useState("");
  const [limitUsd, setLimitUsd] = useState(
    initial?.spend_limit_micros != null ? String(initial.spend_limit_micros / 1_000_000) : "",
  );
  const [spendWindow, setSpendWindow] = useState<"hourly" | "daily" | "weekly" | "monthly">(
    initial?.spend_window ?? "daily",
  );
  const [spendScope, setSpendScope] = useState<"per_identity" | "shared">(
    initial?.spend_scope ?? "per_identity",
  );

  const save = useChange(
    () => {
      const parsedUsd = limitUsd.trim() ? Number(limitUsd.trim()) : null;
      const body = {
        name: name.trim(),
        priority: Number(priority) || 100,
        action,
        enabled,
        identities: identities.filter((r) => r.type === "everyone" || r.value.trim().length > 0),
        models: models.length > 0 ? models : ["*"],
        spend_limit_micros:
          action === "allow" && parsedUsd != null && Number.isFinite(parsedUsd) && parsedUsd >= 0
            ? Math.round(parsedUsd * 1_000_000)
            : null,
        spend_window: spendWindow,
        spend_scope: spendScope,
      };
      return initial
        ? call(`/ai-gateway/gateways/${encodeURIComponent(gwId)}/policies/${encodeURIComponent(initial.id)}`, {
            method: "PUT",
            json: body,
          })
        : call(`/ai-gateway/gateways/${encodeURIComponent(gwId)}/policies`, {
            method: "POST",
            json: body,
          });
    },
    { done: t("ai.policiesTab.saved"), invalidate: [["ai-policies", gwId]] },
  );

  const addModel = (m: string) => {
    const clean = m.trim();
    if (!clean) return;
    if (clean === "*") {
      setModels(["*"]);
    } else {
      const base = models.filter((x) => x !== "*");
      if (!base.includes(clean)) setModels([...base, clean]);
    }
    setModelDraft("");
  };

  const idTypeItems = Object.fromEntries(IDENTITY_TYPES.map((k) => [k, t(`ai.policiesTab.idTypes.${k}`)]));
  const tokenItems = Object.fromEntries(tokens.map((tk) => [tk.id, tk.name]));
  const windowItems = {
    hourly: t("ai.policiesTab.windows.hourly"),
    daily: t("ai.policiesTab.windows.daily"),
    weekly: t("ai.policiesTab.windows.weekly"),
    monthly: t("ai.policiesTab.windows.monthly"),
  };
  const scopeItems = {
    per_identity: t("ai.policiesTab.scopes.per_identity"),
    shared: t("ai.policiesTab.scopes.shared"),
  };

  return (
    <FormDialog
      open
      size="lg"
      onOpenChange={(o) => !o && onClose()}
      title={initial ? t("ai.policiesTab.edit") : t("ai.policiesTab.add")}
      submitLabel={t("common.save")}
      disabled={!name.trim() || identities.every((r) => r.type !== "everyone" && !r.value.trim())}
      onSubmit={async () => {
        await save.mutateAsync();
      }}
    >
      <div className="flex flex-col gap-4">
        <div className="grid grid-cols-1 items-start gap-3 sm:grid-cols-[minmax(0,1fr)_110px_140px]">
          <Input
            label={t("common.name")}
            placeholder={t("ai.policiesTab.namePlaceholder")}
            value={name}
            onChange={(e) => setName(e.target.value)}
            required
          />
          <Input
            label={t("ai.policiesTab.priority")}
            type="number"
            value={priority}
            onChange={(e) => setPriority(e.target.value)}
          />
          <Select
            label={t("ai.policiesTab.action")}
            className="w-full"
            value={action}
            onValueChange={(v) => v && setAction(String(v) as "allow" | "deny")}
            items={{
              allow: t("ai.policiesTab.actions.allow"),
              deny: t("ai.policiesTab.actions.deny"),
            }}
          >
            <Select.Option value="allow">{t("ai.policiesTab.actions.allow")}</Select.Option>
            <Select.Option value="deny">{t("ai.policiesTab.actions.deny")}</Select.Option>
          </Select>
        </div>

        <div className="flex flex-col gap-2">
          <div className="flex items-center justify-between gap-2">
            <span className="text-sm font-medium text-kumo-default">{t("ai.policiesTab.identities")}</span>
            <Button
              type="button"
              size="sm"
              variant="secondary"
              icon={PlusIcon}
              onClick={() => setIdentities([...identities, { type: "group", value: "" }])}
            >
              {t("ai.policiesTab.addIdentity")}
            </Button>
          </div>
          <div className="flex flex-col gap-2 rounded-lg border border-kumo-hairline bg-kumo-canvas p-2.5">
            {identities.map((rule, idx) => (
              <div
                key={idx}
                className="grid grid-cols-1 items-center gap-2 sm:grid-cols-[170px_minmax(0,1fr)_auto]"
              >
                <Select
                  aria-label={t("ai.policiesTab.identities")}
                  className="w-full"
                  value={rule.type}
                  onValueChange={(v) => {
                    if (!v) return;
                    const nextType = String(v) as AiPolicyIdentityRule["type"];
                    setIdentities(
                      identities.map((r, i) =>
                        i === idx
                          ? {
                              type: nextType,
                              value: nextType === "everyone" ? "" : nextType === "api_token" ? tokens[0]?.id ?? "" : "",
                            }
                          : r,
                      ),
                    );
                  }}
                  items={idTypeItems}
                >
                  {IDENTITY_TYPES.map((k) => (
                    <Select.Option key={k} value={k}>
                      {t(`ai.policiesTab.idTypes.${k}`)}
                    </Select.Option>
                  ))}
                </Select>
                {rule.type === "everyone" ? (
                  <span className="px-2 text-xs text-kumo-subtle">{t("ai.policiesTab.everyoneDesc")}</span>
                ) : rule.type === "api_token" && tokens.length > 0 ? (
                  <Select
                    aria-label={t("ai.policiesTab.idTypes.api_token")}
                    className="w-full"
                    value={rule.value}
                    onValueChange={(v) =>
                      v && setIdentities(identities.map((r, i) => (i === idx ? { ...r, value: String(v) } : r)))
                    }
                    items={tokenItems}
                  >
                    {tokens.map((tk) => (
                      <Select.Option key={tk.id} value={tk.id}>
                        {tk.name}
                      </Select.Option>
                    ))}
                  </Select>
                ) : (
                  <Input
                    aria-label={t(`ai.policiesTab.idTypes.${rule.type}`)}
                    placeholder={t(`ai.policiesTab.idPlaceholders.${rule.type}`)}
                    value={rule.value}
                    onChange={(e) =>
                      setIdentities(identities.map((r, i) => (i === idx ? { ...r, value: e.target.value } : r)))
                    }
                    className="w-full"
                  />
                )}
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  shape="square"
                  aria-label={t("common.remove")}
                  disabled={identities.length <= 1}
                  onClick={() => setIdentities(identities.filter((_, i) => i !== idx))}
                >
                  <TrashIcon size={15} />
                </Button>
              </div>
            ))}
          </div>
        </div>

        <div className="flex flex-col gap-2">
          <span className="text-sm font-medium text-kumo-default">{t("ai.policiesTab.models")}</span>
          <div className="flex flex-wrap gap-1.5">
            {models.map((m) => (
              <span
                key={m}
                className="inline-flex items-center gap-1 rounded-md border border-kumo-line bg-kumo-base px-2 py-0.5 font-mono text-xs"
              >
                <span>{m}</span>
                <button
                  type="button"
                  aria-label={t("common.remove")}
                  onClick={() => setModels(models.filter((x) => x !== m))}
                  className="text-kumo-subtle hover:text-kumo-danger"
                >
                  <XIcon size={12} />
                </button>
              </span>
            ))}
          </div>
          <div className="flex items-center gap-2">
            <Input
              aria-label={t("ai.policiesTab.models")}
              placeholder="openai/gpt-4o-mini, anthropic/claude-opus-*, custom/vllm/*"
              value={modelDraft}
              onChange={(e) => setModelDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  addModel(modelDraft);
                }
              }}
              className="flex-1"
            />
            <Button type="button" size="sm" variant="secondary" disabled={!modelDraft.trim()} onClick={() => addModel(modelDraft)}>
              {t("common.add")}
            </Button>
          </div>
          <div className="flex flex-wrap items-center gap-1.5 text-xs">
            {MODEL_PRESETS.map((preset) => (
              <button
                key={preset}
                type="button"
                onClick={() => addModel(preset)}
                className="rounded border border-kumo-hairline bg-kumo-canvas px-2 py-0.5 font-mono text-[11px] text-kumo-subtle hover:border-kumo-line hover:text-kumo-default"
              >
                {preset}
              </button>
            ))}
          </div>
        </div>

        {action === "allow" && (
          <div className="grid grid-cols-1 items-start gap-3 rounded-lg border border-kumo-hairline bg-kumo-canvas p-3 sm:grid-cols-3">
            <Input
              label={t("ai.policiesTab.spendLimitUsd")}
              type="number"
              min={0}
              step="0.01"
              placeholder={t("ai.policiesTab.unlimitedPlaceholder")}
              value={limitUsd}
              onChange={(e) => setLimitUsd(e.target.value)}
            />
            <Select
              label={t("ai.policiesTab.windowLabel")}
              className="w-full"
              value={spendWindow}
              onValueChange={(v) => v && setSpendWindow(String(v) as "hourly" | "daily" | "weekly" | "monthly")}
              items={windowItems}
            >
              <Select.Option value="hourly">{t("ai.policiesTab.windows.hourly")}</Select.Option>
              <Select.Option value="daily">{t("ai.policiesTab.windows.daily")}</Select.Option>
              <Select.Option value="weekly">{t("ai.policiesTab.windows.weekly")}</Select.Option>
              <Select.Option value="monthly">{t("ai.policiesTab.windows.monthly")}</Select.Option>
            </Select>
            <Select
              label={t("ai.policiesTab.scopeLabel")}
              className="w-full"
              value={spendScope}
              onValueChange={(v) => v && setSpendScope(String(v) as "per_identity" | "shared")}
              items={scopeItems}
            >
              <Select.Option value="per_identity">{t("ai.policiesTab.scopes.per_identity")}</Select.Option>
              <Select.Option value="shared">{t("ai.policiesTab.scopes.shared")}</Select.Option>
            </Select>
          </div>
        )}

        <Switch label={t("edge.enabled")} checked={enabled} onCheckedChange={setEnabled} />
      </div>
    </FormDialog>
  );
}
