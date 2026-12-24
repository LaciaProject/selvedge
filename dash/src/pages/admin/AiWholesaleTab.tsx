import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { Input, InputArea } from "@cloudflare/kumo/components/input";
import { Select } from "@cloudflare/kumo/components/select";
import { Switch } from "@cloudflare/kumo/components/switch";
import { Table } from "@cloudflare/kumo/components/table";
import { PencilSimpleIcon, PlusIcon, TrashIcon } from "@phosphor-icons/react";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import {
  AiKeyPoolEditor,
  buildKeyPoolPayload,
  firstEnteredSecret,
  initKeyPoolDraft,
  type KeyPoolDraftRow,
} from "../../components/AiKeyPoolEditor";
import {
  API_PROTOCOLS,
  AiModelListEditor,
  type AiApiProtocol,
  defaultProtocolForProvider,
  protocolShortLabel,
} from "../../components/AiModelListEditor";
import { ConfirmDelete, FormDialog } from "../../components/dialogs";
import { Async, EmptyState, Mono, Section } from "../../components/ui";
import { api } from "../../lib/api";
import { useChange } from "../../lib/hooks";
import { notifyDone, notifyFailed } from "../../lib/toast";
import type { Account, AiAccountCredits, AiModelPrice, AiPlatformProvider } from "../../lib/types";

function fmtUsd(micros: number): string {
  return `$${(micros / 1_000_000).toFixed(4)}`;
}

