import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { Input } from "@cloudflare/kumo/components/input";
import { Select } from "@cloudflare/kumo/components/select";
import { Switch } from "@cloudflare/kumo/components/switch";
import { Table } from "@cloudflare/kumo/components/table";
import { PlusIcon, TrashIcon } from "@phosphor-icons/react";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { ConfirmDelete, FormDialog } from "../../components/dialogs";
import { Async, EmptyState, Mono, Section } from "../../components/ui";
import { api } from "../../lib/api";
import { useChange } from "../../lib/hooks";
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

  const [addingProv, setAddingProv] = useState(false);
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
          <Button size="sm" icon={PlusIcon} onClick={() => setAddingProv(true)}>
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
                        <Mono className="text-xs font-medium">{p.provider}</Mono>
                        <span className="text-xs text-kumo-subtle">{p.display_name}</span>
                      </div>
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
                    <Table.Cell className="w-px text-right">
                      <Button size="sm" variant="ghost" shape="square" aria-label={t("common.delete")} onClick={() => setDeletingProv(p)}>
                        <TrashIcon size={16} />
                      </Button>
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

      {addingProv && <PlatformProviderDialog onClose={() => setAddingProv(false)} />}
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

function PlatformProviderDialog({ onClose }: { onClose: () => void }) {
  const { t } = useTranslation();
  const [provider, setProvider] = useState("openai");
  const [displayName, setDisplayName] = useState("OpenAI Wholesale");
  const [baseUrl, setBaseUrl] = useState("https://api.openai.com/v1");
  const [secret, setSecret] = useState("");
  const [allowPrivate, setAllowPrivate] = useState(false);
  const [defaultAllowed, setDefaultAllowed] = useState(true);

  const save = useChange(
    () =>
      api("/client/v4/admin/ai-gateway/providers", {
        method: "POST",
        json: {
          provider: provider.trim(),
          display_name: displayName.trim(),
          base_url: baseUrl.trim(),
          secret: secret.trim() ? secret.trim() : "",
          allow_private_network: allowPrivate,
          default_allowed: defaultAllowed,
          enabled: true,
        },
      }),
    { done: t("ai.admin.providerSaved"), invalidate: [["admin", "ai-providers"]] },
  );

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={t("ai.admin.addProvider")}
      submitLabel={t("common.save")}
      disabled={!provider.trim() || !baseUrl.trim()}
      onSubmit={async () => {
        await save.mutateAsync();
      }}
    >
      <div className="flex flex-col gap-3">
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
          <Input label={t("ai.provider")} value={provider} onChange={(e) => setProvider(e.target.value)} required />
          <Input label={t("common.name")} value={displayName} onChange={(e) => setDisplayName(e.target.value)} required />
        </div>
        <Input label={t("ai.baseUrl")} value={baseUrl} onChange={(e) => setBaseUrl(e.target.value)} required />
        <Input label={t("ai.apiKeySecret")} type="password" value={secret} onChange={(e) => setSecret(e.target.value)} />
        <div className="flex flex-col gap-2.5 rounded-lg border border-kumo-hairline bg-kumo-canvas p-3">
          <Switch label={t("ai.admin.allowPrivateNet")} checked={allowPrivate} onCheckedChange={setAllowPrivate} />
          <Switch label={t("ai.admin.defaultAllowed")} checked={defaultAllowed} onCheckedChange={setDefaultAllowed} />
        </div>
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
