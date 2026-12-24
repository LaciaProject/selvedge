import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { Input, InputArea } from "@cloudflare/kumo/components/input";
import { Select } from "@cloudflare/kumo/components/select";
import { Switch } from "@cloudflare/kumo/components/switch";
import { Table } from "@cloudflare/kumo/components/table";
import {
  ArrowsClockwiseIcon,
  ChartBarIcon,
  FlowArrowIcon,
  KeyIcon,
  ListBulletsIcon,
  PencilSimpleIcon,
  PlusIcon,
  ShieldCheckIcon,
  ThumbsDownIcon,
  ThumbsUpIcon,
  TrashIcon,
} from "@phosphor-icons/react";
import { useNavigate, useSearch } from "@tanstack/react-router";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { ConfirmDelete, FormDialog } from "../components/dialogs";
import { Drawer } from "../components/Drawer";
import { UrlTabs } from "../components/TabbedPage";
import { Async, CopyChip, EmptyState, Facts, KpiCard, Mono, Page, SearchField, Section, Time } from "../components/ui";
import { useAccountApi, useAccountQuery, useChange } from "../lib/hooks";
import type {
  AiAccountCredits,
  AiAnalyticsReport,
  AiCreditLedgerEntry,
  AiDataset,
  AiDynamicRoute,
  AiGateway,
  AiGatewayLog,
  AiProviderKey,
} from "../lib/types";

const PROVIDERS = [
  "openai",
  "anthropic",
  "google-ai-studio",
  "deepseek",
  "groq",
  "mistral",
  "openrouter",
  "openai-compatible",
] as const;

const STARTER_ROUTE_GRAPH = JSON.stringify(
  {
    elements: [
      { id: "n0", type: "start" },
      { id: "n1", type: "conditional", data: { condition: 'metadata.tier == "pro"' } },
      { id: "n2", type: "model", data: { provider: "openai", model: "gpt-4.1" } },
      { id: "n3", type: "model", data: { provider: "deepseek", model: "deepseek-chat" } },
      { id: "n4", type: "end" },
      { source: "n0", target: "n1" },
      { source: "n1", target: "n2", sourceHandle: "true" },
      { source: "n1", target: "n3", sourceHandle: "false" },
      { source: "n2", target: "n3", sourceHandle: "fallback" },
      { source: "n3", target: "n4" },
    ],
  },
  null,
  2,
);

function fmtUsd(micros: number): string {
  return `$${(micros / 1_000_000).toFixed(4)}`;
}

export function AiGatewayPage() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const search = useSearch({ strict: false }) as { tab?: string; gw?: string };
  const gateways = useAccountQuery<AiGateway[]>(["ai-gateways"], "/ai-gateway/gateways");
  const creditsInfo = useAccountQuery<{
    credits: AiAccountCredits;
    ledger: AiCreditLedgerEntry[];
    platform_providers: { provider: string; display_name: string }[];
  }>(["ai-credits"], "/ai-gateway/credits");

  const [creating, setCreating] = useState(false);
  const [editing, setEditing] = useState<AiGateway>();
  const [deleting, setDeleting] = useState<AiGateway>();
  const { account, call } = useAccountApi();

  const list = gateways.data ?? [];
  const activeGw = list.find((g) => g.id === search.gw) ?? list[0];

  const selectGw = (id: string) =>
    navigate({ to: ".", search: (s: Record<string, unknown>) => ({ ...s, gw: id }), replace: true });
  const jumpTab = (tab: string) =>
    navigate({ to: ".", search: (s: Record<string, unknown>) => ({ ...s, tab }), replace: true });

  const remove = useChange((id: string) => call(`/ai-gateway/gateways/${encodeURIComponent(id)}`, { method: "DELETE" }), {
    done: t("ai.gatewayDeleted"),
    invalidate: [["ai-gateways"]],
    silentError: true,
  });

  const credits = creditsInfo.data?.credits;

  return (
    <Page
      title={t("ai.title")}
      description={t("ai.description")}
      actions={
        <div className="flex items-center gap-2">
          {list.length > 0 && activeGw && (
            <Select
              aria-label={t("ai.selectGateway")}
              value={activeGw.id}
              onValueChange={(v) => v && selectGw(String(v))}
              items={Object.fromEntries(list.map((g) => [g.id, g.id]))}
            >
              {list.map((g) => (
                <Select.Option key={g.id} value={g.id}>
                  {g.id}
                </Select.Option>
              ))}
            </Select>
          )}
          {activeGw && (
            <>
              <Button size="sm" variant="secondary" icon={PencilSimpleIcon} onClick={() => setEditing(activeGw)}>
                {t("common.edit")}
              </Button>
              <Button size="sm" variant="ghost" shape="square" aria-label={t("common.delete")} onClick={() => setDeleting(activeGw)}>
                <TrashIcon size={16} />
              </Button>
            </>
          )}
          <Button size="sm" icon={PlusIcon} onClick={() => setCreating(true)}>
            {t("ai.createGateway")}
          </Button>
        </div>
      }
    >
      <Async
        query={gateways}
        empty={(arr) => arr.length === 0}
        emptyState={
          <EmptyState
            icon={<FlowArrowIcon size={32} />}
            title={t("ai.noGateways")}
            description={t("ai.noGatewaysHelp")}
            action={
              <Button icon={PlusIcon} onClick={() => setCreating(true)}>
                {t("ai.createGateway")}
              </Button>
            }
          />
        }
      >
        {() =>
          activeGw ? (
            <div className="flex flex-col gap-5">
              <GatewayQuickBar account={account} gw={activeGw} />
              <GatewaySummaryStrip
                gw={activeGw}
                credits={credits}
                activeTab={search.tab ?? "overview"}
                onJumpTab={jumpTab}
              />
              <UrlTabs
                current={search.tab}
                tabs={[
                  { value: "overview", label: t("ai.tabs.overview"), render: () => <AnalyticsTab gw={activeGw} /> },
                  { value: "keys", label: t("ai.tabs.keys"), render: () => <ProviderKeysTab gw={activeGw} /> },
                  { value: "routes", label: t("ai.tabs.routes"), render: () => <DynamicRoutesTab gw={activeGw} /> },
                  { value: "guardrails", label: t("ai.tabs.guardrails"), render: () => <GuardrailsTab gw={activeGw} /> },
                  { value: "logs", label: t("ai.tabs.logs"), render: () => <AiLogsTab gw={activeGw} /> },
                ]}
              />
            </div>
          ) : null
        }
      </Async>

      {creating && <GatewayDialog onClose={() => setCreating(false)} />}
      {editing && <GatewayDialog initial={editing} onClose={() => setEditing(undefined)} />}
      <ConfirmDelete
        open={deleting !== undefined}
        onOpenChange={(o) => !o && setDeleting(undefined)}
        kind={t("ai.title")}
        name={deleting?.id ?? ""}
        onConfirm={async () => {
          await remove.mutateAsync(deleting!.id);
        }}
      />
    </Page>
  );
}