export function AiWholesaleTab() {
  const { t } = useTranslation();

  const providers = useQuery({
    queryKey: ["admin", "ai-providers"],
    queryFn: () => api<AiPlatformProvider[]>("/client/v4/admin/ai-gateway/providers"),
  });
  const prices = useQuery({
    queryKey: ["admin", "ai-prices"],
    queryFn: () => api<AiModelPrice[]>("/client/v4/admin/ai-gateway/prices"),
  });
  const accounts = useQuery({
    queryKey: ["admin", "accounts"],
    queryFn: () => api<Account[]>("/client/v4/accounts"),
  });
  const credits = useQuery({
    queryKey: ["admin", "ai-credits"],
    queryFn: () => api<AiAccountCredits[]>("/client/v4/admin/ai-gateway/credits"),
  });

  const [editingProv, setEditingProv] = useState<AiPlatformProvider | "new">();
  const [deletingProv, setDeletingProv] = useState<AiPlatformProvider>();
  const [addingPrice, setAddingPrice] = useState(false);
  const [topupAcct, setTopupAcct] = useState<Account>();

  const removeProv = useChange(
    (prov: string) => api(`/client/v4/admin/ai-gateway/providers/${encodeURIComponent(prov)}`, { method: "DELETE" }),
    {
      done: t("ai.admin.providerDeleted"),
      invalidate: [["admin", "ai-providers"]],
      silentError: true,
    },
  );

  const creditByAcct = new Map((credits.data ?? []).map((c) => [c.account_id, c]));

  return (
    <div className="flex flex-col gap-6">
      <Section
        title={t("ai.admin.providersTitle")}
        description={t("ai.admin.providersHelp")}
        actions={
          <Button size="sm" icon={PlusIcon} onClick={() => setEditingProv("new")}>
            {t("ai.admin.addProvider")}
          </Button>
        }
        flush
      >
        <Async
          query={providers}
          empty={(list) => list.length === 0}
          emptyState={<EmptyState title={t("ai.admin.noProviders")} description={t("ai.admin.providersHelp")} />}
        >
          {(list) => (
            <Table>
              <Table.Header>
                <Table.Row>
                  <Table.Head>{t("ai.provider")}</Table.Head>
                  <Table.Head>{t("ai.apiProtocol")}</Table.Head>
                  <Table.Head>{t("ai.modelsSection")}</Table.Head>
                  <Table.Head>{t("ai.baseUrl")}</Table.Head>
                  <Table.Head>{t("ai.admin.network")}</Table.Head>
                  <Table.Head>{t("common.status")}</Table.Head>
                  <Table.Head />
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {list.map((p) => (
                  <Table.Row key={p.id}>
                    <Table.Cell>
                      <div className="flex flex-col">
                        <div className="flex items-center gap-1.5">
                          <Mono className="text-xs font-medium">{p.provider}</Mono>
                          {p.provider.startsWith("custom/") && <Badge variant="info">{t("ai.customBadge")}</Badge>}
                          {(p.key_count ?? 0) > 1 && (
                            <Badge variant="success" className="tabular-nums">
                              {t("ai.keyPoolCount", { count: p.key_count })}
                            </Badge>
                          )}
                        </div>
                        <span className="text-xs text-kumo-subtle">{p.display_name}</span>
                      </div>
                    </Table.Cell>
                    <Table.Cell className="whitespace-nowrap">
                      <Badge variant="neutral">{protocolShortLabel(p.api_protocol)}</Badge>
                    </Table.Cell>
                    <Table.Cell className="whitespace-nowrap">
                      {p.models && p.models.length > 0 ? (
                        <div className="flex items-center gap-1">
                          <Mono className="max-w-36 truncate text-xs">{p.models[0]}</Mono>
                          {p.models.length > 1 && (
                            <Badge variant="neutral" className="tabular-nums">{`+${p.models.length - 1}`}</Badge>
                          )}
                        </div>
                      ) : (
                        <span className="text-xs text-kumo-subtle">{"—"}</span>
                      )}
                    </Table.Cell>
                    <Table.Cell>
                      <Mono className="text-xs">{p.base_url}</Mono>
                    </Table.Cell>
                    <Table.Cell>
                      <Badge variant={p.allow_private_network ? "warning" : "neutral"}>
                        {p.allow_private_network ? t("ai.admin.privateNet") : t("ai.admin.publicNet")}
                      </Badge>
                    </Table.Cell>
                    <Table.Cell>
                      <Badge variant={p.enabled ? "success" : "neutral"} appearance="dot">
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
                          onClick={() => setEditingProv(p)}
                        >
                          <PencilSimpleIcon size={16} />
                        </Button>
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          aria-label={t("common.delete")}
                          onClick={() => setDeletingProv(p)}
                        >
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
      </Section>

      <Section title={t("ai.admin.creditsTitle")} description={t("ai.admin.creditsHelp")} flush>
        <Async query={accounts}>
          {(list) => (
            <Table>
              <Table.Header>
                <Table.Row>
                  <Table.Head>{t("common.name")}</Table.Head>
                  <Table.Head>{t("ai.admin.billingMode")}</Table.Head>
                  <Table.Head>{t("ai.admin.balance")}</Table.Head>
                  <Table.Head>{t("ai.admin.monthSpent")}</Table.Head>
                  <Table.Head />
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {list.map((a) => {
                  const c = creditByAcct.get(a.id);
                  const mode = c?.billing_mode ?? "unlimited";
                  return (
                    <Table.Row key={a.id}>
                      <Table.Cell>{a.name}</Table.Cell>
                      <Table.Cell>
                        <Badge variant="info">{t(`ai.billingModes.${mode}`)}</Badge>
                      </Table.Cell>
                      <Table.Cell className="font-mono text-xs">{fmtUsd(c?.balance_micros ?? 0)}</Table.Cell>
                      <Table.Cell className="font-mono text-xs">{fmtUsd(c?.month_spent_micros ?? 0)}</Table.Cell>
                      <Table.Cell className="w-px text-right">
                        <Button size="sm" variant="secondary" onClick={() => setTopupAcct(a)}>
                          {t("ai.admin.manageCredits")}
                        </Button>
                      </Table.Cell>
                    </Table.Row>
                  );
                })}
              </Table.Body>
            </Table>
          )}
        </Async>
      </Section>

      <Section
        title={t("ai.admin.pricesTitle")}
        description={t("ai.admin.pricesHelp")}
        actions={
          <Button size="sm" icon={PlusIcon} onClick={() => setAddingPrice(true)}>
            {t("ai.admin.addPrice")}
          </Button>
        }
        flush
      >
        <Async query={prices}>
          {(list) => (
            <Table>
              <Table.Header>
                <Table.Row>
                  <Table.Head>{t("ai.provider")}</Table.Head>
                  <Table.Head>{t("ai.model")}</Table.Head>
                  <Table.Head>{t("ai.admin.input1m")}</Table.Head>
                  <Table.Head>{t("ai.admin.output1m")}</Table.Head>
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {list.map((p) => (
                  <Table.Row key={p.id}>
                    <Table.Cell>
                      <Mono className="text-xs">{p.provider}</Mono>
                    </Table.Cell>
                    <Table.Cell>
                      <Mono className="text-xs">{p.model}</Mono>
                    </Table.Cell>
                    <Table.Cell className="font-mono text-xs">{fmtUsd(p.input_per_1m_micros)}</Table.Cell>
                    <Table.Cell className="font-mono text-xs">{fmtUsd(p.output_per_1m_micros)}</Table.Cell>
                  </Table.Row>
                ))}
              </Table.Body>
            </Table>
          )}
        </Async>
      </Section>

      {editingProv && (
        <PlatformProviderDialog
          initial={editingProv === "new" ? undefined : editingProv}
          onClose={() => setEditingProv(undefined)}
        />
      )}
      {addingPrice && <PriceDialog onClose={() => setAddingPrice(false)} />}
      {topupAcct && (
        <CreditsDialog
          account={topupAcct}
          current={creditByAcct.get(topupAcct.id)}
          onClose={() => setTopupAcct(undefined)}
        />
      )}
      <ConfirmDelete
        open={deletingProv !== undefined}
        onOpenChange={(o) => !o && setDeletingProv(undefined)}
        kind={t("ai.provider")}
        name={deletingProv?.provider ?? ""}
        onConfirm={async () => {
          await removeProv.mutateAsync(deletingProv!.provider);
        }}
      />
    </div>
  );
}

const ADMIN_BUILTIN_PROVIDERS: readonly { id: string; label: string; defaultUrl: string }[] = [
  { id: "openai", label: "OpenAI", defaultUrl: "https://api.openai.com/v1" },
  { id: "anthropic", label: "Anthropic", defaultUrl: "https://api.anthropic.com" },
  { id: "google-ai-studio", label: "Google AI Studio", defaultUrl: "https://generativelanguage.googleapis.com" },
  { id: "deepseek", label: "DeepSeek", defaultUrl: "https://api.deepseek.com/v1" },
  { id: "groq", label: "Groq", defaultUrl: "https://api.groq.com/openai/v1" },
  { id: "mistral", label: "Mistral", defaultUrl: "https://api.mistral.ai/v1" },
  { id: "openrouter", label: "OpenRouter", defaultUrl: "https://openrouter.ai/api/v1" },
  { id: "xai", label: "xAI (Grok)", defaultUrl: "https://api.x.ai/v1" },
  { id: "together", label: "Together AI", defaultUrl: "https://api.together.xyz/v1" },
  { id: "fireworks", label: "Fireworks AI", defaultUrl: "https://api.fireworks.ai/inference/v1" },
];

function PlatformProviderDialog({
  initial,
  onClose,
}: {
  initial?: AiPlatformProvider;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const initialIsCustom = Boolean(initial?.provider.startsWith("custom/"));
  const [mode, setMode] = useState<"builtin" | "custom">(initialIsCustom ? "custom" : "builtin");
  const [builtinProvider, setBuiltinProvider] = useState(
    !initialIsCustom && initial ? initial.provider : "openai",
  );
  const [customSlug, setCustomSlug] = useState(
    initialIsCustom && initial ? initial.provider.replace(/^custom\//, "") : "",
  );
  const [displayName, setDisplayName] = useState(initial?.display_name ?? "OpenAI Wholesale");
  const [apiProtocol, setApiProtocol] = useState<AiApiProtocol>(
    (initial?.api_protocol as AiApiProtocol) ?? defaultProtocolForProvider(initial?.provider ?? "openai"),
  );
  const [models, setModels] = useState<string[]>(initial?.models ?? []);
  const [discovering, setDiscovering] = useState(false);
  const [baseUrl, setBaseUrl] = useState(initial?.base_url ?? "https://api.openai.com/v1");
  const [keyRows, setKeyRows] = useState<KeyPoolDraftRow[]>(() => initKeyPoolDraft(initial?.api_keys));
  const [headersText, setHeadersText] = useState(
    initial && Object.keys(initial.extra_headers ?? {}).length > 0
      ? JSON.stringify(initial.extra_headers, null, 2)
      : "",
  );
  const [allowPrivate, setAllowPrivate] = useState(initial?.allow_private_network ?? false);
  const [defaultAllowed, setDefaultAllowed] = useState(initial?.default_allowed ?? true);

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
      api("/client/v4/admin/ai-gateway/providers", {
        method: "POST",
        json: {
          provider: resolvedProvider,
          display_name: displayName.trim(),
          api_protocol: apiProtocol,
          models,
          base_url: baseUrl.trim(),
          api_keys: keyPoolPayload,
          extra_headers: parsedHeaders.ok ? parsedHeaders.value : {},
          allow_private_network: allowPrivate,
          default_allowed: defaultAllowed,
          enabled: true,
        },
      }),
    { done: t("ai.admin.providerSaved"), invalidate: [["admin", "ai-providers"]] },
  );

  const discoverModels = async () => {
    setDiscovering(true);
    try {
      const res = await api<{ models: string[] }>("/client/v4/admin/ai-gateway/providers/discover-models", {
        method: "POST",
        json: {
          provider: resolvedProvider,
          base_url: baseUrl.trim(),
          api_protocol: apiProtocol,
          secret: firstEnteredSecret(keyRows),
          extra_headers: parsedHeaders.ok ? parsedHeaders.value : {},
          allow_private_network: allowPrivate,
        },
      });
      const merged = [...new Set([...models, ...(res.models ?? [])])];
      setModels(merged);
      notifyDone(t("ai.modelsFetched", { count: res.models?.length ?? 0 }));
    } catch (e) {
      notifyFailed(e, t);
    } finally {
      setDiscovering(false);
    }
  };

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={initial ? t("ai.admin.editProvider") : t("ai.admin.addProvider")}
      submitLabel={t("common.save")}
      disabled={
        (mode === "custom" && !normalizedSlug) || !displayName.trim() || !baseUrl.trim() || !parsedHeaders.ok
      }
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
              onClick={() => {
                setMode("custom");
                setAllowPrivate(true);
                if (baseUrl === "https://api.openai.com/v1") setBaseUrl("");
                if (displayName === "OpenAI Wholesale") setDisplayName("");
              }}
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

        <div className="flex flex-col gap-1.5">
          <div className="grid grid-cols-1 items-start gap-3 sm:grid-cols-2">
            {mode === "builtin" ? (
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
                  const found = ADMIN_BUILTIN_PROVIDERS.find((b) => b.id === next);
                  if (found && !initial) {
                    setBaseUrl(found.defaultUrl);
                    setDisplayName(`${found.label} Wholesale`);
                  }
                }}
                items={Object.fromEntries(ADMIN_BUILTIN_PROVIDERS.map((p) => [p.id, `${p.label} (${p.id})`]))}
              >
                {ADMIN_BUILTIN_PROVIDERS.map((p) => (
                  <Select.Option key={p.id} value={p.id}>
                    {`${p.label} (${p.id})`}
                  </Select.Option>
                ))}
              </Select>
            ) : (
              <Input
                label={t("ai.providerId")}
                placeholder="acme-gateway"
                value={customSlug}
                disabled={Boolean(initial)}
                onChange={(e) => setCustomSlug(e.target.value)}
                required
              />
            )}
            <Input
              label={t("ai.displayName")}
              placeholder={t("ai.displayName")}
              value={displayName}
              onChange={(e) => setDisplayName(e.target.value)}
              required
            />
          </div>
          {mode === "custom" && (
            <div className="flex items-center gap-1.5 text-xs text-kumo-subtle">
              <span>{t("ai.compatModelPrefix")}</span>
              <code className="rounded bg-kumo-canvas px-1.5 py-0.5 font-mono text-[11px] text-kumo-default">
                {normalizedSlug ? `custom/${normalizedSlug}/<model>` : "custom/<id>/<model>"}
              </code>
            </div>
          )}
        </div>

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
            label={t("ai.apiBaseUrl")}
            placeholder={mode === "custom" ? "https://gateway.example/v1" : "https://api.openai.com/v1"}
            value={baseUrl}
            onChange={(e) => setBaseUrl(e.target.value)}
            required
          />
        </div>

        <AiKeyPoolEditor rows={keyRows} onChange={setKeyRows} optional />

        <AiModelListEditor
          models={models}
          onChange={setModels}
          onDiscover={discoverModels}
          discovering={discovering}
          canDiscover={Boolean(baseUrl.trim())}
        />

        <div className="flex flex-col gap-2.5 rounded-lg border border-kumo-hairline bg-kumo-canvas p-3">
          <Switch label={t("ai.admin.allowPrivateNet")} checked={allowPrivate} onCheckedChange={setAllowPrivate} />
          <Switch label={t("ai.admin.defaultAllowed")} checked={defaultAllowed} onCheckedChange={setDefaultAllowed} />
        </div>

        <details className="rounded-lg border border-kumo-hairline bg-kumo-canvas px-3.5 py-2.5 text-xs">
          <summary className="cursor-pointer font-medium text-kumo-subtle select-none">
            {t("ai.advancedOptions")}
          </summary>
          <div className="mt-3">
            <InputArea
              label={t("ai.extraHeaders")}
              placeholder='{"x-api-key": "..."}'
              value={headersText}
              onValueChange={setHeadersText}
              rows={2}
              spellCheck={false}
            />
          </div>
        </details>
      </div>
    </FormDialog>
  );
}

function PriceDialog({ onClose }: { onClose: () => void }) {
  const { t } = useTranslation();
  const [provider, setProvider] = useState("openai");
  const [model, setModel] = useState("");
  const [inUsd, setInUsd] = useState("0.50");
  const [outUsd, setOutUsd] = useState("1.50");

  const save = useChange(
    () =>
      api("/client/v4/admin/ai-gateway/prices", {
        method: "POST",
        json: {
          account_id: null,
          provider: provider.trim(),
          model: model.trim(),
          input_per_1m_micros: Math.round((Number(inUsd) || 0) * 1_000_000),
          output_per_1m_micros: Math.round((Number(outUsd) || 0) * 1_000_000),
          cache_read_per_1m_micros: 0,
          cache_write_per_1m_micros: 0,
        },
      }),
    { done: t("ai.admin.priceSaved"), invalidate: [["admin", "ai-prices"]] },
  );

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={t("ai.admin.addPrice")}
      submitLabel={t("common.save")}
      disabled={!provider.trim() || !model.trim()}
      onSubmit={async () => {
        await save.mutateAsync();
      }}
    >
      <div className="flex flex-col gap-3">
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
          <Input label={t("ai.provider")} value={provider} onChange={(e) => setProvider(e.target.value)} required />
          <Input label={t("ai.model")} value={model} onChange={(e) => setModel(e.target.value)} required />
        </div>
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
          <Input label={t("ai.admin.input1m")} type="number" step="0.01" value={inUsd} onChange={(e) => setInUsd(e.target.value)} />
          <Input label={t("ai.admin.output1m")} type="number" step="0.01" value={outUsd} onChange={(e) => setOutUsd(e.target.value)} />
        </div>
      </div>
    </FormDialog>
  );
}

function CreditsDialog({
  account,
  current,
  onClose,
}: {
  account: Account;
  current?: AiAccountCredits;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const [mode, setMode] = useState<"unlimited" | "prepaid" | "monthly_budget">(current?.billing_mode ?? "prepaid");
  const [limitUsd, setLimitUsd] = useState(String((current?.monthly_limit_micros ?? 0) / 1_000_000));
  const [topupUsd, setTopupUsd] = useState("0");
  const [note, setNote] = useState("");

  const save = useChange(
    async () => {
      await api(`/client/v4/admin/ai-gateway/accounts/${account.id}/credits`, {
        method: "PUT",
        json: { billing_mode: mode, monthly_limit_micros: Math.round((Number(limitUsd) || 0) * 1_000_000) },
      });
      const delta = Math.round((Number(topupUsd) || 0) * 1_000_000);
      if (delta !== 0) {
        await api(`/client/v4/admin/ai-gateway/accounts/${account.id}/credits`, {
          method: "POST",
          json: { entry_type: delta > 0 ? "topup" : "adjustment", delta_micros: delta, note: note.trim() || null },
        });
      }
    },
    { done: t("ai.admin.creditsSaved"), invalidate: [["admin", "ai-credits"]] },
  );

  const modeItems = {
    unlimited: t("ai.billingModes.unlimited"),
    prepaid: t("ai.billingModes.prepaid"),
    monthly_budget: t("ai.billingModes.monthly_budget"),
  };

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={`${t("ai.admin.manageCredits")} — ${account.name}`}
      submitLabel={t("common.save")}
      onSubmit={async () => {
        await save.mutateAsync();
      }}
    >
      <div className="flex flex-col gap-3">
        <Select
          label={t("ai.admin.billingMode")}
          className="w-full"
          value={mode}
          onValueChange={(v) => v && setMode(String(v) as "unlimited" | "prepaid" | "monthly_budget")}
          items={modeItems}
        >
          {(["unlimited", "prepaid", "monthly_budget"] as const).map((m) => (
            <Select.Option key={m} value={m}>
              {modeItems[m]}
            </Select.Option>
          ))}
        </Select>
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
          <Input label={t("ai.admin.monthlyLimitUsd")} type="number" step="0.01" value={limitUsd} onChange={(e) => setLimitUsd(e.target.value)} />
          <Input label={t("ai.admin.topupDeltaUsd")} type="number" step="0.01" value={topupUsd} onChange={(e) => setTopupUsd(e.target.value)} />
        </div>
        <Input label={t("ai.admin.note")} value={note} onChange={(e) => setNote(e.target.value)} />
      </div>
    </FormDialog>
  );
}
