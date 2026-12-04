import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { Link } from "@cloudflare/kumo/components/link";
import { Select } from "@cloudflare/kumo/components/select";
import { Table } from "@cloudflare/kumo/components/table";
import { ArrowsClockwiseIcon, ChartBarIcon } from "@phosphor-icons/react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { Async, EmptyState, Section } from "./ui";
import { useAccount, useAccountQuery } from "../lib/hooks";
import type { AnalyticsReport } from "../lib/types";

const RANGES = ["6", "24", "168"] as const;

function formatHour(iso: string, locale: string, long: boolean): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return long
    ? d.toLocaleString(locale, { month: "short", day: "numeric", hour: "2-digit" })
    : d.toLocaleTimeString(locale, { hour: "2-digit", minute: "2-digit" });
}

export function AnalyticsSection({ script }: { script?: string }) {
  const { t, i18n } = useTranslation();
  const account = useAccount();
  const [hours, setHours] = useState<string>("24");

  const qs = new URLSearchParams({ hours });
  if (script) qs.set("script", script);

  const report = useAccountQuery<AnalyticsReport>(
    ["analytics", script ?? "all", hours],
    `/selvedge/analytics?${qs.toString()}`,
  );

  const rangeItems = Object.fromEntries(RANGES.map((r) => [r, t(`analytics.ranges.${r}`)]));

  return (
    <Section
      title={t("analytics.title")}
      description={script ? t("analytics.workerDescription") : t("analytics.description")}
      actions={
        <div className="flex flex-wrap items-center gap-2">
          <div className="w-36">
            <Select
              label={t("analytics.range")}
              hideLabel
              value={hours}
              onValueChange={(v) => setHours(String(v))}
              items={rangeItems}
            >
              {RANGES.map((r) => (
                <Select.Option key={r} value={r}>
                  {t(`analytics.ranges.${r}`)}
                </Select.Option>
              ))}
            </Select>
          </div>
          <Button size="sm" variant="secondary" icon={ArrowsClockwiseIcon} onClick={() => report.refetch()}>
            {t("common.refresh")}
          </Button>
        </div>
      }
    >
      <Async query={report}>
        {(data) => {
          const { totals, series, by_script } = data;
          const okCount = totals.status_2xx + totals.status_3xx;
          const errCount = totals.status_4xx + totals.status_5xx;
          const successRate = totals.requests > 0 ? `${Math.round((okCount / totals.requests) * 1000) / 10}%` : "—";
          const maxReq = Math.max(1, ...series.map((b) => b.requests));
          const longLabels = Number(hours) > 24;

          return (
            <div className="flex flex-col gap-5">
              <div className="grid grid-cols-2 gap-3 lg:grid-cols-4">
                <MetricTile label={t("analytics.requests")} value={totals.requests.toLocaleString(i18n.language)} />
                <MetricTile label={t("analytics.successRate")} value={successRate} />
                <MetricTile
                  label={t("analytics.errors")}
                  value={errCount.toLocaleString(i18n.language)}
                  hint={t("analytics.errorSplit", { c4: totals.status_4xx, c5: totals.status_5xx })}
                />
                <MetricTile
                  label={t("analytics.avgLatency")}
                  value={totals.requests > 0 ? t("analytics.ms", { count: totals.avg_duration_ms }) : "—"}
                  hint={totals.requests > 0 ? t("analytics.maxLatency", { count: totals.max_duration_ms }) : undefined}
                />
              </div>

              {(totals.rate_limited > 0 || totals.access_denied > 0) && (
                <div className="flex flex-wrap items-center gap-2">
                  {totals.rate_limited > 0 && (
                    <Badge variant="warning">{t("analytics.rateLimited", { count: totals.rate_limited })}</Badge>
                  )}
                  {totals.access_denied > 0 && (
                    <Badge variant="error">{t("analytics.accessDenied", { count: totals.access_denied })}</Badge>
                  )}
                </div>
              )}

              {totals.requests === 0 ? (
                <EmptyState
                  icon={<ChartBarIcon size={28} />}
                  title={t("analytics.empty")}
                  description={t("analytics.emptyHelp")}
                />
              ) : (
                <>
                  <div className="flex flex-col gap-2">
                    <div className="flex items-center justify-between text-xs text-kumo-subtle">
                      <span>{t("analytics.requestsPerHour")}</span>
                      <span className="flex items-center gap-3">
                        <span className="inline-flex items-center gap-1">
                          <span className="size-2 rounded-full bg-kumo-brand" />
                          {t("analytics.legendOk")}
                        </span>
                        <span className="inline-flex items-center gap-1">
                          <span className="size-2 rounded-full bg-kumo-warning" />
                          {t("analytics.legend4xx")}
                        </span>
                        <span className="inline-flex items-center gap-1">
                          <span className="size-2 rounded-full bg-kumo-danger" />
                          {t("analytics.legend5xx")}
                        </span>
                      </span>
                    </div>
                    <div
                      className="flex h-28 items-end gap-1 rounded-lg border border-kumo-hairline bg-kumo-elevated px-2.5 pt-3 pb-2"
                      role="img"
                      aria-label={t("analytics.requestsPerHour")}
                    >
                      {series.map((b) => {
                        const hPct = b.requests > 0 ? Math.max(6, Math.round((b.requests / maxReq) * 100)) : 2;
                        const s5Pct = b.requests > 0 ? (b.status_5xx / b.requests) * 100 : 0;
                        const s4Pct = b.requests > 0 ? (b.status_4xx / b.requests) * 100 : 0;
                        const okPct = Math.max(0, 100 - s5Pct - s4Pct);
                        const tip = `${formatHour(b.bucket, i18n.language, true)} · ${b.requests} (${b.status_2xx + b.status_3xx}/${b.status_4xx}/${b.status_5xx})`;
                        return (
                          <div key={b.bucket} className="flex h-full min-w-0 flex-1 items-end" title={tip}>
                            {b.requests === 0 ? (
                              <div className="h-0.5 w-full rounded-full bg-kumo-tint" />
                            ) : (
                              <div
                                className="flex w-full flex-col overflow-hidden rounded-t-sm"
                                style={{ height: `${hPct}%` }}
                              >
                                {s5Pct > 0 && <div className="w-full bg-kumo-danger" style={{ height: `${s5Pct}%` }} />}
                                {s4Pct > 0 && <div className="w-full bg-kumo-warning" style={{ height: `${s4Pct}%` }} />}
                                {okPct > 0 && <div className="w-full bg-kumo-brand" style={{ height: `${okPct}%` }} />}
                              </div>
                            )}
                          </div>
                        );
                      })}
                    </div>
                    <div className="flex items-center justify-between text-xs text-kumo-subtle tabular-nums">
                      <span>{series[0] ? formatHour(series[0].bucket, i18n.language, longLabels) : ""}</span>
                      <span>
                        {series.length > 0 ? formatHour(series[series.length - 1].bucket, i18n.language, longLabels) : ""}
                      </span>
                    </div>
                  </div>

                  {!script && by_script.length > 0 && (
                    <div className="overflow-x-auto rounded-lg border border-kumo-hairline">
                      <Table>
                        <Table.Header>
                          <Table.Row>
                            <Table.Head>{t("workflows.worker")}</Table.Head>
                            <Table.Head>{t("analytics.requests")}</Table.Head>
                            <Table.Head>{t("analytics.errors")}</Table.Head>
                            <Table.Head>{t("analytics.avgLatency")}</Table.Head>
                          </Table.Row>
                        </Table.Header>
                        <Table.Body>
                          {by_script.slice(0, 10).map((row) => (
                            <Table.Row key={row.script}>
                              <Table.Cell>
                                <Link href={`/accounts/${account}/workers/${encodeURIComponent(row.script)}?tab=analytics`}>
                                  {row.script}
                                </Link>
                              </Table.Cell>
                              <Table.Cell className="tabular-nums">{row.requests.toLocaleString(i18n.language)}</Table.Cell>
                              <Table.Cell className="tabular-nums text-kumo-subtle">
                                {(row.status_4xx + row.status_5xx).toLocaleString(i18n.language)}
                              </Table.Cell>
                              <Table.Cell className="tabular-nums text-kumo-subtle">
                                {t("analytics.ms", { count: row.avg_duration_ms })}
                              </Table.Cell>
                            </Table.Row>
                          ))}
                        </Table.Body>
                      </Table>
                    </div>
                  )}
                </>
              )}
            </div>
          );
        }}
      </Async>
    </Section>
  );
}

function MetricTile({ label, value, hint }: { label: string; value: string; hint?: string }) {
  return (
    <div className="flex flex-col gap-1 rounded-lg border border-kumo-hairline bg-kumo-elevated p-3">
      <span className="text-xs text-kumo-subtle">{label}</span>
      <span className="text-xl font-semibold tracking-tight tabular-nums text-kumo-default">{value}</span>
      {hint && <span className="text-xs text-kumo-subtle tabular-nums">{hint}</span>}
    </div>
  );
}
