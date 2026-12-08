import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { Code } from "@cloudflare/kumo/components/code";
import { Input, InputArea } from "@cloudflare/kumo/components/input";
import { Select } from "@cloudflare/kumo/components/select";
import { Switch } from "@cloudflare/kumo/components/switch";
import { Table } from "@cloudflare/kumo/components/table";
import {
  ArrowDownIcon,
  ArrowsClockwiseIcon,
  ArrowUpIcon,
  FunnelIcon,
  LightningIcon,
  PencilSimpleIcon,
  PlusIcon,
  ShieldWarningIcon,
  TrashIcon,
} from "@phosphor-icons/react";
import { useNavigate, useSearch } from "@tanstack/react-router";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { ConfirmDelete, FormDialog } from "../components/dialogs";
import { UrlTabs } from "../components/TabbedPage";
import { Async, EmptyState, KpiCard, Mono, Page, SearchField, Section, Time } from "../components/ui";
import { useAccountApi, useAccountQuery, useChange } from "../lib/hooks";
import type { EdgeCachePurgeState, EdgeRule, EdgeRuleAction, EdgeRulePhase } from "../lib/types";

const PHASES: EdgeRulePhase[] = ["waf", "rate_limit", "redirect", "transform"];
const REDIRECT_CODES = ["301", "302", "307", "308"] as const;
const RATE_KEYS = ["ip", "ip_path", "account"] as const;

function phaseVariant(phase: EdgeRulePhase): "error" | "warning" | "info" | "neutral" {
  switch (phase) {
    case "waf":
      return "error";
    case "rate_limit":
      return "warning";
    case "redirect":
      return "info";
    case "transform":
      return "neutral";
  }
}

function splitCsv(raw: string): string[] {
  return raw
    .split(/[,\n]/)
    .map((s) => s.trim())
    .filter(Boolean);
}

function parseHeaderLines(raw: string): Record<string, string> {
  const out: Record<string, string> = {};
  for (const line of raw.split("\n")) {
    const idx = line.indexOf(":");
    if (idx <= 0) continue;
    const k = line.slice(0, idx).trim();
    const v = line.slice(idx + 1).trim();
    if (k) out[k] = v;
  }
  return out;
}

function formatHeaderLines(map?: Record<string, string>): string {
  if (!map) return "";
  return Object.entries(map)
    .map(([k, v]) => `${k}: ${v}`)
    .join("\n");
}

function summarizeAction(action: EdgeRuleAction, t: (k: string, opts?: Record<string, unknown>) => string): string {
  switch (action.type) {
    case "block":
      return t("edge.actionSummary.block", { status: action.status ?? 403 });
    case "allow":
      return t("edge.actionSummary.allow");
    case "rate_limit":
      return t("edge.actionSummary.rateLimit", {
        rpm: action.requests_per_minute,
        key: action.key_by ?? "ip",
      });
    case "redirect":
      return `${action.status_code ?? 302} → ${action.target_url}`;
    case "transform": {
      const reqCount =
        Object.keys(action.set_request_headers ?? {}).length + (action.remove_request_headers?.length ?? 0);
      const respCount =
        Object.keys(action.set_response_headers ?? {}).length + (action.remove_response_headers?.length ?? 0);
      return t("edge.actionSummary.transform", { req: reqCount, resp: respCount });
    }
  }
}

