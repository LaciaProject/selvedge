import { Badge } from "@cloudflare/kumo/components/badge";
import { Banner } from "@cloudflare/kumo/components/banner";
import { Button } from "@cloudflare/kumo/components/button";
import { ClipboardText } from "@cloudflare/kumo/components/clipboard-text";
import { Code } from "@cloudflare/kumo/components/code";
import { Dialog } from "@cloudflare/kumo/components/dialog";
import { Input } from "@cloudflare/kumo/components/input";
import { Select } from "@cloudflare/kumo/components/select";
import { Switch } from "@cloudflare/kumo/components/switch";
import { Table } from "@cloudflare/kumo/components/table";
import { Text } from "@cloudflare/kumo/components/text";
import {
  CheckCircleIcon,
  FlaskIcon,
  KeyIcon,
  LockKeyIcon,
  PencilSimpleIcon,
  PlusIcon,
  ShieldCheckIcon,
  TrashIcon,
  WarningCircleIcon,
  XIcon,
} from "@phosphor-icons/react";
import { useQuery } from "@tanstack/react-query";
import { useSearch } from "@tanstack/react-router";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { ConfirmDelete, FormDialog } from "../components/dialogs";
import { UrlTabs } from "../components/TabbedPage";
import { Async, EmptyState, Mono, Page, Section, Time } from "../components/ui";
import { useAccountApi, useAccountQuery, useChange } from "../lib/hooks";
import { authConfigQuery } from "../lib/session";
import type {
  AccessApp,
  AccessDecision,
  AccessEvalOutcome,
  AccessJwk,
  AccessPolicy,
  AccessRule,
  AccessServiceToken,
  Domain,
  NewAccessServiceToken,
  Script,
} from "../lib/types";

const DURATION_OPTIONS = [
  { secs: 3600, labelKey: "access.durations.1h" },
  { secs: 21600, labelKey: "access.durations.6h" },
  { secs: 86400, labelKey: "access.durations.24h" },
  { secs: 604800, labelKey: "access.durations.7d" },
  { secs: 2592000, labelKey: "access.durations.30d" },
] as const;

type RuleKind =
  | "everyone"
  | "email"
  | "email_domain"
  | "group"
  | "ip"
  | "country"
  | "service_token"
  | "any_valid_service_token";

const RULE_KINDS: RuleKind[] = [
  "everyone",
  "email",
  "email_domain",
  "group",
  "ip",
  "country",
  "service_token",
  "any_valid_service_token",
];

function decisionVariant(d: AccessDecision): "success" | "error" | "info" | "warning" {
  switch (d) {
    case "allow":
      return "success";
    case "deny":
      return "error";
    case "bypass":
      return "info";
    case "non_identity":
      return "warning";
  }
}

function formatRule(rule: AccessRule, t: (k: string) => string, tokens: AccessServiceToken[]): string {
  if ("everyone" in rule) return t("access.ruleTypes.everyone");
  if ("any_valid_service_token" in rule) return t("access.ruleTypes.any_valid_service_token");
  if ("email" in rule) return `${t("access.ruleTypes.email")}: ${rule.email.email}`;
  if ("email_domain" in rule) return `${t("access.ruleTypes.email_domain")}: @${rule.email_domain.domain}`;
  if ("group" in rule) return `${t("access.ruleTypes.group")}: ${rule.group.name}`;
  if ("ip" in rule) return `${t("access.ruleTypes.ip")}: ${rule.ip.ip}`;
  if ("country" in rule) return `${t("access.ruleTypes.country")}: ${rule.country.country_code}`;
  const tok = tokens.find((x) => x.id === rule.service_token.token_id);
  return `${t("access.ruleTypes.service_token")}: ${tok?.name ?? rule.service_token.token_id}`;
}

function buildRule(kind: RuleKind, raw: string): AccessRule | null {
  const v = raw.trim();
  switch (kind) {
    case "everyone":
      return { everyone: {} };
    case "any_valid_service_token":
      return { any_valid_service_token: {} };
    case "email":
      return v.includes("@") ? { email: { email: v } } : null;
    case "email_domain": {
      const d = v.replace(/^@/, "");
      return d.includes(".") ? { email_domain: { domain: d } } : null;
    }
    case "group":
      return v ? { group: { name: v } } : null;
    case "ip":
      return v ? { ip: { ip: v } } : null;
    case "country":
      return /^[a-zA-Z]{2}$/.test(v) ? { country: { country_code: v.toUpperCase() } } : null;
    case "service_token":
      return v ? { service_token: { token_id: v } } : null;
  }
}