function GatewayQuickBar({ account, gw }: { account: string; gw: AiGateway }) {
  const { t } = useTranslation();
  const guardrailsOn = Boolean((gw.guardrails_json as { enabled?: boolean } | null)?.enabled);
  const compatPath = `/v1/${account}/${gw.id}/compat/chat/completions`;
  return (
    <div className="flex flex-wrap items-center justify-between gap-3 rounded-lg border border-kumo-line bg-kumo-base px-4 py-2.5">
      <div className="flex min-w-0 flex-wrap items-center gap-2">
        <span className="text-xs font-medium text-kumo-subtle">{t("ai.endpointPath")}</span>
        <CopyChip value={compatPath} label={compatPath} />
      </div>
      <div className="flex flex-wrap items-center gap-1.5">
        <Badge variant={gw.auth_required ? "info" : "neutral"}>
          {gw.auth_required ? t("ai.flags.auth") : t("ai.flags.public")}
        </Badge>
        <Badge variant={gw.byok_only ? "warning" : "neutral"}>
          {gw.byok_only ? t("ai.flags.byokOnly") : t("ai.flags.wholesale")}
        </Badge>
        {gw.cache_enabled && <Badge variant="success">{`${t("ai.flags.cache")} ${gw.cache_ttl_secs}s`}</Badge>}
        {gw.collect_logs && <Badge variant="neutral">{t("ai.flags.logs")}</Badge>}
        {guardrailsOn && <Badge variant="info">{t("ai.flags.guardrails")}</Badge>}
      </div>
    </div>
  );
}

function GatewaySummaryStrip({
  gw,
  credits,
  activeTab,
  onJumpTab,
}: {
  gw: AiGateway;
  credits?: AiAccountCredits;
  activeTab: string;
  onJumpTab: (tab: string) => void;
}) {
  const { t } = useTranslation();
  const report = useAccountQuery<AiAnalyticsReport>(
    ["ai-analytics", gw.id, 24],
    `/ai-gateway/gateways/${encodeURIComponent(gw.id)}/analytics?hours=24`,
  );
  const r = report.data;
  const hitRate = r && r.total_requests > 0 ? `${Math.round((r.cached_requests / r.total_requests) * 100)}%` : "0%";
  const creditText = !credits
    ? "—"
    : credits.billing_mode === "unlimited"
      ? t("ai.billingModes.unlimited")
      : credits.billing_mode === "prepaid"
        ? fmtUsd(credits.balance_micros)
        : fmtUsd(Math.max(0, credits.monthly_limit_micros - credits.month_spent_micros));
  const creditHint = !credits
    ? undefined
    : credits.billing_mode === "monthly_budget"
      ? `${fmtUsd(credits.month_spent_micros)} / ${fmtUsd(credits.monthly_limit_micros)}`
      : t(`ai.billingModes.${credits.billing_mode}`);

  return (
    <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-5">
      <KpiCard
        label={t("ai.kpi.requests")}
        value={r ? r.total_requests.toLocaleString() : "—"}
        hint={t("ai.kpiHints.window24h")}
        icon={<ChartBarIcon size={16} />}
        active={activeTab === "overview"}
        onClick={() => onJumpTab("overview")}
      />
      <KpiCard
        label={t("ai.kpi.cacheHit")}
        value={hitRate}
        hint={r ? `${r.cached_requests.toLocaleString()} / ${r.total_requests.toLocaleString()}` : undefined}
        icon={<ArrowsClockwiseIcon size={16} />}
        active={activeTab === "logs"}
        onClick={() => onJumpTab("logs")}
      />
      <KpiCard
        label={t("ai.kpi.avgTtft")}
        value={r ? `${Math.round(r.avg_ttft_ms)} ms` : "—"}
        hint={t("ai.kpiHints.streamingTtft")}
        icon={<ListBulletsIcon size={16} />}
        onClick={() => onJumpTab("logs")}
      />
      <KpiCard
        label={t("ai.kpi.cost24h")}
        value={r ? fmtUsd(r.total_cost_micros) : "—"}
        hint={t("ai.kpiHints.window24h")}
        icon={<KeyIcon size={16} />}
        onClick={() => onJumpTab("overview")}
      />
      <KpiCard
        label={t("ai.kpi.wholesaleCredits")}
        value={creditText}
        hint={creditHint}
        icon={<ShieldCheckIcon size={16} />}
        active={activeTab === "keys"}
        onClick={() => onJumpTab("keys")}
      />
    </div>
  );
}