export function Edge() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const search = useSearch({ strict: false }) as { tab?: string };
  const currentTab = search.tab ?? "rules";
  const rules = useAccountQuery<EdgeRule[]>(["edge-rules"], "/selvedge/edge-rules");
  const cacheStatus = useAccountQuery<EdgeCachePurgeState>(["edge-cache"], "/selvedge/cache/status");

  const jumpTab = (tab: string) =>
    navigate({ to: ".", search: (s: Record<string, unknown>) => ({ ...s, tab }), replace: true });

  const allRules = rules.data ?? [];
  const securityCount = allRules.filter((r) => r.phase === "waf" || r.phase === "rate_limit").length;

  return (
    <Page title={t("edge.title")} description={t("edge.description")}>
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
        <KpiCard
          label={t("edge.tabs.rules")}
          value={allRules.length}
          icon={<FunnelIcon size={16} />}
          active={currentTab === "rules"}
          onClick={() => jumpTab("rules")}
        />
        <KpiCard
          label={t("edge.kpiSecurity")}
          value={securityCount}
          icon={<ShieldWarningIcon size={16} />}
          active={currentTab === "rules"}
          onClick={() => jumpTab("rules")}
        />
        <KpiCard
          label={t("edge.kpiCacheEpoch")}
          value={cacheStatus.data ? `#${cacheStatus.data.purge_epoch}` : "—"}
          icon={<LightningIcon size={16} />}
          active={currentTab === "cache"}
          onClick={() => jumpTab("cache")}
        />
      </div>
      <UrlTabs
        current={search.tab}
        tabs={[
          { value: "rules", label: t("edge.tabs.rules"), render: () => <EdgeRulesTab /> },
          { value: "cache", label: t("edge.tabs.cache"), render: () => <EdgeCacheTab /> },
        ]}
      />
    </Page>
  );
}

