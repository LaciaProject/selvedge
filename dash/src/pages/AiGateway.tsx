import { Badge } from "@cloudflare/kumo/components/badge";
import { Banner } from "@cloudflare/kumo/components/banner";
import { Button } from "@cloudflare/kumo/components/button";
import { Input, InputArea } from "@cloudflare/kumo/components/input";
import { Select } from "@cloudflare/kumo/components/select";
import { Switch } from "@cloudflare/kumo/components/switch";
import { Table } from "@cloudflare/kumo/components/table";
import {
  ArrowsClockwiseIcon,
  ChartBarIcon,
  CodeIcon,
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

import {
  AiKeyPoolEditor,
  buildKeyPoolPayload,
  firstEnteredSecret,
  initKeyPoolDraft,
  type KeyPoolDraftRow,
} from "../components/AiKeyPoolEditor";
import {
  API_PROTOCOLS,
  AiModelListEditor,
  type AiApiProtocol,
  defaultProtocolForProvider,
  protocolShortLabel,
} from "../components/AiModelListEditor";
import { AiPlatformTab } from "../components/AiPlatformTab";
import { AiPoliciesTab } from "../components/AiPoliciesTab";
import { ConfirmDelete, FormDialog } from "../components/dialogs";
import { Drawer } from "../components/Drawer";
import { UrlTabs } from "../components/TabbedPage";
import { Async, CopyChip, EmptyState, Facts, KpiCard, Mono, Page, SearchField, Section, Time } from "../components/ui";
import { useAccountApi, useAccountQuery, useChange } from "../lib/hooks";
import { notifyDone, notifyFailed } from "../lib/toast";
import type {
  AccessApp,
  AccessPolicy,
  AiAccountCredits,
  AiAccountCreditsOverview,
  AiAnalyticsReport,
  AiDataset,
  AiDynamicRoute,
  AiGateway,
  AiGatewayLog,
  AiProviderKey,
  NewToken,
  PlatformProviderSummary,
} from "../lib/types";

const BUILTIN_PROVIDERS: readonly { id: string; label: string; defaultUrl: string; sampleModel: string }[] = [
  { id: "openai", label: "OpenAI", defaultUrl: "https://api.openai.com/v1", sampleModel: "gpt-4o-mini" },
  { id: "anthropic", label: "Anthropic", defaultUrl: "https://api.anthropic.com", sampleModel: "claude-sonnet-4-5" },
  {
    id: "google-ai-studio",
    label: "Google AI Studio",
    defaultUrl: "https://generativelanguage.googleapis.com",
    sampleModel: "gemini-2.5-flash",
  },
  { id: "deepseek", label: "DeepSeek", defaultUrl: "https://api.deepseek.com/v1", sampleModel: "deepseek-chat" },
  { id: "groq", label: "Groq", defaultUrl: "https://api.groq.com/openai/v1", sampleModel: "llama-3.3-70b-versatile" },
  { id: "mistral", label: "Mistral", defaultUrl: "https://api.mistral.ai/v1", sampleModel: "mistral-large-latest" },
  { id: "openrouter", label: "OpenRouter", defaultUrl: "https://openrouter.ai/api/v1", sampleModel: "openai/gpt-4o-mini" },
  { id: "xai", label: "xAI (Grok)", defaultUrl: "https://api.x.ai/v1", sampleModel: "grok-3-mini" },
  { id: "perplexity", label: "Perplexity", defaultUrl: "https://api.perplexity.ai", sampleModel: "sonar" },
  { id: "cohere", label: "Cohere", defaultUrl: "https://api.cohere.ai/compatibility/v1", sampleModel: "command-r-plus" },
  { id: "together", label: "Together AI", defaultUrl: "https://api.together.xyz/v1", sampleModel: "meta-llama/Llama-3.3-70B-Instruct-Turbo" },
  { id: "fireworks", label: "Fireworks AI", defaultUrl: "https://api.fireworks.ai/inference/v1", sampleModel: "accounts/fireworks/models/llama-v3p3-70b-instruct" },
  { id: "cerebras", label: "Cerebras", defaultUrl: "https://api.cerebras.ai/v1", sampleModel: "llama3.3-70b" },
  { id: "huggingface", label: "Hugging Face", defaultUrl: "https://router.huggingface.co/v1", sampleModel: "Qwen/Qwen2.5-72B-Instruct" },
];

function resolveGatewayBaseUrl(aiGatewayHost: string | null | undefined, account: string, gwId: string): {
  configured: boolean;
  baseUrl: string;
} {
  const host = aiGatewayHost?.trim();
  if (!host) {
    return {
      configured: false,
      baseUrl: `https://<ai-gateway-host>/v1/${account}/${gwId}`,
    };
  }
  const origin = /^https?:\/\//i.test(host) ? host.replace(/\/+$/, "") : `https://${host.replace(/\/+$/, "")}`;
  return {
    configured: true,
    baseUrl: `${origin}/v1/${account}/${gwId}`,
  };
}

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
  const creditsInfo = useAccountQuery<AiAccountCreditsOverview>(["ai-credits"], "/ai-gateway/credits");

  const [creating, setCreating] = useState(false);
  const [editing, setEditing] = useState<AiGateway>();
  const [deleting, setDeleting] = useState<AiGateway>();
  const [apiDrawerProtocol, setApiDrawerProtocol] = useState<ConnectProtocol | null>(null);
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
  const aiGatewayHost = creditsInfo.data?.ai_gateway_host;
  const platformProviders = creditsInfo.data?.platform_providers ?? [];
  const resolvedUrl = activeGw
    ? resolveGatewayBaseUrl(aiGatewayHost, account, activeGw.id)
    : undefined;

  return (
    <Page
      title={t("ai.title")}
      description={t("ai.description")}
      actions={
        <div className="flex flex-wrap items-center gap-2">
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
              <Button variant="secondary" icon={CodeIcon} onClick={() => setApiDrawerProtocol("chat")}>
                {t("ai.apiButton")}
              </Button>
              <Button variant="secondary" icon={PencilSimpleIcon} onClick={() => setEditing(activeGw)}>
                {t("common.edit")}
              </Button>
              <Button variant="ghost" shape="square" aria-label={t("common.delete")} onClick={() => setDeleting(activeGw)}>
                <TrashIcon size={16} />
              </Button>
              <span aria-hidden="true" className="hidden h-5 w-px bg-kumo-hairline sm:block" />
            </>
          )}
          <Button variant="primary" icon={PlusIcon} onClick={() => setCreating(true)}>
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
          activeGw && resolvedUrl ? (
            <div className="flex flex-col gap-5">
              <GatewayQuickBar
                gw={activeGw}
                baseUrl={resolvedUrl.baseUrl}
                hostConfigured={resolvedUrl.configured}
                onOpenApi={(proto) => setApiDrawerProtocol(proto)}
              />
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
                  {
                    value: "platform",
                    label: t("ai.tabs.platform"),
                    render: () => <AiPlatformTab gw={activeGw} baseUrl={resolvedUrl.baseUrl} />,
                  },
                  {
                    value: "keys",
                    label: t("ai.tabs.keys"),
                    render: () => (
                      <ProviderKeysTab
                        gw={activeGw}
                        baseUrl={resolvedUrl.baseUrl}
                        platformProviders={platformProviders}
                        onOpenPlatform={() => jumpTab("platform")}
                      />
                    ),
                  },
                  { value: "policies", label: t("ai.tabs.policies"), render: () => <AiPoliciesTab gw={activeGw} /> },
                  { value: "routes", label: t("ai.tabs.routes"), render: () => <DynamicRoutesTab gw={activeGw} /> },
                  { value: "guardrails", label: t("ai.tabs.guardrails"), render: () => <GuardrailsTab gw={activeGw} /> },
                  { value: "logs", label: t("ai.tabs.logs"), render: () => <AiLogsTab gw={activeGw} /> },
                ]}
              />
            </div>
          ) : null
        }
      </Async>

      {apiDrawerProtocol && activeGw && resolvedUrl && (
        <ApiConnectDrawer
          gw={activeGw}
          baseUrl={resolvedUrl.baseUrl}
          hostConfigured={resolvedUrl.configured}
          platformProviders={platformProviders}
          initialProtocol={apiDrawerProtocol}
          onClose={() => setApiDrawerProtocol(null)}
        />
      )}
      {creating && <GatewayDialog aiGatewayHost={aiGatewayHost} onClose={() => setCreating(false)} />}
      {editing && (
        <GatewayDialog
          initial={editing}
          aiGatewayHost={aiGatewayHost}
          onClose={() => setEditing(undefined)}
        />
      )}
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