function AnalyticsTab({ gw }: { gw: AiGateway }) {
  const { t } = useTranslation();
  const [hours, setHours] = useState("24");
  const report = useAccountQuery<AiAnalyticsReport>(
    ["ai-analytics", gw.id, hours],
    `/ai-gateway/gateways/${encodeURIComponent(gw.id)}/analytics?hours=${hours}`,
  );

  return (
    <div className="flex flex-col gap-5">
      <Section
        title={t("ai.analyticsTitle")}
        description={t("ai.analyticsHelp")}
        actions={
          <div
            role="group"
            aria-label={t("obs.timeframe")}
            className="inline-flex items-center rounded-lg border border-kumo-line bg-kumo-canvas p-0.5"
          >
            {(["6", "24", "168", "720"] as const).map((h) => (
              <button
                key={h}
                type="button"
                onClick={() => setHours(h)}
                className={`rounded-md px-2.5 py-1 text-xs font-medium transition-colors ${
                  hours === h
                    ? "bg-kumo-base text-kumo-default shadow-xs"
                    : "text-kumo-subtle hover:text-kumo-default"
                }`}
              >
                {h === "168" ? "7d" : h === "720" ? "30d" : `${h}h`}
              </button>
            ))}
          </div>
        }
      >
        <Async query={report}>
          {(r) => (
            <div className="grid grid-cols-1 gap-5 lg:grid-cols-2">
              <BreakdownCard title={t("ai.byModel")} items={r.by_model} />
              <BreakdownCard title={t("ai.byProvider")} items={r.by_provider} />
              <BreakdownCard title={t("ai.byTier")} items={r.by_tier} />
              <BreakdownCard title={t("ai.userInsights")} items={r.by_user} />
            </div>
          )}
        </Async>
      </Section>
    </div>
  );
}

function BreakdownCard({ title, items }: { title: string; items: AiAnalyticsReport["by_model"] }) {
  const { t } = useTranslation();
  const maxReqs = Math.max(1, ...items.map((i) => i.requests));
  return (
    <div className="overflow-hidden rounded-lg border border-kumo-hairline bg-kumo-base">
      <div className="border-b border-kumo-hairline bg-kumo-canvas px-4 py-2.5">
        <h3 className="text-sm font-medium text-kumo-default">{title}</h3>
      </div>
      {items.length === 0 ? (
        <div className="flex flex-col items-center justify-center gap-1.5 px-4 py-8 text-center">
          <ChartBarIcon size={22} className="text-kumo-subtle/60" />
          <p className="text-xs text-kumo-subtle">{t("ai.noDataYet")}</p>
        </div>
      ) : (
        <div className="overflow-x-auto">
          <Table>
            <Table.Header>
              <Table.Row>
                <Table.Head>{t("common.name")}</Table.Head>
                <Table.Head>{t("ai.kpi.requests")}</Table.Head>
                <Table.Head>{t("ai.tokens")}</Table.Head>
                <Table.Head>{t("ai.cost")}</Table.Head>
              </Table.Row>
            </Table.Header>
            <Table.Body>
              {items.map((it) => (
                <Table.Row key={it.key}>
                  <Table.Cell>
                    <Mono className="text-xs">{it.key}</Mono>
                  </Table.Cell>
                  <Table.Cell>
                    <div className="flex items-center gap-2">
                      <span className="w-10 font-mono text-xs tabular-nums">{it.requests}</span>
                      <div className="h-1.5 w-16 overflow-hidden rounded-full bg-kumo-tint">
                        <div
                          className="h-full rounded-full bg-kumo-brand"
                          style={{ width: `${Math.max(6, Math.round((it.requests / maxReqs) * 100))}%` }}
                        />
                      </div>
                    </div>
                  </Table.Cell>
                  <Table.Cell className="font-mono text-xs tabular-nums">
                    {(it.input_tokens + it.output_tokens).toLocaleString()}
                  </Table.Cell>
                  <Table.Cell className="font-mono text-xs tabular-nums">{fmtUsd(it.cost_micros)}</Table.Cell>
                </Table.Row>
              ))}
            </Table.Body>
          </Table>
        </div>
      )}
    </div>
  );
}