function EdgeRulesTab() {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const rules = useAccountQuery<EdgeRule[]>(["edge-rules"], "/selvedge/edge-rules");
  const [phaseFilter, setPhaseFilter] = useState<"all" | EdgeRulePhase>("all");
  const [filter, setFilter] = useState("");
  const [editing, setEditing] = useState<EdgeRule | "new">();
  const [deleting, setDeleting] = useState<EdgeRule>();

  const remove = useChange((id: string) => call(`/selvedge/edge-rules/${id}`, { method: "DELETE" }), {
    done: t("edge.ruleDeleted"),
    invalidate: [["edge-rules"]],
    silentError: true,
  });

  const updateRule = useChange(
    (rule: EdgeRule) =>
      call(`/selvedge/edge-rules/${rule.id}`, {
        method: "PUT",
        json: {
          name: rule.name,
          phase: rule.phase,
          priority: rule.priority,
          enabled: rule.enabled,
          matcher: rule.matcher,
          action: rule.action,
        },
      }),
    {
      invalidate: [["edge-rules"]],
    },
  );

  const reorder = async (ordered: EdgeRule[], idx: number, dir: -1 | 1) => {
    const targetIdx = idx + dir;
    if (targetIdx < 0 || targetIdx >= ordered.length) return;
    const a = ordered[idx];
    const b = ordered[targetIdx];
    const nextA = a.priority === b.priority ? Math.max(1, a.priority + dir * 10) : b.priority;
    const nextB = a.priority === b.priority ? b.priority : a.priority;
    await updateRule.mutateAsync({ ...a, priority: nextA });
    if (nextB !== b.priority) {
      await updateRule.mutateAsync({ ...b, priority: nextB });
    }
  };

  const q = filter.trim().toLowerCase();

  return (
    <Section
      title={t("edge.rulesTitle")}
      description={t("edge.rulesHelp")}
      count={rules.data?.length}
      toolbar={
        (rules.data?.length ?? 0) > 0 ? (
          <div className="flex w-full flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-1">
              {(["all", ...PHASES] as const).map((p) => (
                <Button
                  key={p}
                  size="sm"
                  variant={phaseFilter === p ? "primary" : "ghost"}
                  onClick={() => setPhaseFilter(p)}
                >
                  {p === "all" ? t("logs.all") : t(`edge.phases.${p}`)}
                </Button>
              ))}
            </div>
            <SearchField value={filter} onChange={setFilter} placeholder={t("edge.filterRules")} className="max-w-xs" />
          </div>
        ) : undefined
      }
      actions={
        <Button size="sm" icon={PlusIcon} onClick={() => setEditing("new")}>
          {t("edge.addRule")}
        </Button>
      }
      flush
    >
      <Async
        query={rules}
        empty={(list) => list.length === 0}
        emptyState={
          <EmptyState
            icon={<FunnelIcon size={32} />}
            title={t("edge.noRules")}
            description={t("edge.noRulesHelp")}
            action={
              <Button icon={PlusIcon} onClick={() => setEditing("new")}>
                {t("edge.addRule")}
              </Button>
            }
          />
        }
      >
        {(list) => {
          const sorted = [...list].sort((a, b) => a.priority - b.priority || a.name.localeCompare(b.name));
          const shown = sorted.filter(
            (r) =>
              (phaseFilter === "all" || r.phase === phaseFilter) &&
              (!q ||
                r.name.toLowerCase().includes(q) ||
                (r.matcher.path_prefix ?? "").toLowerCase().includes(q) ||
                (r.matcher.hosts ?? []).some((h) => h.toLowerCase().includes(q))),
          );
          if (shown.length === 0) return <EmptyState title={t("common.noMatches")} />;
          return (
            <Table>
              <Table.Header>
                <Table.Row>
                  <Table.Head>{t("edge.priority")}</Table.Head>
                  <Table.Head>{t("common.name")}</Table.Head>
                  <Table.Head>{t("edge.phase")}</Table.Head>
                  <Table.Head>{t("edge.matcher")}</Table.Head>
                  <Table.Head>{t("edge.action")}</Table.Head>
                  <Table.Head>{t("common.status")}</Table.Head>
                  <Table.Head />
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {shown.map((rule, idx) => (
                  <Table.Row key={rule.id}>
                    <Table.Cell className="whitespace-nowrap">
                      <div className="inline-flex items-center gap-1">
                        <Mono>{rule.priority}</Mono>
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          disabled={idx === 0 || updateRule.isPending}
                          aria-label={t("edge.moveUp")}
                          onClick={() => reorder(shown, idx, -1)}
                        >
                          <ArrowUpIcon size={13} />
                        </Button>
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          disabled={idx === shown.length - 1 || updateRule.isPending}
                          aria-label={t("edge.moveDown")}
                          onClick={() => reorder(shown, idx, 1)}
                        >
                          <ArrowDownIcon size={13} />
                        </Button>
                      </div>
                    </Table.Cell>
                    <Table.Cell className="font-medium">{rule.name}</Table.Cell>
                    <Table.Cell className="whitespace-nowrap">
                      <Badge variant={phaseVariant(rule.phase)}>{t(`edge.phases.${rule.phase}`)}</Badge>
                    </Table.Cell>
                    <Table.Cell>
                      <div className="flex flex-wrap gap-1">
                        {(rule.matcher.hosts ?? []).map((h) => (
                          <Badge key={`h-${h}`} variant="neutral">
                            {h}
                          </Badge>
                        ))}
                        {rule.matcher.path_prefix && (
                          <Badge variant="neutral">{rule.matcher.path_prefix}</Badge>
                        )}
                        {(rule.matcher.methods ?? []).map((m) => (
                          <Badge key={`m-${m}`} variant="info">
                            {m}
                          </Badge>
                        ))}
                        {(rule.matcher.countries ?? []).map((c) => (
                          <Badge key={`c-${c}`} variant="neutral">
                            {c}
                          </Badge>
                        ))}
                        {(rule.matcher.ip_cidrs ?? []).map((ip) => (
                          <Badge key={`ip-${ip}`} variant="neutral">
                            {ip}
                          </Badge>
                        ))}
                        {(rule.matcher.user_agent_contains ?? []).map((ua) => (
                          <Badge key={`ua-${ua}`} variant="neutral">
                            {ua}
                          </Badge>
                        ))}
                        {!rule.matcher.hosts?.length &&
                          !rule.matcher.path_prefix &&
                          !rule.matcher.methods?.length &&
                          !rule.matcher.countries?.length &&
                          !rule.matcher.ip_cidrs?.length &&
                          !rule.matcher.user_agent_contains?.length && (
                            <span className="text-xs text-kumo-subtle">{t("edge.matchAll")}</span>
                          )}
                      </div>
                    </Table.Cell>
                    <Table.Cell className="text-xs text-kumo-subtle">
                      {summarizeAction(rule.action, (k, opts) => (opts ? t(k, opts) : t(k)))}
                    </Table.Cell>
                    <Table.Cell className="whitespace-nowrap">
                      <Switch
                        aria-label={rule.name}
                        checked={rule.enabled}
                        transitioning={updateRule.isPending}
                        onClick={() => updateRule.mutate({ ...rule, enabled: !rule.enabled })}
                      />
                    </Table.Cell>
                    <Table.Cell className="w-px text-right whitespace-nowrap">
                      <div className="flex items-center justify-end gap-1">
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          aria-label={t("edge.editRule")}
                          onClick={() => setEditing(rule)}
                        >
                          <PencilSimpleIcon size={16} />
                        </Button>
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          aria-label={t("common.delete")}
                          onClick={() => setDeleting(rule)}
                        >
                          <TrashIcon size={16} />
                        </Button>
                      </div>
                    </Table.Cell>
                  </Table.Row>
                ))}
              </Table.Body>
            </Table>
          );
        }}
      </Async>
      {editing && (
        <EdgeRuleDialog initial={editing === "new" ? undefined : editing} onClose={() => setEditing(undefined)} />
      )}
      <ConfirmDelete
        open={deleting !== undefined}
        onOpenChange={(o) => !o && setDeleting(undefined)}
        kind={t("kinds.edgeRule")}
        name={deleting?.name ?? ""}
        onConfirm={async () => {
          await remove.mutateAsync(deleting!.id);
        }}
      />
    </Section>
  );
}

