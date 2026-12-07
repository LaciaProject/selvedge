import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { Link } from "@cloudflare/kumo/components/link";
import { Table } from "@cloudflare/kumo/components/table";
import { ArrowsClockwiseIcon, ChartBarIcon } from "@phosphor-icons/react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { useAccount, useAccountQuery } from "../lib/hooks";
import type { AnalyticsBucket, AnalyticsReport } from "../lib/types";
import { Async, EmptyState, KpiCard, Section } from "./ui";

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
  const [hovered, setHovered] = useState<AnalyticsBucket | null>(null);

  const qs = new URLSearchParams({ hours });
  if (script) qs.set("script", script);

  const report = useAccountQuery<AnalyticsReport>(
    ["analytics", script ?? "all", hours],
    `/selvedge/analytics?${qs.toString()}`,
  );

  return (
    <Section
      title={t("analytics.title")}
      description={script ? t("analytics.workerDescription") : t("analytics.description")}
      actions={
        <div className="flex flex-wrap items-center gap-2">
          <div
            role="group"
            aria-label={t("analytics.range")}
            className="inline-flex items-center rounded-md border border-kumo-line bg-kumo-canvas p-0.5"
          >
            {RANGES.map((r) => {
              const active = hours === r;
              return (
                <button
                  key={r}
                  type="button"
                  aria-pressed={active}
                  onClick={() => {
                    setHours(r);
                    setHovered(null);
                  }}
                  className={
                    active
                      ? "rounded px-2.5 py-1 text-xs font-medium bg-kumo-base text-kumo-default shadow-xs"
                      : "rounded px-2.5 py-1 text-xs text-kumo-subtle transition-colors hover:text-kumo-default"
                  }
                >
                  {t(`analytics.ranges.${r}`)}
                </button>
              );
            })}
          </div>
          <Button
            size="sm"
            variant="secondary"
            shape="square"
            icon={ArrowsClockwiseIcon}
            aria-label={t("common.refresh")}
            onClick={() => report.refetch()}
          />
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
                <KpiCard label={t("analytics.requests")} value={totals.requests.toLocaleString(i18n.language)} />
                <KpiCard label={t("analytics.successRate")} value={successRate} />
                <KpiCard
                  label={t("analytics.errors")}
                  value={errCount.toLocaleString(i18n.language)}
                  hint={t("analytics.errorSplit", { c4: totals.status_4xx, c5: totals.status_5xx })}
                />
                <KpiCard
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
                    <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-kumo-subtle">
                      <span className="font-medium text-kumo-default">
                        {hovered
                          ? `${formatHour(hovered.bucket, i18n.language, true)} · ${hovered.requests.toLocaleString(i18n.language)} (${hovered.status_2xx + hovered.status_3xx} / ${hovered.status_4xx} / ${hovered.status_5xx}) · ${t("analytics.ms", { count: hovered.avg_duration_ms })}`
                          : t("analytics.requestsPerHour")}
                      </span>
                      <span className="flex items-center gap-3">
                        <span className="inline-flex items-center gap-1.5">
                          <span className="size-2 rounded-full bg-kumo-brand" />
                          {t("analytics.legendOk")}
                        </span>
                        <span className="inline-flex items-center gap-1.5">
                          <span className="size-2 rounded-full bg-kumo-warning" />
                          {t("analytics.legend4xx")}
                        </span>
                        <span className="inline-flex items-center gap-1.5">
                          <span className="size-2 rounded-full bg-kumo-danger" />
                          {t("analytics.legend5xx")}
                        </span>
                      </span>
                    </div>
                    <div className="relative rounded-lg border border-kumo-hairline bg-kumo-canvas px-3 pt-4 pb-2.5">
                      <div
                        aria-hidden="true"
                        className="pointer-events-none absolute inset-x-3 top-4 bottom-2.5 flex flex-col justify-between"
                      >
                        <div className="border-t border-dashed border-kumo-hairline" />
                        <div className="border-t border-dashed border-kumo-hairline" />
                        <div className="border-t border-kumo-hairline" />
                      </div>
                      <div
                        className="relative flex h-32 items-end gap-1"
                        role="img"
                        aria-label={t("analytics.requestsPerHour")}
                        onMouseLeave={() => setHovered(null)}
                      >
                        {series.map((b) => {
                          const hPct = b.requests > 0 ? Math.max(6, Math.round((b.requests / maxReq) * 100)) : 2;
                          const s5Pct = b.requests > 0 ? (b.status_5xx / b.requests) * 100 : 0;
                          const s4Pct = b.requests > 0 ? (b.status_4xx / b.requests) * 100 : 0;
                          const okPct = Math.max(0, 100 - s5Pct - s4Pct);
                          const isHovered = hovered?.bucket === b.bucket;
                          return (
                            <div
                              key={b.bucket}
                              className="flex h-full min-w-0 flex-1 items-end rounded-t-sm transition-colors hover:bg-kumo-tint/50"
                              onMouseEnter={() => setHovered(b)}
                            >
                              {b.requests === 0 ? (
                                <div className="h-0.5 w-full rounded-full bg-kumo-tint" />
                              ) : (
                                <div
                                  className={`flex w-full flex-col overflow-hidden rounded-t-sm transition-opacity ${
                                    hovered && !isHovered ? "opacity-55" : "opacity-100"
                                  }`}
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
                              <Table.Cell className="font-medium">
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