function ProviderKeysTab({ gw }: { gw: AiGateway }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const keys = useAccountQuery<AiProviderKey[]>(
    ["ai-keys", gw.id],
    `/ai-gateway/gateways/${encodeURIComponent(gw.id)}/provider-keys`,
  );
  const [dialog, setDialog] = useState(false);
  const [deleting, setDeleting] = useState<AiProviderKey>();
  const remove = useChange(
    (id: string) => call(`/ai-gateway/gateways/${encodeURIComponent(gw.id)}/provider-keys/${id}`, { method: "DELETE" }),
    { done: t("ai.keyDeleted"), invalidate: [["ai-keys", gw.id]], silentError: true },
  );

  return (
    <Section
      title={t("ai.keysTitle")}
      description={t("ai.keysHelp")}
      count={keys.data?.length}
      actions={
        <Button size="sm" icon={PlusIcon} onClick={() => setDialog(true)}>
          {t("ai.addKey")}
        </Button>
      }
      flush
    >
      <Async
        query={keys}
        empty={(list) => list.length === 0}
        emptyState={
          <EmptyState
            icon={<KeyIcon size={32} />}
            title={t("ai.noKeys")}
            description={t("ai.noKeysHelp")}
            action={
              <Button icon={PlusIcon} onClick={() => setDialog(true)}>
                {t("ai.addKey")}
              </Button>
            }
          />
        }
      >
        {(list) => (
          <Table>
            <Table.Header>
              <Table.Row>
                <Table.Head>{t("ai.provider")}</Table.Head>
                <Table.Head>{t("ai.alias")}</Table.Head>
                <Table.Head>{t("ai.baseUrl")}</Table.Head>
                <Table.Head>{t("common.status")}</Table.Head>
                <Table.Head />
              </Table.Row>
            </Table.Header>
            <Table.Body>
              {list.map((k) => (
                <Table.Row key={k.id}>
                  <Table.Cell>
                    <Mono className="text-xs font-medium">{k.provider}</Mono>
                  </Table.Cell>
                  <Table.Cell>
                    <Badge variant="info">{k.alias}</Badge>
                  </Table.Cell>
                  <Table.Cell>
                    <Mono className="text-xs text-kumo-subtle">{k.base_url ?? "default"}</Mono>
                  </Table.Cell>
                  <Table.Cell>
                    <Badge variant={k.enabled ? "success" : "neutral"} appearance="dot">
                      {k.enabled ? t("edge.enabled") : t("edge.disabled")}
                    </Badge>
                  </Table.Cell>
                  <Table.Cell className="w-px text-right">
                    <Button size="sm" variant="ghost" shape="square" aria-label={t("common.delete")} onClick={() => setDeleting(k)}>
                      <TrashIcon size={16} />
                    </Button>
                  </Table.Cell>
                </Table.Row>
              ))}
            </Table.Body>
          </Table>
        )}
      </Async>
      {dialog && <ProviderKeyDialog gwId={gw.id} onClose={() => setDialog(false)} />}
      <ConfirmDelete
        open={deleting !== undefined}
        onOpenChange={(o) => !o && setDeleting(undefined)}
        kind={t("ai.providerKey")}
        name={deleting ? `${deleting.provider}:${deleting.alias}` : ""}
        onConfirm={async () => {
          await remove.mutateAsync(deleting!.id);
        }}
      />
    </Section>
  );
}

function ProviderKeyDialog({ gwId, onClose }: { gwId: string; onClose: () => void }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [provider, setProvider] = useState<string>("openai");
  const [alias, setAlias] = useState("default");
  const [baseUrl, setBaseUrl] = useState("");
  const [secret, setSecret] = useState("");
  const [enabled, setEnabled] = useState(true);

  const save = useChange(
    () =>
      call(`/ai-gateway/gateways/${encodeURIComponent(gwId)}/provider-keys`, {
        method: "PUT",
        json: {
          provider: provider.trim(),
          alias: alias.trim() || "default",
          base_url: baseUrl.trim() || null,
          secret: secret.trim(),
          enabled,
        },
      }),
    { done: t("ai.keySaved"), invalidate: [["ai-keys", gwId]] },
  );

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={t("ai.addKey")}
      description={t("ai.keysHelp")}
      submitLabel={t("common.save")}
      disabled={!provider.trim() || !secret.trim()}
      onSubmit={async () => {
        await save.mutateAsync();
      }}
    >
      <div className="flex flex-col gap-3">
        <Select
          label={t("ai.provider")}
          value={provider}
          onValueChange={(v) => v && setProvider(String(v))}
          items={Object.fromEntries(PROVIDERS.map((p) => [p, p]))}
        >
          {PROVIDERS.map((p) => (
            <Select.Option key={p} value={p}>
              {p}
            </Select.Option>
          ))}
        </Select>
        <Input label={t("ai.alias")} value={alias} onChange={(e) => setAlias(e.target.value)} />
        <Input
          label={t("ai.baseUrlOptional")}
          placeholder="https://api.example.com/v1"
          value={baseUrl}
          onChange={(e) => setBaseUrl(e.target.value)}
        />
        <Input
          label={t("ai.apiKeySecret")}
          type="password"
          value={secret}
          onChange={(e) => setSecret(e.target.value)}
          required
        />
        <Switch label={t("edge.enabled")} checked={enabled} onCheckedChange={setEnabled} />
      </div>
    </FormDialog>
  );
}