function GatewayQuickBar({
  gw,
  baseUrl,
  hostConfigured,
  onOpenApi,
}: {
  gw: AiGateway;
  baseUrl: string;
  hostConfigured: boolean;
  onOpenApi: (protocol: ConnectProtocol) => void;
}) {
  const { t } = useTranslation();
  const guardrailsOn = Boolean((gw.guardrails_json as { enabled?: boolean } | null)?.enabled);
  const compatBase = `${baseUrl}/compat`;
  const quickProtocols: { id: ConnectProtocol; label: string; path: string }[] = [
    { id: "chat", label: "OpenAI Chat Completions", path: "/compat/chat/completions" },
    { id: "responses", label: "OpenAI Responses", path: "/compat/responses" },
    { id: "anthropic", label: "Anthropic Messages", path: "/compat/messages" },
  ];
  return (
    <div className="flex flex-col gap-3 rounded-lg border border-kumo-line bg-kumo-base px-4 py-3.5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <span className="text-xs font-medium text-kumo-subtle">{t("ai.compatBaseUrl")}</span>
          <CopyChip value={compatBase} label={compatBase} />
          {!hostConfigured && <Badge variant="warning">{t("ai.hostNotConfigured")}</Badge>}
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          <Badge variant={gw.auth_required ? "info" : "neutral"}>
            {gw.auth_required ? t("ai.flags.auth") : t("ai.flags.public")}
          </Badge>
          {gw.access_mode && gw.access_mode !== "disabled" && (
            <Badge variant={gw.access_mode === "required" ? "info" : "success"}>
              {t(`ai.accessModes.${gw.access_mode}`)}
            </Badge>
          )}
          <Badge variant={gw.byok_only ? "warning" : "neutral"}>
            {gw.byok_only ? t("ai.flags.byokOnly") : t("ai.flags.wholesale")}
          </Badge>
          {gw.cache_enabled && <Badge variant="success">{`${t("ai.flags.cache")} ${gw.cache_ttl_secs}s`}</Badge>}
          {gw.collect_logs && <Badge variant="neutral">{t("ai.flags.logs")}</Badge>}
          {guardrailsOn && <Badge variant="info">{t("ai.flags.guardrails")}</Badge>}
        </div>
      </div>
      <div className="flex flex-wrap items-center gap-2 border-t border-kumo-hairline pt-2.5 text-xs">
        <span className="font-medium text-kumo-subtle">{t("ai.protocolsLabel")}</span>
        {quickProtocols.map((p) => (
          <button
            key={p.id}
            type="button"
            onClick={() => onOpenApi(p.id)}
            className="inline-flex items-center gap-1.5 rounded-md border border-kumo-hairline bg-kumo-canvas px-2.5 py-1 text-xs leading-none transition-colors hover:border-kumo-line hover:bg-kumo-tint"
          >
            <span className="font-medium text-kumo-default">{p.label}</span>
            <code className="font-mono text-[11px] leading-none text-kumo-subtle">{p.path}</code>
          </button>
        ))}
      </div>
    </div>
  );
}

type ConnectProtocol = "chat" | "responses" | "anthropic" | "universal" | "worker";

