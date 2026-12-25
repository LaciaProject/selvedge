import { Badge } from "@cloudflare/kumo/components/badge";
import { Banner } from "@cloudflare/kumo/components/banner";
import { Table } from "@cloudflare/kumo/components/table";
import {
  ChartBarIcon,
  KeyIcon,
  PackageIcon,
  ShieldCheckIcon,
} from "@phosphor-icons/react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { protocolShortLabel } from "./AiModelListEditor";
import { Async, CopyChip, EmptyState, KpiCard, Mono, Section, Time } from "./ui";
import { useAccountQuery } from "../lib/hooks";
import type { AiAccountCreditsOverview, AiGateway } from "../lib/types";

function fmtUsd(micros: number): string {
  return `$${(micros / 1_000_000).toFixed(4)}`;
}

function fmtPerMillion(micros: number): string {
  if (!micros) return "—";
  const dollars = micros / 1_000_000;
  return `$${dollars < 0.01 ? dollars.toFixed(4) : dollars.toFixed(2)} / 1M`;
}

export function AiPlatformTab({ gw, baseUrl }: { gw: AiGateway; baseUrl: string }) {
  const { t } = useTranslation();
  const [hours, setHours] = useState<"24" | "168" | "720">("168");
  const query = useAccountQuery<AiAccountCreditsOverview>(
    ["ai-credits", gw.id, hours],
    `/ai-gateway/credits?hours=${hours}&gateway_id=${encodeURIComponent(gw.id)}`,
  );

  const data = query.data;
  const credits = data?.credits;
  const providers = data?.platform_providers ?? [];
  const usage = data?.usage_by_model ?? [];
  const ledger = data?.ledger ?? [];

  const totalPlatformReqs = usage.reduce((sum, u) => sum + u.requests, 0);
  const totalPlatformTokens = usage.reduce((sum, u) => sum + u.input_tokens + u.output_tokens, 0);
  const totalPlatformCost = usage.reduce((sum, u) => sum + u.cost_micros, 0);

  const creditText = !credits
    ? "—"
    : credits.billing_mode === "unlimited"
      ? t("ai.billingModes.unlimited")
      : fmtUsd(credits.balance_micros);

  const creditHint = !credits
    ? undefined
    : credits.billing_mode === "monthly_budget"
      ? `${fmtUsd(credits.month_spent_micros)} / ${fmtUsd(credits.monthly_limit_micros)}`
      : t(`ai.billingModes.${credits.billing_mode}`);

  return (
    <div className="flex flex-col gap-5">
      {gw.byok_only && (
        <Banner
          variant="alert"
          description={t("ai.platformTab.byokOnlyNotice")}
        />
      )}

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4">
        <KpiCard
          label={t("ai.platformTab.kpiBalance")}
          value={creditText}
          hint={creditHint}
          icon={<ShieldCheckIcon size={16} />}
        />
        <KpiCard
          label={t("ai.platformTab.kpiModels")}
          value={providers.reduce((n, p) => n + Math.max(1, p.model_prices?.length ?? p.models?.length ?? 0), 0)}
          hint={t("ai.platformTab.providersCount", { count: providers.length })}
          icon={<PackageIcon size={16} />}
        />
        <KpiCard
          label={t("ai.platformTab.kpiRequests")}
          value={totalPlatformReqs.toLocaleString()}
          hint={t("ai.platformTab.platformBilledOnly")}
          icon={<ChartBarIcon size={16} />}
        />
        <KpiCard
          label={t("ai.platformTab.kpiSpend")}
          value={fmtUsd(totalPlatformCost)}
          hint={`${totalPlatformTokens.toLocaleString()} tokens`}
          icon={<KeyIcon size={16} />}
        />
      </div>

      <Section
        title={t("ai.platformTab.catalogTitle")}
        description={t("ai.platformTab.catalogHelp")}
        count={providers.length}
        flush
      >
        <Async
          query={query}
          empty={(d) => d.platform_providers.length === 0}
          emptyState={
            <EmptyState
              icon={<PackageIcon size={32} />}
              title={t("ai.platformTab.emptyCatalog")}
              description={t("ai.platformTab.emptyCatalogHelp")}
            />
          }
        >
          {() => (
            <Table>
              <Table.Header>
                <Table.Row>
                  <Table.Head>{t("ai.provider")}</Table.Head>
                  <Table.Head>{t("ai.model")}</Table.Head>
                  <Table.Head>{t("ai.apiProtocol")}</Table.Head>
                  <Table.Head>{t("ai.platformTab.inputPrice")}</Table.Head>
                  <Table.Head>{t("ai.platformTab.outputPrice")}</Table.Head>
                  <Table.Head>{t("ai.platformTab.routingSource")}</Table.Head>
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {providers.flatMap((pp) => {
                  const rows =
                    pp.model_prices && pp.model_prices.length > 0
                      ? pp.model_prices
                      : (pp.models && pp.models.length > 0
                          ? pp.models.map((m) => ({
                              model: m,
                              input_per_1m_micros: 0,
                              output_per_1m_micros: 0,
                              cache_read_per_1m_micros: 0,
                              cache_write_per_1m_micros: 0,
                            }))
                          : [
                              {
                                model: "*",
                                input_per_1m_micros: 0,
                                output_per_1m_micros: 0,
                                cache_read_per_1m_micros: 0,
                                cache_write_per_1m_micros: 0,
                              },
                            ]);
                  return rows.map((mp) => {
                    const modelRef = mp.model === "*" ? `${pp.provider}/` : `${pp.provider}/${mp.model}`;
                    return (
                      <Table.Row key={`${pp.provider}:${mp.model}`}>
                        <Table.Cell>
                          <div className="flex flex-col gap-0.5">
                            <div className="flex items-center gap-1.5">
                              <span className="text-sm font-medium">{pp.display_name}</span>
                              {pp.is_custom && <Badge variant="info">{t("ai.customBadge")}</Badge>}
                            </div>
                            <Mono className="text-[11px] text-kumo-subtle">{`${baseUrl}/${pp.provider}`}</Mono>
                          </div>
                        </Table.Cell>
                        <Table.Cell>
                          <CopyChip value={modelRef} label={modelRef} />
                        </Table.Cell>
                        <Table.Cell>
                          <Badge variant="neutral">{protocolShortLabel(pp.api_protocol)}</Badge>
                        </Table.Cell>
                        <Table.Cell className="font-mono text-xs tabular-nums">
                          {fmtPerMillion(mp.input_per_1m_micros)}
                        </Table.Cell>
                        <Table.Cell className="font-mono text-xs tabular-nums">
                          {fmtPerMillion(mp.output_per_1m_micros)}
                        </Table.Cell>
                        <Table.Cell>
                          {gw.byok_only ? (
                            <Badge variant="warning">{t("ai.platformTab.sourceDisabledByok")}</Badge>
                          ) : pp.has_byok_override ? (
                            <Badge variant="info">{t("ai.platformTab.sourceByokOverride")}</Badge>
                          ) : (
                            <Badge variant="success" appearance="dot">
                              {t("ai.platformTab.sourcePlatform")}
                            </Badge>
                          )}
                        </Table.Cell>
                      </Table.Row>
                    );
                  });
                })}
              </Table.Body>
            </Table>
          )}
        </Async>
      </Section>

      <Section
        title={t("ai.platformTab.usageTitle")}
        description={t("ai.platformTab.usageHelp")}
        actions={
          <div
            role="group"
            aria-label={t("obs.timeframe")}
            className="inline-flex items-center rounded-lg border border-kumo-line bg-kumo-canvas p-0.5"
          >
            {(["24", "168", "720"] as const).map((h) => (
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
                {h === "24" ? "24h" : h === "168" ? "7d" : "30d"}
              </button>
            ))}
          </div>
        }
        flush
      >
        {usage.length === 0 ? (
          <EmptyState
            icon={<ChartBarIcon size={28} />}
            title={t("ai.platformTab.noUsage")}
            description={t("ai.platformTab.noUsageHelp")}
          />
        ) : (
          <Table>
            <Table.Header>
              <Table.Row>
                <Table.Head>{t("ai.provider")}</Table.Head>
                <Table.Head>{t("ai.model")}</Table.Head>
                <Table.Head>{t("ai.kpi.requests")}</Table.Head>
                <Table.Head>{t("ai.tokens")}</Table.Head>
                <Table.Head>{t("ai.cost")}</Table.Head>
              </Table.Row>
            </Table.Header>
            <Table.Body>
              {usage.map((u) => (
                <Table.Row key={`${u.provider}:${u.model}`}>
                  <Table.Cell>
                    <Mono className="text-xs">{u.provider}</Mono>
                  </Table.Cell>
                  <Table.Cell>
                    <Mono className="text-xs">{u.model || "—"}</Mono>
                  </Table.Cell>
                  <Table.Cell className="font-mono text-xs tabular-nums">
                    {u.requests.toLocaleString()}
                  </Table.Cell>
                  <Table.Cell className="font-mono text-xs tabular-nums">
                    {(u.input_tokens + u.output_tokens).toLocaleString()}
                  </Table.Cell>
                  <Table.Cell className="font-mono text-xs tabular-nums">{fmtUsd(u.cost_micros)}</Table.Cell>
                </Table.Row>
              ))}
            </Table.Body>
          </Table>
        )}
      </Section>

      {ledger.length > 0 && (
        <Section
          title={t("ai.platformTab.ledgerTitle")}
          description={t("ai.platformTab.ledgerHelp")}
          count={ledger.length}
          flush
        >
          <Table>
            <Table.Header>
              <Table.Row>
                <Table.Head>{t("access.usersTab.timeCol")}</Table.Head>
                <Table.Head>{t("common.type")}</Table.Head>
                <Table.Head>{t("ai.platformTab.delta")}</Table.Head>
                <Table.Head>{t("ai.platformTab.balanceAfter")}</Table.Head>
                <Table.Head>{t("ai.platformTab.note")}</Table.Head>
              </Table.Row>
            </Table.Header>
            <Table.Body>
              {ledger.slice(0, 20).map((entry) => (
                <Table.Row key={entry.id}>
                  <Table.Cell className="text-xs">
                    <Time value={entry.created_at} />
                  </Table.Cell>
                  <Table.Cell>
                    <Badge variant={entry.delta_micros >= 0 ? "success" : "neutral"}>{entry.entry_type}</Badge>
                  </Table.Cell>
                  <Table.Cell className="font-mono text-xs tabular-nums">
                    {`${entry.delta_micros >= 0 ? "+" : ""}${fmtUsd(entry.delta_micros)}`}
                  </Table.Cell>
                  <Table.Cell className="font-mono text-xs tabular-nums">
                    {fmtUsd(entry.balance_after)}
                  </Table.Cell>
                  <Table.Cell className="text-xs text-kumo-subtle">{entry.note || "—"}</Table.Cell>
                </Table.Row>
              ))}
            </Table.Body>
          </Table>
        </Section>
      )}
    </div>
  );
}