export function Access() {
  const { t } = useTranslation();
  const search = useSearch({ strict: false }) as { tab?: string };
  return (
    <Page title={t("access.title")} description={t("access.description")}>
      <UrlTabs
        current={search.tab}
        tabs={[
          { value: "apps", label: t("access.tabs.apps"), render: () => <AppsTab /> },
          { value: "tokens", label: t("access.tabs.tokens"), render: () => <TokensTab /> },
          { value: "certs", label: t("access.tabs.certs"), render: () => <CertsTab /> },
        ]}
      />
    </Page>
  );
}

function AppsTab() {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const apps = useAccountQuery<AccessApp[]>(["access-apps"], "/access/apps");
  const tokens = useAccountQuery<AccessServiceToken[]>(["access-tokens"], "/access/service_tokens");
  const [editingApp, setEditingApp] = useState<AccessApp | "new">();
  const [selectedAppId, setSelectedAppId] = useState<string>();
  const [testingApp, setTestingApp] = useState<AccessApp>();
  const [deletingApp, setDeletingApp] = useState<AccessApp>();
  const [editingPolicy, setEditingPolicy] = useState<{ app: AccessApp; policy: AccessPolicy | "new" }>();
  const [deletingPolicy, setDeletingPolicy] = useState<{ app: AccessApp; policy: AccessPolicy }>();

  const removeApp = useChange((id: string) => call(`/access/apps/${id}`, { method: "DELETE" }), {
    done: t("access.appDeleted"),
    invalidate: [["access-apps"]],
    silentError: true,
  });
  const removePolicy = useChange(
    ({ appId, policyId }: { appId: string; policyId: string }) =>
      call(`/access/apps/${appId}/policies/${policyId}`, { method: "DELETE" }),
    {
      done: t("access.policyDeleted"),
      invalidate: [["access-apps"]],
      silentError: true,
    },
  );

  const appList = apps.data ?? [];
  const selectedApp = appList.find((a) => a.id === selectedAppId) ?? appList[0];

  return (
    <div className="flex flex-col gap-6">
      <Section
        title={t("access.appsTitle")}
        description={t("access.appsHelp")}
        actions={
          <Button size="sm" icon={PlusIcon} onClick={() => setEditingApp("new")}>
            {t("access.addApp")}
          </Button>
        }
        flush
      >
        <Async
          query={apps}
          empty={(list) => list.length === 0}
          emptyState={
            <EmptyState
              icon={<LockKeyIcon size={32} />}
              title={t("access.noApps")}
              description={t("access.noAppsHelp")}
              action={
                <Button icon={PlusIcon} onClick={() => setEditingApp("new")}>
                  {t("access.addApp")}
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
                  <Table.Head>{t("access.domain")}</Table.Head>
                  <Table.Head>{t("common.status")}</Table.Head>
                  <Table.Head>{t("access.managePolicies")}</Table.Head>
                  <Table.Head />
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {list.map((app) => (
                  <Table.Row key={app.id}>
                    <Table.Cell className="font-medium">
                      <button
                        type="button"
                        className="text-left hover:text-kumo-brand"
                        onClick={() => setSelectedAppId(app.id)}
                      >
                        {app.name}
                      </button>
                    </Table.Cell>
                    <Table.Cell>
                      <Mono>{app.domain}</Mono>
                    </Table.Cell>
                    <Table.Cell>
                      <Badge variant={app.enabled ? "success" : "neutral"} appearance="dot">
                        {app.enabled ? t("access.active") : t("access.disabled")}
                      </Badge>
                    </Table.Cell>
                    <Table.Cell>
                      <Badge variant="neutral">{t("access.policiesCount", { count: app.policies.length })}</Badge>
                    </Table.Cell>
                    <Table.Cell className="w-px whitespace-nowrap">
                      <div className="flex items-center justify-end gap-1">
                        <Button
                          size="sm"
                          variant={selectedApp?.id === app.id ? "primary" : "secondary"}
                          onClick={() => setSelectedAppId(app.id)}
                        >
                          {t("access.managePolicies")}
                        </Button>
                        <Button
                          size="sm"
                          variant="secondary"
                          icon={FlaskIcon}
                          onClick={() => setTestingApp(app)}
                        >
                          {t("access.testPolicies")}
                        </Button>
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          aria-label={t("access.editApp")}
                          onClick={() => setEditingApp(app)}
                        >
                          <PencilSimpleIcon size={16} />
                        </Button>
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          aria-label={t("common.delete")}
                          onClick={() => setDeletingApp(app)}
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

      {selectedApp && (
        <Section
          title={t("access.policiesFor", { name: selectedApp.name })}
          description={t("access.policiesHelp")}
          actions={
            <Button
              size="sm"
              icon={PlusIcon}
              onClick={() => setEditingPolicy({ app: selectedApp, policy: "new" })}
            >
              {t("access.addPolicy")}
            </Button>
          }
          flush
        >
          <div className="border-b border-kumo-line px-4 py-3">
            <div className="flex flex-col gap-1">
              <Text variant="secondary" size="xs">
                {t("access.aud")}
              </Text>
              <ClipboardText text={selectedApp.aud} size="sm" />
            </div>
          </div>
          {selectedApp.policies.length === 0 ? (
            <EmptyState
              icon={<ShieldCheckIcon size={28} />}
              title={t("access.noPolicies")}
              description={t("access.noPoliciesHelp")}
              action={
                <Button
                  size="sm"
                  icon={PlusIcon}
                  onClick={() => setEditingPolicy({ app: selectedApp, policy: "new" })}
                >
                  {t("access.addPolicy")}
                </Button>
              }
            />
          ) : (
            <Table>
              <Table.Header>
                <Table.Row>
                  <Table.Head>{t("access.precedence")}</Table.Head>
                  <Table.Head>{t("access.policyName")}</Table.Head>
                  <Table.Head>{t("access.decision")}</Table.Head>
                  <Table.Head>{t("access.include")}</Table.Head>
                  <Table.Head />
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {selectedApp.policies.map((p) => (
                  <Table.Row key={p.id}>
                    <Table.Cell className="w-px tabular-nums text-kumo-subtle">{p.precedence}</Table.Cell>
                    <Table.Cell className="font-medium">{p.name}</Table.Cell>
                    <Table.Cell>
                      <Badge variant={decisionVariant(p.decision)}>
                        {t(`access.decisions.${p.decision}`)}
                      </Badge>
                    </Table.Cell>
                    <Table.Cell>
                      <div className="flex flex-wrap gap-1">
                        {p.include.map((r, i) => (
                          <Badge key={`in-${i}`} variant="neutral">
                            {formatRule(r, t, tokens.data ?? [])}
                          </Badge>
                        ))}
                        {p.require.map((r, i) => (
                          <Badge key={`req-${i}`} variant="info">
                            {formatRule(r, t, tokens.data ?? [])}
                          </Badge>
                        ))}
                        {p.exclude.map((r, i) => (
                          <Badge key={`ex-${i}`} variant="error">
                            {formatRule(r, t, tokens.data ?? [])}
                          </Badge>
                        ))}
                      </div>
                    </Table.Cell>
                    <Table.Cell className="w-px whitespace-nowrap text-right">
                      <div className="flex items-center justify-end gap-1">
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          aria-label={t("access.editPolicy")}
                          onClick={() => setEditingPolicy({ app: selectedApp, policy: p })}
                        >
                          <PencilSimpleIcon size={16} />
                        </Button>
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          aria-label={t("common.delete")}
                          onClick={() => setDeletingPolicy({ app: selectedApp, policy: p })}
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
        </Section>
      )}

      {editingApp && (
        <AppDialog
          initial={editingApp === "new" ? undefined : editingApp}
          onClose={() => setEditingApp(undefined)}
        />
      )}
      {editingPolicy && (
        <PolicyDialog
          app={editingPolicy.app}
          initial={editingPolicy.policy === "new" ? undefined : editingPolicy.policy}
          tokens={tokens.data ?? []}
          onClose={() => setEditingPolicy(undefined)}
        />
      )}
      {testingApp && (
        <PolicyTestDialog
          app={testingApp}
          tokens={tokens.data ?? []}
          onClose={() => setTestingApp(undefined)}
        />
      )}
      <ConfirmDelete
        open={deletingApp !== undefined}
        onOpenChange={(o) => !o && setDeletingApp(undefined)}
        kind={t("kinds.accessApp")}
        name={deletingApp?.name ?? ""}
        onConfirm={async () => {
          if (deletingApp) await removeApp.mutateAsync(deletingApp.id);
        }}
      />
      <ConfirmDelete
        open={deletingPolicy !== undefined}
        onOpenChange={(o) => !o && setDeletingPolicy(undefined)}
        kind={t("kinds.accessPolicy")}
        name={deletingPolicy?.policy.name ?? ""}
        onConfirm={async () => {
          if (deletingPolicy) {
            await removePolicy.mutateAsync({
              appId: deletingPolicy.app.id,
              policyId: deletingPolicy.policy.id,
            });
          }
        }}
      />
    </div>
  );
}

function AppDialog({ initial, onClose }: { initial?: AccessApp; onClose: () => void }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const config = useQuery(authConfigQuery).data;
  const scripts = useAccountQuery<Script[]>(["scripts"], "/workers/scripts");
  const subdomain = useAccountQuery<{ subdomain: string }>(["subdomain"], "/workers/subdomain");
  const domains = useAccountQuery<Domain[]>(["domains"], "/workers/domains");
  const [name, setName] = useState(initial?.name ?? "");
  const [domain, setDomain] = useState(initial?.domain ?? "");
  const [duration, setDuration] = useState(String(initial?.session_duration ?? 86400));
  const [enabled, setEnabled] = useState(initial?.enabled ?? true);

  const save = useChange(
    () =>
      call(initial ? `/access/apps/${initial.id}` : "/access/apps", {
        method: initial ? "PUT" : "POST",
        json: {
          name: name.trim(),
          domain: domain.trim(),
          session_duration: Number(duration) || 86400,
          enabled,
        },
      }),
    { done: t("access.appSaved"), invalidate: [["access-apps"]], silentError: true },
  );

  const suggestions: string[] = [];
  for (const d of domains.data ?? []) suggestions.push(d.hostname);
  if (subdomain.data && config?.workers_dev_zone) {
    for (const s of scripts.data ?? []) {
      suggestions.push(`${s.id}.${subdomain.data.subdomain}.${config.workers_dev_zone}`);
    }
  }

  const durationItems = Object.fromEntries(DURATION_OPTIONS.map((o) => [String(o.secs), t(o.labelKey)]));

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={initial ? t("access.editApp") : t("access.addApp")}
      description={t("access.domainHelp")}
      submitLabel={t("common.save")}
      disabled={!name.trim() || !domain.trim()}
      onSubmit={async () => {
        await save.mutateAsync();
      }}
    >
      <Input
        label={t("access.appName")}
        placeholder="Internal Admin"
        value={name}
        onChange={(e) => setName(e.target.value)}
        autoComplete="off"
      />
      <Input
        label={t("access.domain")}
        placeholder="admin.example.com"
        value={domain}
        onChange={(e) => setDomain(e.target.value)}
        autoComplete="off"
      />
      {suggestions.length > 0 && (
        <div className="flex flex-col gap-1.5">
          <Text variant="secondary" size="xs">
            {t("access.quickPick")}
          </Text>
          <div className="flex flex-wrap gap-1.5">
            {suggestions.slice(0, 6).map((h) => (
              <button
                key={h}
                type="button"
                onClick={() => {
                  setDomain(h);
                  if (!name.trim()) setName(h.split(".")[0]);
                }}
                className="rounded-md border border-kumo-line bg-kumo-canvas px-2 py-1 font-mono text-xs text-kumo-subtle transition-colors hover:border-kumo-brand hover:text-kumo-default"
              >
                {h}
              </button>
            ))}
          </div>
        </div>
      )}
      <Select
        label={t("access.sessionDuration")}
        value={duration}
        onValueChange={(v) => v && setDuration(String(v))}
        items={durationItems}
      >
        {DURATION_OPTIONS.map((o) => (
          <Select.Option key={o.secs} value={String(o.secs)}>
            {t(o.labelKey)}
          </Select.Option>
        ))}
      </Select>
      <Switch label={t("access.enabled")} checked={enabled} onClick={() => setEnabled((v) => !v)} />
    </FormDialog>
  );
}

function RuleSetEditor({
  title,
  help,
  rules,
  onChange,
  tokens,
}: {
  title: string;
  help: string;
  rules: AccessRule[];
  onChange: (next: AccessRule[]) => void;
  tokens: AccessServiceToken[];
}) {
  const { t } = useTranslation();
  const [kind, setKind] = useState<RuleKind>("email_domain");
  const [value, setValue] = useState("");
  const needsValue = kind !== "everyone" && kind !== "any_valid_service_token";

  const kindItems = Object.fromEntries(RULE_KINDS.map((k) => [k, t(`access.ruleTypes.${k}`)]));
  const tokenItems = Object.fromEntries(tokens.map((tok) => [tok.id, `${tok.name} (${tok.client_id})`]));

  const add = () => {
    const built = buildRule(kind, value);
    if (!built) return;
    onChange([...rules, built]);
    setValue("");
  };

  return (
    <div className="flex flex-col gap-2 rounded-lg border border-kumo-line bg-kumo-canvas p-3">
      <div className="flex flex-col gap-0.5">
        <span className="text-sm font-medium">{title}</span>
        <Text variant="secondary" size="xs">
          {help}
        </Text>
      </div>
      {rules.length > 0 && (
        <div className="flex flex-wrap gap-1.5">
          {rules.map((r, i) => (
            <span
              key={i}
              className="inline-flex items-center gap-1 rounded-full border border-kumo-line bg-kumo-base px-2.5 py-0.5 text-xs"
            >
              <span>{formatRule(r, t, tokens)}</span>
              <button
                type="button"
                aria-label={t("common.remove")}
                onClick={() => onChange(rules.filter((_, idx) => idx !== i))}
                className="text-kumo-subtle hover:text-kumo-default"
              >
                <XIcon size={12} />
              </button>
            </span>
          ))}
        </div>
      )}
      <div className="flex flex-wrap items-end gap-2">
        <div className="min-w-40 flex-1">
          <Select
            aria-label={title}
            value={kind}
            onValueChange={(v) => {
              if (!v) return;
              setKind(String(v) as RuleKind);
              setValue("");
            }}
            items={kindItems}
          >
            {RULE_KINDS.map((k) => (
              <Select.Option key={k} value={k}>
                {t(`access.ruleTypes.${k}`)}
              </Select.Option>
            ))}
          </Select>
        </div>
        {needsValue &&
          (kind === "service_token" && tokens.length > 0 ? (
            <div className="min-w-44 flex-1">
              <Select
                aria-label={t("access.ruleTypes.service_token")}
                value={value || null}
                placeholder={t("access.rulePlaceholders.service_token")}
                onValueChange={(v) => v && setValue(String(v))}
                items={tokenItems}
              >
                {tokens.map((tok) => (
                  <Select.Option key={tok.id} value={tok.id}>
                    {tok.name}
                  </Select.Option>
                ))}
              </Select>
            </div>
          ) : (
            <div className="min-w-40 flex-1">
              <Input
                aria-label={t(`access.ruleTypes.${kind}`)}
                placeholder={t(`access.rulePlaceholders.${kind}`)}
                value={value}
                onChange={(e) => setValue(e.target.value)}
                autoComplete="off"
              />
            </div>
          ))}
        <Button
          type="button"
          size="sm"
          variant="secondary"
          disabled={buildRule(kind, value) === null}
          onClick={add}
        >
          {t("access.addRule")}
        </Button>
      </div>
    </div>
  );
}

function PolicyDialog({
  app,
  initial,
  tokens,
  onClose,
}: {
  app: AccessApp;
  initial?: AccessPolicy;
  tokens: AccessServiceToken[];
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [name, setName] = useState(initial?.name ?? "");
  const [decision, setDecision] = useState<AccessDecision>(initial?.decision ?? "allow");
  const [precedence, setPrecedence] = useState(String(initial?.precedence ?? app.policies.length + 1));
  const [include, setInclude] = useState<AccessRule[]>(initial?.include ?? []);
  const [exclude, setExclude] = useState<AccessRule[]>(initial?.exclude ?? []);
  const [require, setRequire] = useState<AccessRule[]>(initial?.require ?? []);

  const save = useChange(
    () =>
      call(
        initial ? `/access/apps/${app.id}/policies/${initial.id}` : `/access/apps/${app.id}/policies`,
        {
          method: initial ? "PUT" : "POST",
          json: {
            name: name.trim(),
            decision,
            precedence: Number(precedence) || 1,
            include,
            exclude,
            require,
          },
        },
      ),
    { done: t("access.policySaved"), invalidate: [["access-apps"]], silentError: true },
  );

  const decisionItems: Record<AccessDecision, string> = {
    allow: t("access.decisions.allow"),
    deny: t("access.decisions.deny"),
    bypass: t("access.decisions.bypass"),
    non_identity: t("access.decisions.non_identity"),
  };

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={initial ? t("access.editPolicy") : t("access.addPolicy")}
      submitLabel={t("common.save")}
      disabled={!name.trim() || include.length === 0}
      onSubmit={async () => {
        await save.mutateAsync();
      }}
    >
      <Input
        label={t("access.policyName")}
        placeholder="Company team"
        value={name}
        onChange={(e) => setName(e.target.value)}
        autoComplete="off"
      />
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <Select
          label={t("access.decision")}
          value={decision}
          onValueChange={(v) => v && setDecision(String(v) as AccessDecision)}
          items={decisionItems}
        >
          {(Object.keys(decisionItems) as AccessDecision[]).map((k) => (
            <Select.Option key={k} value={k}>
              {decisionItems[k]}
            </Select.Option>
          ))}
        </Select>
        <Input
          label={t("access.precedence")}
          type="number"
          min={1}
          value={precedence}
          onChange={(e) => setPrecedence(e.target.value)}
        />
      </div>
      <RuleSetEditor
        title={t("access.include")}
        help={t("access.includeHelp")}
        rules={include}
        onChange={setInclude}
        tokens={tokens}
      />
      <RuleSetEditor
        title={t("access.require")}
        help={t("access.requireHelp")}
        rules={require}
        onChange={setRequire}
        tokens={tokens}
      />
      <RuleSetEditor
        title={t("access.exclude")}
        help={t("access.excludeHelp")}
        rules={exclude}
        onChange={setExclude}
        tokens={tokens}
      />
    </FormDialog>
  );
}

function PolicyTestDialog({
  app,
  tokens,
  onClose,
}: {
  app: AccessApp;
  tokens: AccessServiceToken[];
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [email, setEmail] = useState("");
  const [groups, setGroups] = useState("");
  const [ip, setIp] = useState("");
  const [country, setCountry] = useState("");
  const [tokenId, setTokenId] = useState("__none__");
  const [result, setResult] = useState<AccessEvalOutcome>();
  const [busy, setBusy] = useState(false);

  const run = async () => {
    setBusy(true);
    try {
      const res = await call<AccessEvalOutcome>(`/access/apps/${app.id}/test`, {
        method: "POST",
        json: {
          email: email.trim() || undefined,
          groups: groups
            .split(",")
            .map((g) => g.trim())
            .filter(Boolean),
          ip: ip.trim() || undefined,
          country: country.trim() || undefined,
          service_token_id: tokenId !== "__none__" ? tokenId : undefined,
        },
      });
      setResult(res);
    } finally {
      setBusy(false);
    }
  };

  const tokenItems = {
    __none__: t("access.testNone"),
    ...Object.fromEntries(tokens.map((tok) => [tok.id, tok.name])),
  };

  const renderOutcome = (o: AccessEvalOutcome) => {
    switch (o.outcome) {
      case "bypass":
        return (
          <Banner
            variant="default"
            icon={<CheckCircleIcon weight="fill" />}
            description={t("access.outcomes.bypass", { policy: o.policy_name })}
          />
        );
      case "allow_user":
        return (
          <Banner
            variant="default"
            icon={<CheckCircleIcon weight="fill" />}
            description={t("access.outcomes.allow_user", { policy: o.policy_name })}
          />
        );
      case "allow_service_token":
        return (
          <Banner
            variant="default"
            icon={<CheckCircleIcon weight="fill" />}
            description={t("access.outcomes.allow_service_token", { policy: o.policy_name })}
          />
        );
      case "deny":
        return (
          <Banner
            variant="error"
            icon={<WarningCircleIcon weight="fill" />}
            description={t("access.outcomes.deny", { reason: o.reason })}
          />
        );
      case "unauthenticated":
        return (
          <Banner
            variant="alert"
            icon={<WarningCircleIcon weight="fill" />}
            description={t("access.outcomes.unauthenticated")}
          />
        );
    }
  };

  return (
    <Dialog.Root open onOpenChange={(o) => !o && onClose()}>
      <Dialog size="base" className="flex flex-col gap-4 p-6">
        <div className="flex flex-col gap-1">
          <Dialog.Title className="text-lg font-semibold">
            {t("access.testTitle", { name: app.name })}
          </Dialog.Title>
          <Dialog.Description className="text-sm text-kumo-subtle">{t("access.testHelp")}</Dialog.Description>
        </div>
        <div className="flex flex-col gap-3">
          <Input label={t("access.testEmail")} placeholder="alice@example.com" value={email} onChange={(e) => setEmail(e.target.value)} />
          <Input label={t("access.testGroups")} placeholder="engineering, ops" value={groups} onChange={(e) => setGroups(e.target.value)} />
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <Input label={t("access.testIp")} placeholder="203.0.113.10" value={ip} onChange={(e) => setIp(e.target.value)} />
            <Input label={t("access.testCountry")} placeholder="US" value={country} onChange={(e) => setCountry(e.target.value)} />
          </div>
          {tokens.length > 0 && (
            <Select
              label={t("access.testServiceToken")}
              value={tokenId}
              onValueChange={(v) => v && setTokenId(String(v))}
              items={tokenItems}
            >
              <Select.Option value="__none__">{t("access.testNone")}</Select.Option>
              {tokens.map((tok) => (
                <Select.Option key={tok.id} value={tok.id}>
                  {tok.name}
                </Select.Option>
              ))}
            </Select>
          )}
          {result && renderOutcome(result)}
        </div>
        <div className="flex justify-end gap-2 pt-2">
          <Button variant="secondary" onClick={onClose}>
            {t("common.close")}
          </Button>
          <Button icon={FlaskIcon} loading={busy} onClick={run}>
            {t("access.testRun")}
          </Button>
        </div>
      </Dialog>
    </Dialog.Root>
  );
}

function TokensTab() {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const tokens = useAccountQuery<AccessServiceToken[]>(["access-tokens"], "/access/service_tokens");
  const [creating, setCreating] = useState(false);
  const [created, setCreated] = useState<NewAccessServiceToken>();
  const [revoking, setRevoking] = useState<AccessServiceToken>();

  const revoke = useChange((id: string) => call(`/access/service_tokens/${id}`, { method: "DELETE" }), {
    done: t("access.tokenDeleted"),
    invalidate: [["access-tokens"]],
    silentError: true,
  });

  return (
    <div className="flex flex-col gap-6">
      <Section
        title={t("access.tokensTitle")}
        description={t("access.tokensHelp")}
        actions={
          <Button size="sm" icon={PlusIcon} onClick={() => setCreating(true)}>
            {t("access.createToken")}
          </Button>
        }
        flush
      >
        <Async
          query={tokens}
          empty={(list) => list.length === 0}
          emptyState={
            <EmptyState
              icon={<KeyIcon size={32} />}
              title={t("access.noTokens")}
              description={t("access.noTokensHelp")}
              action={
                <Button icon={PlusIcon} onClick={() => setCreating(true)}>
                  {t("access.createToken")}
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
                  <Table.Head>{t("access.clientId")}</Table.Head>
                  <Table.Head>{t("access.lastSeen")}</Table.Head>
                  <Table.Head>{t("access.expires")}</Table.Head>
                  <Table.Head />
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {list.map((tok) => (
                  <Table.Row key={tok.id}>
                    <Table.Cell className="font-medium">{tok.name}</Table.Cell>
                    <Table.Cell>
                      <Mono>{tok.client_id}</Mono>
                    </Table.Cell>
                    <Table.Cell className="text-kumo-subtle">
                      <Time value={tok.last_seen_at} />
                    </Table.Cell>
                    <Table.Cell className="text-kumo-subtle">
                      {tok.expires_at ? <Time value={tok.expires_at} absolute /> : t("access.neverExpires")}
                    </Table.Cell>
                    <Table.Cell className="w-px text-right whitespace-nowrap">
                      <Button
                        size="sm"
                        variant="ghost"
                        shape="square"
                        aria-label={t("common.delete")}
                        onClick={() => setRevoking(tok)}
                      >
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

      {creating && (
        <CreateTokenDialog
          onClose={() => setCreating(false)}
          onCreated={(tok) => {
            setCreating(false);
            setCreated(tok);
          }}
        />
      )}

      {created && (
        <Dialog.Root open onOpenChange={(o) => !o && setCreated(undefined)}>
          <Dialog size="base" className="flex flex-col gap-4 p-6">
            <Dialog.Title className="text-lg font-semibold">{created.name}</Dialog.Title>
            <Banner variant="alert" description={t("access.secretOnce")} />
            <div className="flex flex-col gap-3">
              <div className="flex flex-col gap-1">
                <Text variant="secondary" size="xs">
                  {t("access.clientId")}
                </Text>
                <ClipboardText text={created.client_id} size="base" />
              </div>
              <div className="flex flex-col gap-1">
                <Text variant="secondary" size="xs">
                  {t("access.clientSecret")}
                </Text>
                <ClipboardText text={created.client_secret} size="base" />
              </div>
              <div className="flex flex-col gap-1">
                <Text variant="secondary" size="xs">
                  {t("access.curlExample")}
                </Text>
                <Code
                  lang="bash"
                  code={`curl -H "CF-Access-Client-Id: ${created.client_id}" \\\n     -H "CF-Access-Client-Secret: ${created.client_secret}" \\\n     https://<protected-domain>/`}
                />
              </div>
            </div>
            <div className="flex justify-end pt-2">
              <Button onClick={() => setCreated(undefined)}>{t("common.close")}</Button>
            </div>
          </Dialog>
        </Dialog.Root>
      )}

      <ConfirmDelete
        open={revoking !== undefined}
        onOpenChange={(o) => !o && setRevoking(undefined)}
        kind={t("kinds.accessServiceToken")}
        name={revoking?.name ?? ""}
        onConfirm={async () => {
          if (revoking) await revoke.mutateAsync(revoking.id);
        }}
      />
    </div>
  );
}

function CreateTokenDialog({
  onClose,
  onCreated,
}: {
  onClose: () => void;
  onCreated: (tok: NewAccessServiceToken) => void;
}) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [name, setName] = useState("");
  const [days, setDays] = useState("");
  const create = useChange(
    () =>
      call<NewAccessServiceToken>("/access/service_tokens", {
        method: "POST",
        json: {
          name: name.trim(),
          expires_in_days: days.trim() ? Number(days.trim()) : undefined,
        },
      }),
    { done: t("access.tokenCreated"), invalidate: [["access-tokens"]], silentError: true },
  );

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={t("access.createToken")}
      submitLabel={t("common.create")}
      disabled={!name.trim() || (days.trim() !== "" && (!/^\d+$/.test(days.trim()) || Number(days) <= 0))}
      onSubmit={async () => {
        const res = await create.mutateAsync();
        onCreated(res);
      }}
    >
      <Input label={t("common.name")} placeholder="ci-pipeline" value={name} onChange={(e) => setName(e.target.value)} autoComplete="off" />
      <Input
        label={t("access.expiresInDays")}
        placeholder={t("access.expiresPlaceholder")}
        type="number"
        min={1}
        max={3650}
        value={days}
        onChange={(e) => setDays(e.target.value)}
      />
    </FormDialog>
  );
}

function CertsTab() {
  const { t } = useTranslation();
  const certs = useAccountQuery<{ keys: AccessJwk[] }>(["access-certs"], "/access/certs");
  const snippet = `export default {
  async fetch(request) {
    const email = request.headers.get("Cf-Access-Authenticated-User-Email");
    const jwt = request.headers.get("Cf-Access-Jwt-Assertion");
    // Public JWKS is served on the same host at /cdn-cgi/access/certs (alg: EdDSA)
    return Response.json({ email, hasJwt: Boolean(jwt) });
  },
};`;

  return (
    <div className="flex flex-col gap-6">
      <Section title={t("access.certsTitle")} description={t("access.certsHelp")} flush>
        <Async query={certs}>
          {(data) => (
            <Table>
              <Table.Header>
                <Table.Row>
                  <Table.Head>{t("access.keyId")}</Table.Head>
                  <Table.Head>{t("access.algorithm")}</Table.Head>
                  <Table.Head>{t("access.publicKey")}</Table.Head>
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {data.keys.map((k) => (
                  <Table.Row key={k.kid}>
                    <Table.Cell>
                      <Mono>{k.kid}</Mono>
                    </Table.Cell>
                    <Table.Cell>
                      <Badge variant="neutral">{k.alg}</Badge>
                    </Table.Cell>
                    <Table.Cell>
                      <ClipboardText text={k.x} size="sm" />
                    </Table.Cell>
                  </Table.Row>
                ))}
              </Table.Body>
            </Table>
          )}
        </Async>
      </Section>

      <Section title={t("access.workerSnippet")}>
        <Code lang="ts" code={snippet} />
      </Section>
    </div>
  );
}