function EdgeRuleDialog({ initial, onClose }: { initial?: EdgeRule; onClose: () => void }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();

  const [name, setName] = useState(initial?.name ?? "");
  const [phase, setPhase] = useState<EdgeRulePhase>(initial?.phase ?? "waf");
  const [priority, setPriority] = useState(String(initial?.priority ?? 100));
  const [enabled, setEnabled] = useState(initial?.enabled ?? true);

  // Matcher fields
  const [hosts, setHosts] = useState((initial?.matcher.hosts ?? []).join(", "));
  const [pathPrefix, setPathPrefix] = useState(initial?.matcher.path_prefix ?? "");
  const [methods, setMethods] = useState((initial?.matcher.methods ?? []).join(", "));
  const [countries, setCountries] = useState((initial?.matcher.countries ?? []).join(", "));
  const [ipCidrs, setIpCidrs] = useState((initial?.matcher.ip_cidrs ?? []).join(", "));
  const [uaContains, setUaContains] = useState((initial?.matcher.user_agent_contains ?? []).join(", "));

  // Action fields
  const [wafAction, setWafAction] = useState<"block" | "allow">(
    initial?.action.type === "allow" ? "allow" : "block",
  );
  const [blockStatus, setBlockStatus] = useState(
    String(initial?.action.type === "block" ? (initial.action.status ?? 403) : 403),
  );
  const [blockBody, setBlockBody] = useState(
    initial?.action.type === "block" ? (initial.action.body ?? "") : "",
  );
  const [rpm, setRpm] = useState(
    String(initial?.action.type === "rate_limit" ? initial.action.requests_per_minute : 60),
  );
  const [keyBy, setKeyBy] = useState(
    initial?.action.type === "rate_limit" ? (initial.action.key_by ?? "ip") : "ip",
  );
  const [redirectUrl, setRedirectUrl] = useState(
    initial?.action.type === "redirect" ? initial.action.target_url : "",
  );
  const [redirectStatus, setRedirectStatus] = useState(
    String(initial?.action.type === "redirect" ? (initial.action.status_code ?? 302) : 302),
  );
  const [preserveQuery, setPreserveQuery] = useState(
    initial?.action.type === "redirect" ? (initial.action.preserve_query ?? true) : true,
  );
  const [setReqHeaders, setSetReqHeaders] = useState(
    initial?.action.type === "transform" ? formatHeaderLines(initial.action.set_request_headers) : "",
  );
  const [setRespHeaders, setSetRespHeaders] = useState(
    initial?.action.type === "transform" ? formatHeaderLines(initial.action.set_response_headers) : "",
  );
  const [removeRespHeaders, setRemoveRespHeaders] = useState(
    initial?.action.type === "transform" ? (initial.action.remove_response_headers ?? []).join(", ") : "",
  );

  const buildAction = (): EdgeRuleAction => {
    switch (phase) {
      case "waf":
        return wafAction === "allow"
          ? { type: "allow" }
          : { type: "block", status: Number(blockStatus) || 403, body: blockBody.trim() || undefined };
      case "rate_limit":
        return { type: "rate_limit", requests_per_minute: Number(rpm) || 60, key_by: keyBy };
      case "redirect":
        return {
          type: "redirect",
          target_url: redirectUrl.trim(),
          status_code: Number(redirectStatus) || 302,
          preserve_query: preserveQuery,
        };
      case "transform":
        return {
          type: "transform",
          set_request_headers: parseHeaderLines(setReqHeaders),
          remove_request_headers: [],
          set_response_headers: parseHeaderLines(setRespHeaders),
          remove_response_headers: splitCsv(removeRespHeaders),
        };
    }
  };

  const save = useChange(
    () =>
      call(initial ? `/selvedge/edge-rules/${initial.id}` : "/selvedge/edge-rules", {
        method: initial ? "PUT" : "POST",
        json: {
          name: name.trim(),
          phase,
          priority: Number(priority) || 100,
          enabled,
          matcher: {
            hosts: splitCsv(hosts),
            path_prefix: pathPrefix.trim() || null,
            methods: splitCsv(methods),
            countries: splitCsv(countries),
            ip_cidrs: splitCsv(ipCidrs),
            user_agent_contains: splitCsv(uaContains),
          },
          action: buildAction(),
        },
      }),
    { done: t("edge.ruleSaved"), invalidate: [["edge-rules"]], silentError: true },
  );

  const phaseItems = Object.fromEntries(PHASES.map((p) => [p, t(`edge.phases.${p}`)]));
  const wafItems = { block: t("edge.wafActions.block"), allow: t("edge.wafActions.allow") };
  const rateKeyItems = Object.fromEntries(RATE_KEYS.map((k) => [k, t(`edge.rateKeys.${k}`)]));
  const redirectCodeItems = Object.fromEntries(REDIRECT_CODES.map((c) => [c, c]));

  const disabled = !name.trim() || (phase === "redirect" && !redirectUrl.trim());

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={initial ? t("edge.editRule") : t("edge.addRule")}
      description={t("edge.ruleDialogHelp")}
      size="xl"
      submitLabel={t("common.save")}
      disabled={disabled}
      onSubmit={async () => {
        await save.mutateAsync();
      }}
    >
      {!initial && (
        <div className="flex flex-wrap items-center gap-1.5 rounded-lg border border-kumo-hairline bg-kumo-canvas/50 p-2.5">
          <span className="mr-1 text-xs font-medium text-kumo-subtle">{t("edge.presets.label")}</span>
          <Button
            type="button"
            size="sm"
            variant="secondary"
            onClick={() => {
              setName("Block admin paths");
              setPhase("waf");
              setPriority("10");
              setPathPrefix("/.env");
              setWafAction("block");
              setBlockStatus("403");
              setBlockBody("Forbidden");
            }}
          >
            {t("edge.presets.wafBlock")}
          </Button>
          <Button
            type="button"
            size="sm"
            variant="secondary"
            onClick={() => {
              setName("API rate limit");
              setPhase("rate_limit");
              setPriority("20");
              setPathPrefix("/api/");
              setRpm("60");
              setKeyBy("ip");
            }}
          >
            {t("edge.presets.rateLimit")}
          </Button>
          <Button
            type="button"
            size="sm"
            variant="secondary"
            onClick={() => {
              setName("Legacy path redirect");
              setPhase("redirect");
              setPriority("30");
              setPathPrefix("/old");
              setRedirectUrl("https://example.com/new");
              setRedirectStatus("301");
              setPreserveQuery(true);
            }}
          >
            {t("edge.presets.redirect")}
          </Button>
          <Button
            type="button"
            size="sm"
            variant="secondary"
            onClick={() => {
              setName("Security response headers");
              setPhase("transform");
              setPriority("40");
              setPathPrefix("");
              setSetRespHeaders("X-Frame-Options: DENY\nX-Content-Type-Options: nosniff\nReferrer-Policy: strict-origin-when-cross-origin");
            }}
          >
            {t("edge.presets.securityHeaders")}
          </Button>
        </div>
      )}
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
        <div className="sm:col-span-2">
          <Input label={t("common.name")} value={name} onChange={(e) => setName(e.target.value)} />
        </div>
        <Input
          label={t("edge.priority")}
          type="number"
          min={1}
          max={10000}
          value={priority}
          onChange={(e) => setPriority(e.target.value)}
        />
      </div>
      <Select
        label={t("edge.phase")}
        value={phase}
        onValueChange={(v) => v && setPhase(String(v) as EdgeRulePhase)}
        items={phaseItems}
      >
        {PHASES.map((p) => (
          <Select.Option key={p} value={p}>
            {t(`edge.phases.${p}`)}
          </Select.Option>
        ))}
      </Select>
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <Input
          label={t("edge.matchHosts")}
          placeholder="api.example.com, *.example.com"
          value={hosts}
          onChange={(e) => setHosts(e.target.value)}
        />
        <Input
          label={t("edge.matchPathPrefix")}
          placeholder="/admin"
          value={pathPrefix}
          onChange={(e) => setPathPrefix(e.target.value)}
        />
        <Input
          label={t("edge.matchMethods")}
          placeholder="POST, PUT"
          value={methods}
          onChange={(e) => setMethods(e.target.value)}
        />
        <Input
          label={t("edge.matchCountries")}
          placeholder="CN, US"
          value={countries}
          onChange={(e) => setCountries(e.target.value)}
        />
        <Input
          label={t("edge.matchIpCidrs")}
          placeholder="203.0.113.0/24"
          value={ipCidrs}
          onChange={(e) => setIpCidrs(e.target.value)}
        />
        <Input
          label={t("edge.matchUa")}
          placeholder="badbot, scanner"
          value={uaContains}
          onChange={(e) => setUaContains(e.target.value)}
        />
      </div>

      {phase === "waf" && (
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
          <Select
            label={t("edge.wafAction")}
            value={wafAction}
            onValueChange={(v) => v && setWafAction(String(v) as "block" | "allow")}
            items={wafItems}
          >
            <Select.Option value="block">{t("edge.wafActions.block")}</Select.Option>
            <Select.Option value="allow">{t("edge.wafActions.allow")}</Select.Option>
          </Select>
          {wafAction === "block" && (
            <>
              <Input
                label={t("edge.blockStatus")}
                type="number"
                min={400}
                max={599}
                value={blockStatus}
                onChange={(e) => setBlockStatus(e.target.value)}
              />
              <Input
                label={t("edge.blockBody")}
                placeholder="Blocked by Edge WAF"
                value={blockBody}
                onChange={(e) => setBlockBody(e.target.value)}
              />
            </>
          )}
        </div>
      )}

      {phase === "rate_limit" && (
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
          <Input
            label={t("edge.rpm")}
            type="number"
            min={1}
            max={1000000}
            value={rpm}
            onChange={(e) => setRpm(e.target.value)}
          />
          <Select
            label={t("edge.rateKey")}
            value={keyBy}
            onValueChange={(v) => v && setKeyBy(String(v))}
            items={rateKeyItems}
          >
            {RATE_KEYS.map((k) => (
              <Select.Option key={k} value={k}>
                {t(`edge.rateKeys.${k}`)}
              </Select.Option>
            ))}
          </Select>
        </div>
      )}

      {phase === "redirect" && (
        <div className="flex flex-col gap-3">
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
            <div className="sm:col-span-2">
              <Input
                label={t("edge.redirectTarget")}
                placeholder="https://example.com/new"
                value={redirectUrl}
                onChange={(e) => setRedirectUrl(e.target.value)}
              />
            </div>
            <Select
              label={t("edge.redirectStatus")}
              value={redirectStatus}
              onValueChange={(v) => v && setRedirectStatus(String(v))}
              items={redirectCodeItems}
            >
              {REDIRECT_CODES.map((c) => (
                <Select.Option key={c} value={c}>
                  {c}
                </Select.Option>
              ))}
            </Select>
          </div>
          <Switch
            label={t("edge.preserveQuery")}
            checked={preserveQuery}
            onClick={() => setPreserveQuery((v) => !v)}
          />
        </div>
      )}

      {phase === "transform" && (
        <div className="flex flex-col gap-3">
          <InputArea
            label={t("edge.setReqHeaders")}
            placeholder="X-Edge-Region: cn-east"
            value={setReqHeaders}
            onValueChange={setSetReqHeaders}
            rows={3}
            className="font-mono text-xs"
          />
          <InputArea
            label={t("edge.setRespHeaders")}
            placeholder="X-Frame-Options: DENY&#10;X-Content-Type-Options: nosniff"
            value={setRespHeaders}
            onValueChange={setSetRespHeaders}
            rows={3}
            className="font-mono text-xs"
          />
          <Input
            label={t("edge.removeRespHeaders")}
            placeholder="x-powered-by, server"
            value={removeRespHeaders}
            onChange={(e) => setRemoveRespHeaders(e.target.value)}
          />
        </div>
      )}

      <Switch label={t("edge.enabled")} checked={enabled} onClick={() => setEnabled((v) => !v)} />
    </FormDialog>
  );
}