function DynamicRoutesTab({ gw }: { gw: AiGateway }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const routes = useAccountQuery<AiDynamicRoute[]>(
    ["ai-routes", gw.id],
    `/ai-gateway/gateways/${encodeURIComponent(gw.id)}/routes`,
  );
  const [editing, setEditing] = useState<AiDynamicRoute | "new">();
  const [deleting, setDeleting] = useState<AiDynamicRoute>();

  const remove = useChange(
    (name: string) =>
      call(`/ai-gateway/gateways/${encodeURIComponent(gw.id)}/routes/${encodeURIComponent(name)}`, {
        method: "DELETE",
      }),
    { done: t("ai.routeDeleted"), invalidate: [["ai-routes", gw.id]], silentError: true },
  );

  return (
    <Section
      title={t("ai.routesTitle")}
      description={t("ai.routesHelp")}
      count={routes.data?.length}
      actions={
        <Button size="sm" icon={PlusIcon} onClick={() => setEditing("new")}>
          {t("ai.addRoute")}
        </Button>
      }
      flush
    >
      <Async
        query={routes}
        empty={(list) => list.length === 0}
        emptyState={
          <EmptyState
            icon={<FlowArrowIcon size={32} />}
            title={t("ai.noRoutes")}
            description={t("ai.noRoutesHelp")}
            action={
              <Button icon={PlusIcon} onClick={() => setEditing("new")}>
                {t("ai.addRoute")}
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
                <Table.Head>{t("ai.modelRef")}</Table.Head>
                <Table.Head>{t("ai.version")}</Table.Head>
                <Table.Head>{t("common.status")}</Table.Head>
                <Table.Head />
              </Table.Row>
            </Table.Header>
            <Table.Body>
              {list.map((r) => (
                <Table.Row key={r.id}>
                  <Table.Cell className="font-medium">{r.name}</Table.Cell>
                  <Table.Cell>
                    <CopyChip value={`dynamic/${r.name}`} label={`dynamic/${r.name}`} />
                  </Table.Cell>
                  <Table.Cell className="font-mono text-xs">{`v${r.version}`}</Table.Cell>
                  <Table.Cell>
                    <Badge variant={r.enabled ? "success" : "neutral"} appearance="dot">
                      {r.enabled ? t("edge.enabled") : t("edge.disabled")}
                    </Badge>
                  </Table.Cell>
                  <Table.Cell className="w-px text-right whitespace-nowrap">
                    <div className="flex items-center justify-end gap-1">
                      <Button size="sm" variant="ghost" shape="square" aria-label={t("common.edit")} onClick={() => setEditing(r)}>
                        <PencilSimpleIcon size={16} />
                      </Button>
                      <Button size="sm" variant="ghost" shape="square" aria-label={t("common.delete")} onClick={() => setDeleting(r)}>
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
        <DynamicRouteDialog
          gwId={gw.id}
          initial={editing === "new" ? undefined : editing}
          onClose={() => setEditing(undefined)}
        />
      )}
      <ConfirmDelete
        open={deleting !== undefined}
        onOpenChange={(o) => !o && setDeleting(undefined)}
        kind={t("ai.dynamicRoute")}
        name={deleting?.name ?? ""}
        onConfirm={async () => {
          await remove.mutateAsync(deleting!.name);
        }}
      />
    </Section>
  );
}

function DynamicRouteDialog({
  gwId,
  initial,
  onClose,
}: {
  gwId: string;
  initial?: AiDynamicRoute;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [name, setName] = useState(initial?.name ?? "");
  const [graphText, setGraphText] = useState(
    initial ? JSON.stringify(initial.graph_json, null, 2) : STARTER_ROUTE_GRAPH,
  );
  const [enabled, setEnabled] = useState(initial?.enabled ?? true);

  const save = useChange(
    () =>
      call(`/ai-gateway/gateways/${encodeURIComponent(gwId)}/routes/${encodeURIComponent(name.trim())}`, {
        method: "PUT",
        json: { graph_json: JSON.parse(graphText), enabled },
      }),
    { done: t("ai.routeSaved"), invalidate: [["ai-routes", gwId]] },
  );

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={initial ? t("ai.editRoute") : t("ai.addRoute")}
      description={t("ai.routesHelp")}
      submitLabel={t("common.save")}
      disabled={!name.trim() || !graphText.trim()}
      onSubmit={async () => {
        await save.mutateAsync();
      }}
    >
      <div className="flex flex-col gap-3">
        <Input
          label={t("common.name")}
          placeholder="smart-router"
          value={name}
          disabled={Boolean(initial)}
          onChange={(e) => setName(e.target.value)}
          required
        />
        <InputArea label={t("ai.routeGraphJson")} value={graphText} onValueChange={setGraphText} rows={12} spellCheck={false} />
        <Switch label={t("edge.enabled")} checked={enabled} onCheckedChange={setEnabled} />
      </div>
    </FormDialog>
  );
}

function GuardrailsTab({ gw }: { gw: AiGateway }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const cur = (gw.guardrails_json ?? {}) as {
    enabled?: boolean;
    check_response?: boolean;
    categories?: Record<string, string>;
    keywords?: string[];
    moderation_url?: string;
  };
  const [enabled, setEnabled] = useState(Boolean(cur.enabled));
  const [checkResp, setCheckResp] = useState(Boolean(cur.check_response));
  const [secretsPolicy, setSecretsPolicy] = useState(cur.categories?.secrets ?? "block");
  const [piiPolicy, setPiiPolicy] = useState(cur.categories?.pii ?? "flag");
  const [kwPolicy, setKwPolicy] = useState(cur.categories?.custom_keyword ?? "block");
  const [keywords, setKeywords] = useState((cur.keywords ?? []).join(", "));
  const [moderationUrl, setModerationUrl] = useState(cur.moderation_url ?? "");

  const save = useChange(
    () =>
      call(`/ai-gateway/gateways/${encodeURIComponent(gw.id)}`, {
        method: "PUT",
        json: {
          ...gw,
          guardrails_json: {
            enabled,
            check_response: checkResp,
            categories: { secrets: secretsPolicy, pii: piiPolicy, custom_keyword: kwPolicy },
            keywords: keywords
              .split(",")
              .map((s) => s.trim())
              .filter(Boolean),
            moderation_url: moderationUrl.trim() || null,
          },
        },
      }),
    { done: t("ai.guardrailsSaved"), invalidate: [["ai-gateways"]] },
  );

  const policyItems = {
    ignore: t("ai.policies.ignore"),
    flag: t("ai.policies.flag"),
    block: t("ai.policies.block"),
    redact: t("ai.policies.redact"),
  };

  return (
    <Section
      title={t("ai.guardrailsTitle")}
      description={t("ai.guardrailsHelp")}
      actions={
        <Button size="sm" loading={save.isPending} onClick={() => save.mutate(undefined)}>
          {t("common.save")}
        </Button>
      }
    >
      <div className="flex flex-col gap-5">
        <div className="flex flex-wrap gap-6 rounded-lg border border-kumo-hairline bg-kumo-canvas p-4">
          <Switch label={t("ai.enableGuardrails")} checked={enabled} onCheckedChange={setEnabled} />
          <Switch label={t("ai.checkResponse")} checked={checkResp} onCheckedChange={setCheckResp} />
        </div>
        <div className="grid grid-cols-1 gap-4 sm:grid-cols-3">
          <Select
            label={t("ai.catSecrets")}
            className="w-full"
            value={secretsPolicy}
            onValueChange={(v) => v && setSecretsPolicy(String(v))}
            items={policyItems}
          >
            {(["ignore", "flag", "block", "redact"] as const).map((p) => (
              <Select.Option key={p} value={p}>
                {policyItems[p]}
              </Select.Option>
            ))}
          </Select>
          <Select
            label={t("ai.catPii")}
            className="w-full"
            value={piiPolicy}
            onValueChange={(v) => v && setPiiPolicy(String(v))}
            items={policyItems}
          >
            {(["ignore", "flag", "block", "redact"] as const).map((p) => (
              <Select.Option key={p} value={p}>
                {policyItems[p]}
              </Select.Option>
            ))}
          </Select>
          <Select
            label={t("ai.catKeywords")}
            className="w-full"
            value={kwPolicy}
            onValueChange={(v) => v && setKwPolicy(String(v))}
            items={policyItems}
          >
            {(["ignore", "flag", "block", "redact"] as const).map((p) => (
              <Select.Option key={p} value={p}>
                {policyItems[p]}
              </Select.Option>
            ))}
          </Select>
        </div>
        <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
          <Input
            label={t("ai.customKeywords")}
            placeholder="secret-project, confidential-term"
            value={keywords}
            onChange={(e) => setKeywords(e.target.value)}
          />
          <Input
            label={t("ai.moderationUrl")}
            placeholder="https://api.openai.com/v1/moderations"
            value={moderationUrl}
            onChange={(e) => setModerationUrl(e.target.value)}
          />
        </div>
      </div>
    </Section>
  );
}

function AiLogsTab({ gw }: { gw: AiGateway }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [search, setSearch] = useState("");
  const [selected, setSelected] = useState<AiGatewayLog>();
  const [dsDialog, setDsDialog] = useState(false);
  const [dsName, setDsName] = useState("");

  const queryPath = search.trim()
    ? `/ai-gateway/gateways/${encodeURIComponent(gw.id)}/logs?limit=100&search=${encodeURIComponent(search.trim())}`
    : `/ai-gateway/gateways/${encodeURIComponent(gw.id)}/logs?limit=100`;
  const logs = useAccountQuery<AiGatewayLog[]>(["ai-logs", gw.id, search], queryPath);
  const datasets = useAccountQuery<AiDataset[]>(
    ["ai-datasets", gw.id],
    `/ai-gateway/gateways/${encodeURIComponent(gw.id)}/datasets`,
  );

  const patchScore = useChange(
    ({ id, score }: { id: string; score: number }) =>
      call(`/ai-gateway/gateways/${encodeURIComponent(gw.id)}/logs/${encodeURIComponent(id)}`, {
        method: "PATCH",
        json: { score },
      }),
    { done: t("ai.feedbackSaved"), invalidate: [["ai-logs", gw.id]] },
  );

  const createDs = useChange(
    () =>
      call(`/ai-gateway/gateways/${encodeURIComponent(gw.id)}/datasets`, {
        method: "POST",
        json: { name: dsName.trim(), filter_json: { search: search.trim() || undefined } },
      }),
    { done: t("ai.datasetSaved"), invalidate: [["ai-datasets", gw.id]] },
  );

  return (
    <Section
      title={t("ai.logsTitle")}
      description={t("ai.logsHelp")}
      count={logs.data?.length}
      actions={
        <div className="flex items-center gap-2">
          <Button size="sm" variant="secondary" onClick={() => setDsDialog(true)}>
            {t("ai.saveDataset")}
          </Button>
          <Button size="sm" variant="secondary" icon={ArrowsClockwiseIcon} onClick={() => logs.refetch()}>
            {t("common.refresh")}
          </Button>
        </div>
      }
      toolbar={
        <div className="flex w-full flex-wrap items-center justify-between gap-2">
          <SearchField
            value={search}
            onChange={setSearch}
            placeholder={t("ai.searchLogs")}
            className="min-w-52 max-w-md flex-1"
          />
          {datasets.data && datasets.data.length > 0 && (
            <div className="flex flex-wrap items-center gap-1.5 text-xs">
              <span className="text-kumo-subtle">{t("ai.datasets")}:</span>
              {datasets.data.map((d) => (
                <Badge key={d.id} variant="neutral">
                  {d.name}
                </Badge>
              ))}
            </div>
          )}
        </div>
      }
      flush
    >
      <Async
        query={logs}
        empty={(list) => list.length === 0}
        emptyState={
          <EmptyState
            icon={<ListBulletsIcon size={32} />}
            title={t("ai.noLogs")}
            description={t("ai.noLogsHelp")}
          />
        }
      >
        {(list) => (
          <Table>
            <Table.Header>
              <Table.Row>
                <Table.Head>{t("obs.time")}</Table.Head>
                <Table.Head>{t("ai.provider")}</Table.Head>
                <Table.Head>{t("ai.model")}</Table.Head>
                <Table.Head>{t("ai.tier")}</Table.Head>
                <Table.Head>{t("ai.cacheStatus")}</Table.Head>
                <Table.Head>{t("ai.tokens")}</Table.Head>
                <Table.Head>{t("ai.cost")}</Table.Head>
                <Table.Head>{t("ai.latency")}</Table.Head>
                <Table.Head>{t("common.status")}</Table.Head>
              </Table.Row>
            </Table.Header>
            <Table.Body>
              {list.map((l) => (
                <Table.Row key={l.id} className="cursor-pointer" onClick={() => setSelected(l)}>
                  <Table.Cell className="whitespace-nowrap text-xs">
                    <Time value={l.occurred_at} />
                  </Table.Cell>
                  <Table.Cell>
                    <Mono className="text-xs font-medium">{l.provider}</Mono>
                  </Table.Cell>
                  <Table.Cell>
                    <Mono className="text-xs">{l.model ?? "—"}</Mono>
                  </Table.Cell>
                  <Table.Cell>
                    <Badge variant={l.credential_tier === "wholesale" ? "info" : "neutral"}>{l.credential_tier}</Badge>
                  </Table.Cell>
                  <Table.Cell>
                    <Badge variant={l.cached ? "success" : "neutral"}>{l.cached ? "HIT" : "MISS"}</Badge>
                  </Table.Cell>
                  <Table.Cell className="font-mono text-xs tabular-nums">{`${l.input_tokens}/${l.output_tokens}`}</Table.Cell>
                  <Table.Cell className="font-mono text-xs tabular-nums">{fmtUsd(l.cost_micros)}</Table.Cell>
                  <Table.Cell className="whitespace-nowrap font-mono text-xs tabular-nums">{`${l.duration_ms} ms`}</Table.Cell>
                  <Table.Cell>
                    <Badge variant={l.status >= 400 ? "error" : "success"}>{l.status}</Badge>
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
          title={`${selected.provider} / ${selected.model ?? "—"}`}
          description={selected.occurred_at}
          actions={<CopyChip value={selected.id} label={t("ai.logId")} />}
          footer={
            <>
              <div className="flex items-center gap-2">
                <Button
                  size="sm"
                  variant={selected.score === 1 ? "primary" : "secondary"}
                  icon={ThumbsUpIcon}
                  onClick={() => patchScore.mutate({ id: selected.id, score: 1 })}
                >
                  {t("ai.upvote")}
                </Button>
                <Button
                  size="sm"
                  variant={selected.score === -1 ? "primary" : "secondary"}
                  icon={ThumbsDownIcon}
                  onClick={() => patchScore.mutate({ id: selected.id, score: -1 })}
                >
                  {t("ai.downvote")}
                </Button>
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
                [t("ai.tier"), <Badge key="t" variant="info">{selected.credential_tier}</Badge>],
                [t("ai.step"), String(selected.step)],
                [t("ai.kpi.avgTtft"), selected.ttft_ms != null ? `${selected.ttft_ms} ms` : "—"],
                [t("obs.duration"), `${selected.duration_ms} ms`],
                [t("ai.tokens"), `${selected.input_tokens} in / ${selected.output_tokens} out`],
                [t("ai.cost"), fmtUsd(selected.cost_micros)],
                ...(selected.guardrail_status
                  ? [[t("ai.tabs.guardrails"), <Badge key="g" variant="warning">{selected.guardrail_status}</Badge>] as [string, React.ReactNode]]
                  : []),
              ]}
            />
            {selected.request_preview && (
              <div className="flex flex-col gap-1">
                <span className="text-sm font-medium">{t("ai.requestPreview")}</span>
                <pre className="max-h-48 overflow-auto rounded-lg border border-kumo-hairline bg-kumo-canvas p-3 font-mono text-xs">
                  {selected.request_preview}
                </pre>
              </div>
            )}
            {selected.response_preview && (
              <div className="flex flex-col gap-1">
                <span className="text-sm font-medium">{t("ai.responsePreview")}</span>
                <pre className="max-h-48 overflow-auto rounded-lg border border-kumo-hairline bg-kumo-canvas p-3 font-mono text-xs">
                  {selected.response_preview}
                </pre>
              </div>
            )}
          </div>
        </Drawer>
      )}

      {dsDialog && (
        <FormDialog
          open
          onOpenChange={(o) => !o && setDsDialog(false)}
          title={t("ai.saveDataset")}
          submitLabel={t("common.save")}
          disabled={!dsName.trim()}
          onSubmit={async () => {
            await createDs.mutateAsync();
            setDsName("");
          }}
        >
          <Input label={t("common.name")} value={dsName} onChange={(e) => setDsName(e.target.value)} required />
        </FormDialog>
      )}
    </Section>
  );
}

function GatewayDialog({ initial, onClose }: { initial?: AiGateway; onClose: () => void }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [id, setId] = useState(initial?.id ?? "default");
  const [authReq, setAuthReq] = useState(initial?.auth_required ?? true);
  const [byokOnly, setByokOnly] = useState(initial?.byok_only ?? false);
  const [collectLogs, setCollectLogs] = useState(initial?.collect_logs ?? true);
  const [cacheEnabled, setCacheEnabled] = useState(initial?.cache_enabled ?? false);
  const [cacheTtl, setCacheTtl] = useState(String(initial?.cache_ttl_secs ?? 300));
  const [rpm, setRpm] = useState(String(initial?.rate_limit_rpm ?? 0));
  const [tpm, setTpm] = useState(String(initial?.rate_limit_tpm ?? 0));

  const save = useChange(
    () => {
      const body = {
        id: id.trim(),
        auth_required: authReq,
        byok_only: byokOnly,
        collect_logs: collectLogs,
        cache_enabled: cacheEnabled,
        cache_ttl_secs: Number(cacheTtl) || 300,
        rate_limit_rpm: Number(rpm) || 0,
        rate_limit_tpm: Number(tpm) || 0,
        guardrails_json: initial?.guardrails_json ?? {},
      };
      return initial
        ? call(`/ai-gateway/gateways/${encodeURIComponent(initial.id)}`, { method: "PUT", json: body })
        : call("/ai-gateway/gateways", { method: "POST", json: body });
    },
    { done: t("ai.gatewaySaved"), invalidate: [["ai-gateways"]] },
  );

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={initial ? t("ai.editGateway") : t("ai.createGateway")}
      submitLabel={t("common.save")}
      disabled={!id.trim()}
      onSubmit={async () => {
        await save.mutateAsync();
      }}
    >
      <div className="flex flex-col gap-4">
        <Input label={t("ai.gatewayId")} value={id} disabled={Boolean(initial)} onChange={(e) => setId(e.target.value)} required />
        <div className="flex flex-col gap-3 rounded-lg border border-kumo-hairline bg-kumo-canvas p-3.5">
          <Switch label={t("ai.authRequired")} checked={authReq} onCheckedChange={setAuthReq} />
          <Switch label={t("ai.byokOnly")} checked={byokOnly} onCheckedChange={setByokOnly} />
          <Switch label={t("ai.collectLogs")} checked={collectLogs} onCheckedChange={setCollectLogs} />
          <Switch label={t("ai.cacheEnabled")} checked={cacheEnabled} onCheckedChange={setCacheEnabled} />
        </div>
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
          <Input label={t("ai.cacheTtl")} type="number" min={0} value={cacheTtl} onChange={(e) => setCacheTtl(e.target.value)} />
          <Input label={t("ai.rpmLimit")} type="number" min={0} value={rpm} onChange={(e) => setRpm(e.target.value)} />
          <Input label={t("ai.tpmLimit")} type="number" min={0} value={tpm} onChange={(e) => setTpm(e.target.value)} />
        </div>
      </div>
    </FormDialog>
  );
}