function ApiConnectDrawer({
  gw,
  baseUrl,
  hostConfigured,
  platformProviders,
  initialProtocol = "chat",
  onClose,
}: {
  gw: AiGateway;
  baseUrl: string;
  hostConfigured: boolean;
  platformProviders: PlatformProviderSummary[];
  initialProtocol?: ConnectProtocol;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const { account, call } = useAccountApi();
  const keys = useAccountQuery<AiProviderKey[]>(
    ["ai-keys", gw.id],
    `/ai-gateway/gateways/${encodeURIComponent(gw.id)}/provider-keys`,
  );

  const [protocol, setProtocol] = useState<ConnectProtocol>(initialProtocol);
  const [selectedProv, setSelectedProv] = useState<string>("openai");
  const [selectedModelOverride, setSelectedModelOverride] = useState<string>("");
  const [mintedToken, setMintedToken] = useState<NewToken | null>(null);

  const mintKey = useChange(
    () => {
      const stamp = new Date().toISOString().slice(0, 10);
      return call<NewToken>("/selvedge/tokens", {
        method: "POST",
        json: {
          name: `ai-gateway-${gw.id}-${stamp}`,
          permissions: {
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
            ai_gateway_run: true,
            ai_gateway_ids: [gw.id],
          },
        },
      });
    },
    {
      done: t("ai.connect.keyCreated"),
      invalidate: [["tokens"]],
    },
  );

  const providerOptions = (() => {
    const map = new Map<string, { label: string; sampleModel: string; models: string[] }>();
    for (const bp of BUILTIN_PROVIDERS) {
      map.set(bp.id, { label: bp.label, sampleModel: bp.sampleModel, models: [bp.sampleModel] });
    }
    for (const pp of platformProviders) {
      const prev = map.get(pp.provider);
      const merged = [...new Set([...(pp.models ?? []), ...(prev?.models ?? [])])];
      map.set(pp.provider, {
        label: prev ? prev.label : `${pp.display_name} (${pp.provider})`,
        sampleModel: merged[0] ?? prev?.sampleModel ?? "your-model",
        models: merged,
      });
    }
    for (const k of keys.data ?? []) {
      const prev = map.get(k.provider);
      const merged = [...new Set([...(k.models ?? []), ...(prev?.models ?? [])])];
      map.set(k.provider, {
        label: k.display_name ? `${k.display_name} (${k.provider})` : prev?.label ?? k.provider,
        sampleModel: merged[0] ?? prev?.sampleModel ?? "your-model",
        models: merged,
      });
    }
    return [...map.entries()];
  })();

  const activeEntry = providerOptions.find(([id]) => id === selectedProv) ?? providerOptions[0];
  const provId = activeEntry[0];
  const availModels = activeEntry[1].models;
  const sampleModel =
    selectedModelOverride && availModels.includes(selectedModelOverride)
      ? selectedModelOverride
      : activeEntry[1].sampleModel;
  const fullModel = `${provId}/${sampleModel}`;
  const compatBase = `${baseUrl}/compat`;
  const bearerHeaderLine = gw.auth_required ? `  -H "Authorization: Bearer $SELVEDGE_API_TOKEN" \\\n` : "";
  const anthHeaderLine = gw.auth_required ? `  -H "x-api-key: $SELVEDGE_API_TOKEN" \\\n` : "";

  const endpointUrl =
    protocol === "chat"
      ? `${compatBase}/chat/completions`
      : protocol === "responses"
        ? `${compatBase}/responses`
        : protocol === "anthropic"
          ? `${compatBase}/messages`
          : baseUrl;

  const curlSnippet =
    protocol === "chat"
      ? `curl "${compatBase}/chat/completions" \\\n  -H "Content-Type: application/json" \\\n${bearerHeaderLine}  -d '{\n    "model": "${fullModel}",\n    "messages": [{"role": "user", "content": "Hello from Selvedge AI Gateway"}]\n  }'`
      : protocol === "responses"
        ? `curl "${compatBase}/responses" \\\n  -H "Content-Type: application/json" \\\n${bearerHeaderLine}  -d '{\n    "model": "${fullModel}",\n    "input": "Hello from Selvedge AI Gateway"\n  }'`
        : protocol === "anthropic"
          ? `curl "${compatBase}/messages" \\\n  -H "Content-Type: application/json" \\\n  -H "anthropic-version: 2023-06-01" \\\n${anthHeaderLine}  -d '{\n    "model": "${fullModel}",\n    "max_tokens": 1024,\n    "messages": [{"role": "user", "content": "Hello from Selvedge AI Gateway"}]\n  }'`
          : protocol === "universal"
            ? `curl "${baseUrl}" \\\n  -H "Content-Type: application/json" \\\n${bearerHeaderLine}  -d '[\n    {\n      "provider": "${provId}",\n      "endpoint": "chat/completions",\n      "query": {"model": "${sampleModel}", "messages": [{"role": "user", "content": "Hello"}]}\n    },\n    {\n      "provider": "deepseek",\n      "endpoint": "chat/completions",\n      "query": {"model": "deepseek-chat", "messages": [{"role": "user", "content": "Hello"}]}\n    }\n  ]'`
            : `// wrangler.jsonc\n{\n  "ai": { "binding": "AI" }\n}\n\n// index.js\nexport default {\n  async fetch(_req, env) {\n    const res = await env.AI.run(\n      "${fullModel}",\n      { messages: [{ role: "user", content: "Hello" }] },\n      { gateway: { id: "${gw.id}" } }\n    );\n    return Response.json({ logId: await env.AI.aiGatewayLogId, res });\n  }\n};`;

  const sdkSnippet =
    protocol === "chat"
      ? `import OpenAI from "openai";\n\nconst client = new OpenAI({\n  baseURL: "${compatBase}",\n  apiKey: process.env.SELVEDGE_API_TOKEN,\n});\n\nconst out = await client.chat.completions.create({\n  model: "${fullModel}",\n  messages: [{ role: "user", content: "Hello" }],\n});`
      : protocol === "responses"
        ? `import OpenAI from "openai";\n\nconst client = new OpenAI({\n  baseURL: "${compatBase}",\n  apiKey: process.env.SELVEDGE_API_TOKEN,\n});\n\nconst out = await client.responses.create({\n  model: "${fullModel}",\n  input: "Hello",\n});`
        : protocol === "anthropic"
          ? `import Anthropic from "@anthropic-ai/sdk";\n\nconst client = new Anthropic({\n  baseURL: "${compatBase}",\n  apiKey: process.env.SELVEDGE_API_TOKEN,\n});\n\nconst out = await client.messages.create({\n  model: "${fullModel}",\n  max_tokens: 1024,\n  messages: [{ role: "user", content: "Hello" }],\n});`
          : null;

  const protocols: { id: ConnectProtocol; label: string }[] = [
    { id: "chat", label: "OpenAI Chat Completions" },
    { id: "responses", label: "OpenAI Responses" },
    { id: "anthropic", label: "Anthropic Messages" },
    { id: "universal", label: t("ai.connect.universal") },
    { id: "worker", label: "Workers env.AI" },
  ];

  return (
    <Drawer
      open
      onOpenChange={(o) => !o && onClose()}
      title={t("ai.connect.title", { id: gw.id })}
      description={t("ai.connect.help")}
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
        {!hostConfigured && (
          <div className="rounded-lg border border-kumo-warning/40 bg-kumo-warning/10 p-3 text-xs text-kumo-default">
            {t("ai.connect.hostHint")}
          </div>
        )}

        <div className="flex flex-col gap-2.5 rounded-lg border border-kumo-hairline bg-kumo-canvas px-3.5 py-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="min-w-0 flex-1 text-xs leading-relaxed text-kumo-subtle">
              <span className="font-medium text-kumo-default">{t("ai.connect.apiKeyTitle")}</span>{" "}
              {t("ai.connect.apiKeyHint")}
            </div>
            <div className="flex shrink-0 flex-wrap items-center gap-1.5">
              <Button
                size="sm"
                variant="primary"
                icon={KeyIcon}
                loading={mintKey.isPending}
                onClick={async () => {
                  const created = await mintKey.mutateAsync();
                  setMintedToken(created);
                }}
              >
                {t("ai.connect.generateKey")}
              </Button>
              <Button
                size="sm"
                variant="secondary"
                onClick={() => {
                  onClose();
                  navigate({ to: "/accounts/$account/settings", params: { account }, search: { tab: "tokens" } });
                }}
              >
                {t("ai.connect.manageTokens")}
              </Button>
            </div>
          </div>
          {mintedToken && (
            <div className="flex flex-col gap-1.5 rounded-md border border-kumo-brand/30 bg-kumo-base p-2.5">
              <div className="flex items-center justify-between gap-2 text-xs">
                <span className="font-medium text-kumo-default">{mintedToken.name}</span>
                <div className="flex items-center gap-1.5">
                  <Badge variant="success">{t("governance.scopes.ai_gateway")}</Badge>
                  <Badge variant="neutral">{gw.id}</Badge>
                </div>
              </div>
              <CopyChip value={mintedToken.value} label={mintedToken.value} className="w-full justify-between" />
              <span className="text-[11px] text-kumo-subtle">{t("settings.tokenOnce")}</span>
            </div>
          )}
        </div>

        <div className="grid grid-cols-1 gap-3 rounded-lg border border-kumo-hairline bg-kumo-canvas p-3.5">
          <div className="flex flex-col gap-1">
            <span className="text-xs font-medium text-kumo-subtle">{t("ai.connect.gatewayBaseUrl")}</span>
            <CopyChip value={baseUrl} label={baseUrl} className="w-full justify-between" />
          </div>
          <div className="flex flex-col gap-1">
            <span className="text-xs font-medium text-kumo-subtle">{t("ai.compatBaseUrl")}</span>
            <CopyChip value={compatBase} label={compatBase} className="w-full justify-between" />
          </div>
          <div className="flex flex-col gap-1">
            <span className="text-xs font-medium text-kumo-subtle">{t("ai.connect.nativeBaseUrl")}</span>
            <CopyChip value={`${baseUrl}/${provId}`} label={`${baseUrl}/${provId}`} className="w-full justify-between" />
          </div>
        </div>

        <div className="flex flex-col gap-2">
          <span className="text-xs font-medium text-kumo-subtle">{t("ai.connect.protocol")}</span>
          <div className="flex flex-wrap gap-1.5">
            {protocols.map((p) => (
              <button
                key={p.id}
                type="button"
                onClick={() => setProtocol(p.id)}
                className={`rounded-md border px-2.5 py-1.5 text-xs font-medium transition-colors ${
                  protocol === p.id
                    ? "border-kumo-brand bg-kumo-brand/10 text-kumo-brand"
                    : "border-kumo-line bg-kumo-base text-kumo-subtle hover:text-kumo-default"
                }`}
              >
                {p.label}
              </button>
            ))}
          </div>
        </div>

        <div className="grid grid-cols-1 items-start gap-3 sm:grid-cols-2">
          <Select
            label={t("ai.connect.targetProvider")}
            className="w-full"
            value={provId}
            onValueChange={(v) => {
              if (!v) return;
              setSelectedProv(String(v));
              setSelectedModelOverride("");
            }}
            items={Object.fromEntries(providerOptions.map(([id, info]) => [id, info.label]))}
          >
            {providerOptions.map(([id, info]) => (
              <Select.Option key={id} value={id}>
                {info.label}
              </Select.Option>
            ))}
          </Select>
          {availModels.length > 0 && (
            <Select
              label={t("ai.model")}
              className="w-full"
              value={sampleModel}
              onValueChange={(v) => v && setSelectedModelOverride(String(v))}
              items={Object.fromEntries(availModels.map((m) => [m, m]))}
            >
              {availModels.map((m) => (
                <Select.Option key={m} value={m}>
                  {m}
                </Select.Option>
              ))}
            </Select>
          )}
        </div>

        {protocol !== "worker" && (
          <div className="flex flex-col gap-1">
            <span className="text-xs font-medium text-kumo-subtle">{t("ai.connect.endpoint")}</span>
            <CopyChip value={endpointUrl} label={`POST ${endpointUrl}`} className="w-full justify-between" />
          </div>
        )}

        <div className="flex flex-col gap-1.5">
          <div className="flex items-center justify-between">
            <span className="text-xs font-medium text-kumo-subtle">
              {protocol === "worker" ? "Workers Binding" : "cURL"}
            </span>
            <CopyChip value={curlSnippet} label={t("common.copy")} />
          </div>
          <pre className="overflow-x-auto rounded-lg border border-kumo-hairline bg-kumo-canvas p-3 font-mono text-xs leading-relaxed">
            {curlSnippet}
          </pre>
        </div>

        {sdkSnippet && (
          <div className="flex flex-col gap-1.5">
            <div className="flex items-center justify-between">
              <span className="text-xs font-medium text-kumo-subtle">{"SDK (TypeScript / JS)"}</span>
              <CopyChip value={sdkSnippet} label={t("common.copy")} />
            </div>
            <pre className="overflow-x-auto rounded-lg border border-kumo-hairline bg-kumo-canvas p-3 font-mono text-xs leading-relaxed">
              {sdkSnippet}
            </pre>
          </div>
        )}
      </div>
    </Drawer>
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
        active={activeTab === "platform"}
        onClick={() => onJumpTab("platform")}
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

function ProviderKeysTab({
  gw,
  baseUrl,
  platformProviders,
  onOpenPlatform,
}: {
  gw: AiGateway;
  baseUrl: string;
  platformProviders: PlatformProviderSummary[];
  onOpenPlatform: () => void;
}) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const keys = useAccountQuery<AiProviderKey[]>(
    ["ai-keys", gw.id],
    `/ai-gateway/gateways/${encodeURIComponent(gw.id)}/provider-keys`,
  );
  const [editingKey, setEditingKey] = useState<AiProviderKey | "new">();
  const [deleting, setDeleting] = useState<AiProviderKey>();
  const remove = useChange(
    (id: string) => call(`/ai-gateway/gateways/${encodeURIComponent(gw.id)}/provider-keys/${id}`, { method: "DELETE" }),
    { done: t("ai.keyDeleted"), invalidate: [["ai-keys", gw.id], ["ai-credits"]], silentError: true },
  );

  const platformSet = new Set(platformProviders.map((p) => p.provider));

  return (
    <div className="flex flex-col gap-5">
      <Banner
        variant="default"
        description={t("ai.keyPrecedenceNote")}
      />
      <Section
        title={t("ai.keysTitle")}
        description={t("ai.keysHelp")}
        count={keys.data?.length}
        actions={
          <div className="flex items-center gap-2">
            {platformProviders.length > 0 && (
              <Button size="sm" variant="secondary" onClick={onOpenPlatform}>
                {t("ai.viewPlatformCatalog", { count: platformProviders.length })}
              </Button>
            )}
            <Button size="sm" icon={PlusIcon} onClick={() => setEditingKey("new")}>
              {t("ai.addKey")}
            </Button>
          </div>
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
                <Button icon={PlusIcon} onClick={() => setEditingKey("new")}>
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
                  <Table.Head>{t("ai.apiProtocol")}</Table.Head>
                  <Table.Head>{t("ai.modelsSection")}</Table.Head>
                  <Table.Head>{t("ai.compatModelPrefix")}</Table.Head>
                  <Table.Head>{t("ai.baseUrl")}</Table.Head>
                  <Table.Head>{t("common.status")}</Table.Head>
                  <Table.Head />
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {list.map((k) => {
                  const isCustom = k.provider.startsWith("custom/");
                  const builtin = BUILTIN_PROVIDERS.find((b) => b.id === k.provider);
                  const firstModel = k.models?.[0] ?? builtin?.sampleModel ?? "model";
                  return (
                    <Table.Row key={k.id}>
                      <Table.Cell>
                        <div className="flex flex-col gap-0.5">
                          <div className="flex items-center gap-1.5">
                            <Mono className="text-xs font-medium">{k.provider}</Mono>
                            {isCustom && <Badge variant="info">{t("ai.customBadge")}</Badge>}
                            {platformSet.has(k.provider) && (
                              <Badge variant="info">{t("ai.platformTab.sourceByokOverride")}</Badge>
                            )}
                            {(k.key_count ?? 0) > 1 && (
                              <Badge variant="success" className="tabular-nums">
                                {t("ai.keyPoolCount", { count: k.key_count })}
                              </Badge>
                            )}
                            {k.alias !== "default" && <Badge variant="neutral">{k.alias}</Badge>}
                          </div>
                          {k.display_name && <span className="text-xs text-kumo-subtle">{k.display_name}</span>}
                        </div>
                      </Table.Cell>
                      <Table.Cell className="whitespace-nowrap">
                        <Badge variant="neutral">{protocolShortLabel(k.api_protocol)}</Badge>
                      </Table.Cell>
                      <Table.Cell className="whitespace-nowrap">
                        {k.models && k.models.length > 0 ? (
                          <div className="flex items-center gap-1">
                            <Mono className="max-w-36 truncate text-xs">{k.models[0]}</Mono>
                            {k.models.length > 1 && (
                              <Badge variant="neutral" className="tabular-nums">{`+${k.models.length - 1}`}</Badge>
                            )}
                          </div>
                        ) : (
                          <span className="text-xs text-kumo-subtle">{"—"}</span>
                        )}
                      </Table.Cell>
                      <Table.Cell>
                        <CopyChip value={`${k.provider}/${firstModel}`} label={`${k.provider}/${firstModel}`} />
                      </Table.Cell>
                      <Table.Cell>
                        <Mono className="max-w-xs truncate text-xs text-kumo-subtle">
                          {k.base_url ?? builtin?.defaultUrl ?? "default"}
                        </Mono>
                      </Table.Cell>
                      <Table.Cell>
                        <Badge variant={k.enabled ? "success" : "neutral"} appearance="dot">
                          {k.enabled ? t("edge.enabled") : t("edge.disabled")}
                        </Badge>
                      </Table.Cell>
                      <Table.Cell className="w-px text-right whitespace-nowrap">
                        <div className="flex items-center justify-end gap-1">
                          <Button
                            size="sm"
                            variant="ghost"
                            shape="square"
                            aria-label={t("common.edit")}
                            onClick={() => setEditingKey(k)}
                          >
                            <PencilSimpleIcon size={16} />
                          </Button>
                          <Button
                            size="sm"
                            variant="ghost"
                            shape="square"
                            aria-label={t("common.delete")}
                            onClick={() => setDeleting(k)}
                          >
                            <TrashIcon size={16} />
                          </Button>
                        </div>
                      </Table.Cell>
                    </Table.Row>
                  );
                })}
              </Table.Body>
            </Table>
          )}
        </Async>
        {editingKey && (
          <ProviderKeyDialog
            gwId={gw.id}
            initial={editingKey === "new" ? undefined : editingKey}
            onClose={() => setEditingKey(undefined)}
          />
        )}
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

      {platformProviders.length > 0 && (
        <Section
          title={t("ai.platformSharedTitle")}
          description={t("ai.platformSharedHelp")}
          count={platformProviders.length}
          flush
        >
          <Table>
            <Table.Header>
              <Table.Row>
                <Table.Head>{t("ai.provider")}</Table.Head>
                <Table.Head>{t("common.name")}</Table.Head>
                <Table.Head>{t("ai.compatModelPrefix")}</Table.Head>
                <Table.Head>{t("ai.connect.nativeBaseUrl")}</Table.Head>
              </Table.Row>
            </Table.Header>
            <Table.Body>
              {platformProviders.map((pp) => (
                <Table.Row key={pp.provider}>
                  <Table.Cell>
                    <div className="flex items-center gap-1.5">
                      <Mono className="text-xs font-medium">{pp.provider}</Mono>
                      {pp.is_custom && <Badge variant="info">{t("ai.customBadge")}</Badge>}
                    </div>
                  </Table.Cell>
                  <Table.Cell className="text-sm">{pp.display_name}</Table.Cell>
                  <Table.Cell>
                    <CopyChip value={`${pp.provider}/`} label={`${pp.provider}/…`} />
                  </Table.Cell>
                  <Table.Cell>
                    <CopyChip value={`${baseUrl}/${pp.provider}`} label={`${baseUrl}/${pp.provider}`} />
                  </Table.Cell>
                </Table.Row>
              ))}
            </Table.Body>
          </Table>
        </Section>
      )}
    </div>
  );
}

function ProviderKeyDialog({
  gwId,
  initial,
  onClose,
}: {
  gwId: string;
  initial?: AiProviderKey;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const initialIsCustom = Boolean(initial?.provider.startsWith("custom/"));
  const [mode, setMode] = useState<"builtin" | "custom">(initialIsCustom ? "custom" : "builtin");
  const [builtinProvider, setBuiltinProvider] = useState<string>(
    !initialIsCustom && initial ? initial.provider : "openai",
  );
  const [customSlug, setCustomSlug] = useState<string>(
    initialIsCustom && initial ? initial.provider.replace(/^custom\//, "") : "",
  );
  const [displayName, setDisplayName] = useState<string>(initial?.display_name ?? "");
  const [apiProtocol, setApiProtocol] = useState<AiApiProtocol>(
    (initial?.api_protocol as AiApiProtocol) ?? defaultProtocolForProvider(initial?.provider ?? "openai"),
  );
  const [models, setModels] = useState<string[]>(initial?.models ?? []);
  const [discovering, setDiscovering] = useState(false);
  const [alias, setAlias] = useState(initial?.alias ?? "default");
  const [baseUrl, setBaseUrl] = useState(initial?.base_url ?? "");
  const [keyRows, setKeyRows] = useState<KeyPoolDraftRow[]>(() => initKeyPoolDraft(initial?.api_keys));
  const [headersText, setHeadersText] = useState(
    initial && Object.keys(initial.extra_headers ?? {}).length > 0
      ? JSON.stringify(initial.extra_headers, null, 2)
      : "",
  );
  const [enabled, setEnabled] = useState(initial?.enabled ?? true);

  const normalizedSlug = customSlug.trim().toLowerCase();
  const resolvedProvider = mode === "custom" ? `custom/${normalizedSlug}` : builtinProvider;
  const parsedHeaders = (() => {
    const raw = headersText.trim();
    if (!raw) return { ok: true as const, value: {} as Record<string, string> };
    try {
      const parsed = JSON.parse(raw) as unknown;
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        return {
          ok: true as const,
          value: Object.fromEntries(Object.entries(parsed).map(([k, v]) => [k, String(v)])),
        };
      }
      return { ok: false as const };
    } catch {
      return { ok: false as const };
    }
  })();

  const keyPoolPayload = buildKeyPoolPayload(keyRows);

  const save = useChange(
    () =>
      call(`/ai-gateway/gateways/${encodeURIComponent(gwId)}/provider-keys`, {
        method: "PUT",
        json: {
          provider: resolvedProvider,
          alias: alias.trim() || "default",
          display_name: displayName.trim() || null,
          api_protocol: apiProtocol,
          models,
          base_url: baseUrl.trim() || null,
          api_keys: keyPoolPayload,
          extra_headers: parsedHeaders.ok ? parsedHeaders.value : {},
          enabled,
        },
      }),
    { done: t("ai.keySaved"), invalidate: [["ai-keys", gwId]] },
  );

  const discoverModels = async () => {
    setDiscovering(true);
    try {
      const res = await call<{ models: string[] }>(
        `/ai-gateway/gateways/${encodeURIComponent(gwId)}/provider-keys/discover-models`,
        {
          method: "POST",
          json: {
            provider: resolvedProvider,
            alias: alias.trim() || "default",
            base_url: baseUrl.trim() || null,
            api_protocol: apiProtocol,
            secret: firstEnteredSecret(keyRows),
            extra_headers: parsedHeaders.ok ? parsedHeaders.value : {},
          },
        },
      );
      const merged = [...new Set([...models, ...(res.models ?? [])])];
      setModels(merged);
      notifyDone(t("ai.modelsFetched", { count: res.models?.length ?? 0 }));
    } catch (e) {
      notifyFailed(e, t);
    } finally {
      setDiscovering(false);
    }
  };

  const missingCustomFields = mode === "custom" && (!normalizedSlug || !baseUrl.trim());
  const missingBuiltinSecret =
    mode === "builtin" && !keyPoolPayload.some((k) => k.enabled);
  const selectedBuiltin = BUILTIN_PROVIDERS.find((p) => p.id === builtinProvider);
  const canDiscover = mode === "custom" ? Boolean(baseUrl.trim()) : true;

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={initial ? t("ai.editKey") : t("ai.addKey")}
      submitLabel={t("common.save")}
      disabled={missingCustomFields || missingBuiltinSecret || !parsedHeaders.ok}
      onSubmit={async () => {
        await save.mutateAsync();
      }}
    >
      <div className="flex flex-col gap-4">
        {!initial && (
          <div className="inline-grid w-fit grid-cols-2 gap-1 rounded-lg border border-kumo-line bg-kumo-canvas p-1">
            <button
              type="button"
              onClick={() => {
                setMode("builtin");
                setApiProtocol(defaultProtocolForProvider(builtinProvider));
              }}
              className={`rounded-md px-3.5 py-1.5 text-xs font-medium transition-colors ${
                mode === "builtin"
                  ? "bg-kumo-base text-kumo-default shadow-xs ring-1 ring-kumo-line"
                  : "text-kumo-subtle hover:text-kumo-default"
              }`}
            >
              {t("ai.providerModeBuiltin")}
            </button>
            <button
              type="button"
              onClick={() => setMode("custom")}
              className={`rounded-md px-3.5 py-1.5 text-xs font-medium transition-colors ${
                mode === "custom"
                  ? "bg-kumo-base text-kumo-default shadow-xs ring-1 ring-kumo-line"
                  : "text-kumo-subtle hover:text-kumo-default"
              }`}
            >
              {t("ai.providerModeCustom")}
            </button>
          </div>
        )}

        {mode === "builtin" ? (
          <div className="grid grid-cols-1 items-start gap-3 sm:grid-cols-2">
            <Select
              label={t("ai.provider")}
              className="w-full"
              disabled={Boolean(initial)}
              value={builtinProvider}
              onValueChange={(v) => {
                if (!v) return;
                const next = String(v);
                setBuiltinProvider(next);
                setApiProtocol(defaultProtocolForProvider(next));
              }}
              items={Object.fromEntries(BUILTIN_PROVIDERS.map((p) => [p.id, `${p.label} (${p.id})`]))}
            >
              {BUILTIN_PROVIDERS.map((p) => (
                <Select.Option key={p.id} value={p.id}>
                  {`${p.label} (${p.id})`}
                </Select.Option>
              ))}
            </Select>
            <Input
              label={t("ai.displayName")}
              placeholder={selectedBuiltin?.label ?? "OpenAI"}
              value={displayName}
              onChange={(e) => setDisplayName(e.target.value)}
            />
          </div>
        ) : (
          <div className="flex flex-col gap-1.5">
            <div className="grid grid-cols-1 items-start gap-3 sm:grid-cols-2">
              <Input
                label={t("ai.providerId")}
                placeholder="acme-gateway"
                value={customSlug}
                disabled={Boolean(initial)}
                onChange={(e) => setCustomSlug(e.target.value)}
                required
              />
              <Input
                label={t("ai.displayName")}
                placeholder={t("ai.displayName")}
                value={displayName}
                onChange={(e) => setDisplayName(e.target.value)}
              />
            </div>
            <div className="flex items-center gap-1.5 text-xs text-kumo-subtle">
              <span>{t("ai.compatModelPrefix")}</span>
              <code className="rounded bg-kumo-canvas px-1.5 py-0.5 font-mono text-[11px] text-kumo-default">
                {normalizedSlug ? `custom/${normalizedSlug}/<model>` : "custom/<id>/<model>"}
              </code>
            </div>
          </div>
        )}

        <div className="grid grid-cols-1 items-start gap-3 sm:grid-cols-2">
          <Select
            label={t("ai.apiProtocol")}
            className="w-full"
            value={apiProtocol}
            onValueChange={(v) => v && setApiProtocol(String(v) as AiApiProtocol)}
            items={Object.fromEntries(API_PROTOCOLS.map((p) => [p.id, p.label]))}
          >
            {API_PROTOCOLS.map((p) => (
              <Select.Option key={p.id} value={p.id}>
                {p.label}
              </Select.Option>
            ))}
          </Select>
          <Input
            label={mode === "custom" ? t("ai.apiBaseUrl") : t("ai.baseUrlOptional")}
            placeholder={
              mode === "custom"
                ? "https://gateway.example/v1"
                : selectedBuiltin?.defaultUrl ?? "https://api.example.com/v1"
            }
            value={baseUrl}
            onChange={(e) => setBaseUrl(e.target.value)}
            required={mode === "custom"}
          />
        </div>

        <AiKeyPoolEditor rows={keyRows} onChange={setKeyRows} optional={mode === "custom"} />

        <AiModelListEditor
          models={models}
          onChange={setModels}
          onDiscover={discoverModels}
          discovering={discovering}
          canDiscover={canDiscover}
        />

        <details className="rounded-lg border border-kumo-hairline bg-kumo-canvas px-3.5 py-2.5 text-xs">
          <summary className="cursor-pointer font-medium text-kumo-subtle select-none">
            {t("ai.advancedOptions")}
          </summary>
          <div className="mt-3 flex flex-col gap-3">
            <Input
              label={t("ai.alias")}
              value={alias}
              disabled={Boolean(initial)}
              onChange={(e) => setAlias(e.target.value)}
            />
            <InputArea
              label={t("ai.extraHeaders")}
              placeholder='{"x-api-key": "..."}'
              value={headersText}
              onValueChange={setHeadersText}
              rows={2}
              spellCheck={false}
            />
            <Switch label={t("edge.enabled")} checked={enabled} onCheckedChange={setEnabled} />
          </div>
        </details>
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

function GatewayDialog({
  initial,
  aiGatewayHost,
  onClose,
}: {
  initial?: AiGateway;
  aiGatewayHost?: string | null;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const { account, call } = useAccountApi();
  const accessApps = useAccountQuery<AccessApp[]>(["access-apps"], "/access/apps");
  const accessPolicies = useAccountQuery<AccessPolicy[]>(["access-policies"], "/access/policies");
  const [id, setId] = useState(initial?.id ?? "default");
  const [authReq, setAuthReq] = useState(initial?.auth_required ?? true);
  const [byokOnly, setByokOnly] = useState(initial?.byok_only ?? false);
  const [collectLogs, setCollectLogs] = useState(initial?.collect_logs ?? true);
  const [cacheEnabled, setCacheEnabled] = useState(initial?.cache_enabled ?? false);
  const [cacheTtl, setCacheTtl] = useState(String(initial?.cache_ttl_secs ?? 300));
  const [rpm, setRpm] = useState(String(initial?.rate_limit_rpm ?? 0));
  const [tpm, setTpm] = useState(String(initial?.rate_limit_tpm ?? 0));
  const [accessMode, setAccessMode] = useState<"disabled" | "optional" | "required">(
    initial?.access_mode ?? "disabled",
  );
  const [accessAppId, setAccessAppId] = useState(initial?.access_app_id ?? "");
  const apps = accessApps.data ?? [];
  const boundApp = apps.find((a) => a.id === (accessAppId || initial?.access_app_id));
  const [selectedPolicyIds, setSelectedPolicyIds] = useState<string[] | null>(null);
  const effectivePolicyIds =
    selectedPolicyIds ?? (boundApp ? boundApp.policies.map((p) => p.id) : []);

  const togglePolicy = (pid: string) => {
    const base = effectivePolicyIds;
    setSelectedPolicyIds(base.includes(pid) ? base.filter((x) => x !== pid) : [...base, pid]);
  };

  const save = useChange(
    () => {
      const isManagedTarget = !accessAppId.trim() || boundApp?.type === "ai_gateway";
      const body = {
        id: id.trim(),
        auth_required: authReq,
        byok_only: byokOnly,
        collect_logs: collectLogs,
        cache_enabled: cacheEnabled,
        cache_ttl_secs: Number(cacheTtl) || 300,
        rate_limit_rpm: Number(rpm) || 0,
        rate_limit_tpm: Number(tpm) || 0,
        access_mode: accessMode,
        access_app_id: accessMode === "disabled" ? null : accessAppId.trim() || null,
        access_policy_ids:
          accessMode !== "disabled" && isManagedTarget && selectedPolicyIds !== null
            ? selectedPolicyIds
            : undefined,
        guardrails_json: initial?.guardrails_json ?? {},
      };
      return initial
        ? call(`/ai-gateway/gateways/${encodeURIComponent(initial.id)}`, { method: "PUT", json: body })
        : call("/ai-gateway/gateways", { method: "POST", json: body });
    },
    { done: t("ai.gatewaySaved"), invalidate: [["ai-gateways"], ["access-apps"]] },
  );

  const accessModeItems = {
    disabled: t("ai.accessModes.disabled"),
    optional: t("ai.accessModes.optional"),
    required: t("ai.accessModes.required"),
  };
  const appItems: Record<string, string> = {
    "": t("ai.accessAutoManaged"),
    ...Object.fromEntries(apps.map((a) => [a.id, `${a.name} (${a.domain})`])),
  };
  const resolvedGwPath = aiGatewayHost?.trim()
    ? `${aiGatewayHost.trim()}/v1/${account}/${id.trim() || "default"}`
    : `<ai-gateway-host>/v1/${account}/${id.trim() || "default"}`;
  const reusablePolicies = accessPolicies.data ?? [];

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
        <div className="flex flex-col gap-3 rounded-lg border border-kumo-hairline bg-kumo-canvas p-3.5">
          <div className="grid grid-cols-1 items-start gap-3 sm:grid-cols-2">
            <Select
              label={t("ai.accessModeLabel")}
              className="w-full"
              value={accessMode}
              onValueChange={(v) => v && setAccessMode(String(v) as "disabled" | "optional" | "required")}
              items={accessModeItems}
            >
              <Select.Option value="disabled">{t("ai.accessModes.disabled")}</Select.Option>
              <Select.Option value="optional">{t("ai.accessModes.optional")}</Select.Option>
              <Select.Option value="required">{t("ai.accessModes.required")}</Select.Option>
            </Select>
            {accessMode !== "disabled" && (
              <Select
                label={t("ai.accessAppLabel")}
                className="w-full"
                value={accessAppId}
                onValueChange={(v) => setAccessAppId(String(v ?? ""))}
                items={appItems}
              >
                <Select.Option value="">{t("ai.accessAutoManaged")}</Select.Option>
                {apps.map((a) => (
                  <Select.Option key={a.id} value={a.id}>
                    {`${a.name} (${a.domain})`}
                  </Select.Option>
                ))}
              </Select>
            )}
          </div>
          {accessMode !== "disabled" && (
            <div className="flex flex-col gap-2 border-t border-kumo-hairline pt-2.5 text-xs">
              <div className="flex flex-wrap items-center gap-1.5 text-kumo-subtle">
                <span>{t("ai.accessProtectedPath")}</span>
                <Mono className="text-[11px] text-kumo-default">{resolvedGwPath}</Mono>
              </div>
              {(!accessAppId || boundApp?.type === "ai_gateway") && reusablePolicies.length > 0 && (
                <div className="flex flex-col gap-1.5 pt-1">
                  <span className="font-medium text-kumo-default">{t("ai.accessAttachPolicies")}</span>
                  <div className="flex flex-wrap gap-1.5">
                    {reusablePolicies.map((p) => {
                      const active = effectivePolicyIds.includes(p.id);
                      return (
                        <button
                          key={p.id}
                          type="button"
                          onClick={() => togglePolicy(p.id)}
                          className={
                            active
                              ? "rounded-full border border-kumo-brand bg-kumo-brand/10 px-2.5 py-1 text-xs font-medium text-kumo-brand"
                              : "rounded-full border border-kumo-line bg-kumo-base px-2.5 py-1 text-xs text-kumo-subtle hover:border-kumo-brand"
                          }
                        >
                          {p.name}
                        </button>
                      );
                    })}
                  </div>
                </div>
              )}
            </div>
          )}
        </div>
        <div className="grid grid-cols-1 items-start gap-3 sm:grid-cols-3">
          <Input label={t("ai.cacheTtl")} type="number" min={0} value={cacheTtl} onChange={(e) => setCacheTtl(e.target.value)} />
          <Input label={t("ai.rpmLimit")} type="number" min={0} value={rpm} onChange={(e) => setRpm(e.target.value)} />
          <Input label={t("ai.tpmLimit")} type="number" min={0} value={tpm} onChange={(e) => setTpm(e.target.value)} />
        </div>
      </div>
    </FormDialog>
  );
}