function EdgeCacheTab() {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const status = useAccountQuery<EdgeCachePurgeState>(["edge-cache"], "/selvedge/cache/status");
  const [prefixes, setPrefixes] = useState("");

  const purgeAll = useChange(
    () => call("/selvedge/cache/purge", { method: "POST", json: { purge_everything: true } }),
    { done: t("edge.cachePurgedAll"), invalidate: [["edge-cache"]] },
  );

  const purgePrefix = useChange(
    () =>
      call("/selvedge/cache/purge", {
        method: "POST",
        json: { prefixes: splitCsv(prefixes) },
      }),
    {
      done: () => {
        setPrefixes("");
        return t("edge.cachePurgedPrefix");
      },
      invalidate: [["edge-cache"]],
    },
  );

  const snippet = `export default {
  async fetch(request, env, ctx) {
    // 1. Worker Cache API (backed by runner cacheApiOutbound)
    const cache = caches.default;
    const hit = await cache.match(request);
    if (hit) return hit;

    // 2. Gateway Edge HTTP Cache (CF-Cache-Status: HIT / MISS)
    const resp = new Response(JSON.stringify({ now: Date.now() }), {
      headers: {
        "content-type": "application/json",
        "cache-control": "public, max-age=60, s-maxage=300",
      },
    });
    ctx.waitUntil(cache.put(request, resp.clone()));
    return resp;
  },
};`;

  return (
    <div className="flex flex-col gap-6">
      <Section
        title={t("edge.cacheTitle")}
        description={t("edge.cacheHelp")}
        actions={
          <Button
            size="sm"
            variant="secondary-destructive"
            icon={ArrowsClockwiseIcon}
            loading={purgeAll.isPending}
            onClick={() => purgeAll.mutate()}
          >
            {t("edge.purgeEverything")}
          </Button>
        }
      >
        <Async query={status}>
          {(st) => (
            <div className="flex flex-col gap-4">
              <div className="flex flex-wrap items-center gap-3 text-sm">
                <Badge variant="info">{t("edge.epochBadge", { epoch: st.purge_epoch })}</Badge>
                {st.last_purged_at && (
                  <span className="text-kumo-subtle">
                    {t("edge.lastPurged")} <Time value={st.last_purged_at} />
                  </span>
                )}
              </div>
              <div className="flex flex-col gap-2 sm:flex-row sm:items-end">
                <div className="flex-1">
                  <Input
                    label={t("edge.purgePrefixLabel")}
                    placeholder="/static/, https://app.example.com/api/public"
                    value={prefixes}
                    onChange={(e) => setPrefixes(e.target.value)}
                  />
                </div>
                <Button
                  size="sm"
                  disabled={splitCsv(prefixes).length === 0}
                  loading={purgePrefix.isPending}
                  onClick={() => purgePrefix.mutate()}
                >
                  {t("edge.purgePrefixButton")}
                </Button>
              </div>
            </div>
          )}
        </Async>
      </Section>

      <Section title={t("edge.cacheSnippetTitle")}>
        <Code lang="ts" code={snippet} />
      </Section>
    </div>
  );
}
