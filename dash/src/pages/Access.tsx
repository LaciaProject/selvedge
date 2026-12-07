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
  ArrowDownIcon,
  ArrowSquareOutIcon,
  ArrowsClockwiseIcon,
  ArrowUpIcon,
  CheckCircleIcon,
  FlaskIcon,
  IdentificationCardIcon,
  KeyIcon,
  LinkIcon,
  LockKeyIcon,
  PencilSimpleIcon,
  PlusIcon,
  ShieldCheckIcon,
  TrashIcon,
  UsersThreeIcon,
  WarningCircleIcon,
  XIcon,
} from "@phosphor-icons/react";
import { useQuery } from "@tanstack/react-query";
import { useNavigate, useSearch } from "@tanstack/react-router";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { ConfirmDelete, FormDialog } from "../components/dialogs";
import { UrlTabs } from "../components/TabbedPage";
import { Async, EmptyState, KpiCard, Mono, Page, SearchField, Section, Time } from "../components/ui";
import { useAccountApi, useAccountQuery, useChange } from "../lib/hooks";
import { authConfigQuery } from "../lib/session";
import type {
  AccessApp,
  AccessAuthLog,
  AccessDecision,
  AccessEvalOutcome,
  AccessGroup,
  AccessIdentityProvider,
  AccessIdpType,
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

const IDP_TYPES: AccessIdpType[] = ["oidc", "oauth2", "github", "google"];
const SAME_SITE_OPTIONS = ["lax", "strict", "none"] as const;

type RuleKind =
  | "everyone"
  | "email"
  | "email_domain"
  | "group"
  | "access_group"
  | "login_method"
  | "ip"
  | "country"
  | "service_token"
  | "any_valid_service_token";

const RULE_KINDS: RuleKind[] = [
  "everyone",
  "email",
  "email_domain",
  "group",
  "access_group",
  "login_method",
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

function formatDuration(secs: number | null | undefined, t: (k: string) => string): string {
  if (!secs) return t("access.inheritAppDuration");
  const match = DURATION_OPTIONS.find((o) => o.secs === secs);
  if (match) return t(match.labelKey);
  return `${secs}s`;
}

function formatRule(
  rule: AccessRule,
  t: (k: string) => string,
  tokens: AccessServiceToken[],
  groups: AccessGroup[],
  idps: AccessIdentityProvider[],
): string {
  if ("everyone" in rule) return t("access.ruleTypes.everyone");
  if ("any_valid_service_token" in rule) return t("access.ruleTypes.any_valid_service_token");
  if ("email" in rule) return `${t("access.ruleTypes.email")}: ${rule.email.email}`;
  if ("email_domain" in rule) return `${t("access.ruleTypes.email_domain")}: @${rule.email_domain.domain}`;
  if ("group" in rule) return `${t("access.ruleTypes.group")}: ${rule.group.name}`;
  if ("access_group" in rule) {
    const g = groups.find((x) => x.id === rule.access_group.id);
    return `${t("access.ruleTypes.access_group")}: ${g?.name ?? rule.access_group.id}`;
  }
  if ("login_method" in rule) {
    const label =
      rule.login_method.id === "platform"
        ? t("access.platformSso")
        : (idps.find((x) => x.id === rule.login_method.id)?.name ?? rule.login_method.id);
    return `${t("access.ruleTypes.login_method")}: ${label}`;
  }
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
    case "access_group":
      return v ? { access_group: { id: v } } : null;
    case "login_method":
      return v ? { login_method: { id: v } } : null;
    case "ip":
      return v ? { ip: { ip: v } } : null;
    case "country":
      return /^[a-zA-Z]{2}$/.test(v) ? { country: { country_code: v.toUpperCase() } } : null;
    case "service_token":
      return v ? { service_token: { token_id: v } } : null;
  }
}

function RuleBadges({
  include,
  require,
  exclude,
  tokens,
  groups,
  idps,
}: {
  include: AccessRule[];
  require: AccessRule[];
  exclude: AccessRule[];
  tokens: AccessServiceToken[];
  groups: AccessGroup[];
  idps: AccessIdentityProvider[];
}) {
  const { t } = useTranslation();
  return (
    <div className="flex flex-wrap gap-1">
      {include.map((r, i) => (
        <Badge key={`in-${i}`} variant="neutral">
          {formatRule(r, t, tokens, groups, idps)}
        </Badge>
      ))}
      {require.map((r, i) => (
        <Badge key={`req-${i}`} variant="info">
          {formatRule(r, t, tokens, groups, idps)}
        </Badge>
      ))}
      {exclude.map((r, i) => (
        <Badge key={`ex-${i}`} variant="error">
          {formatRule(r, t, tokens, groups, idps)}
        </Badge>
      ))}
    </div>
  );
}

export function Access() {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const search = useSearch({ strict: false }) as { tab?: string };
  const currentTab = search.tab ?? "apps";
  const apps = useAccountQuery<AccessApp[]>(["access-apps"], "/access/apps");
  const policies = useAccountQuery<AccessPolicy[]>(["access-policies"], "/access/policies");
  const groups = useAccountQuery<AccessGroup[]>(["access-groups"], "/access/groups");
  const idps = useAccountQuery<AccessIdentityProvider[]>(["access-idps"], "/access/identity_providers");

  const jumpTab = (tab: string) =>
    navigate({ to: ".", search: (s: Record<string, unknown>) => ({ ...s, tab }), replace: true });

  return (
    <Page
      title={t("access.title")}
      description={t("access.description")}
      actions={
        <Button
          size="sm"
          variant="secondary"
          icon={ArrowSquareOutIcon}
          onClick={() => window.open("/auth/access/launcher", "_blank", "noopener,noreferrer")}
        >
          {t("access.openLauncher")}
        </Button>
      }
    >
      <div className="grid grid-cols-2 gap-3 lg:grid-cols-4">
        <KpiCard
          label={t("access.tabs.apps")}
          value={apps.data?.length ?? "—"}
          icon={<LockKeyIcon size={16} />}
          active={currentTab === "apps"}
          onClick={() => jumpTab("apps")}
        />
        <KpiCard
          label={t("access.tabs.policies")}
          value={policies.data?.length ?? "—"}
          icon={<ShieldCheckIcon size={16} />}
          active={currentTab === "policies"}
          onClick={() => jumpTab("policies")}
        />
        <KpiCard
          label={t("access.tabs.groups")}
          value={groups.data?.length ?? "—"}
          icon={<UsersThreeIcon size={16} />}
          active={currentTab === "groups"}
          onClick={() => jumpTab("groups")}
        />
        <KpiCard
          label={t("access.tabs.idps")}
          value={idps.data?.length ?? "—"}
          icon={<IdentificationCardIcon size={16} />}
          active={currentTab === "idps"}
          onClick={() => jumpTab("idps")}
        />
      </div>
      <UrlTabs
        current={search.tab}
        tabs={[
          { value: "apps", label: t("access.tabs.apps"), render: () => <AppsTab /> },
          { value: "policies", label: t("access.tabs.policies"), render: () => <PoliciesTab /> },
          { value: "groups", label: t("access.tabs.groups"), render: () => <GroupsTab /> },
          { value: "idps", label: t("access.tabs.idps"), render: () => <IdpsTab /> },
          { value: "tokens", label: t("access.tabs.tokens"), render: () => <TokensTab /> },
          { value: "logs", label: t("access.tabs.logs"), render: () => <AuthLogsTab /> },
          { value: "certs", label: t("access.tabs.certs"), render: () => <CertsTab /> },
        ]}
      />
    </Page>
  );
}

// ---- Tab 1: Applications ----

function AppsTab() {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const apps = useAccountQuery<AccessApp[]>(["access-apps"], "/access/apps");
  const libraryPolicies = useAccountQuery<AccessPolicy[]>(["access-policies"], "/access/policies");
  const groups = useAccountQuery<AccessGroup[]>(["access-groups"], "/access/groups");
  const idps = useAccountQuery<AccessIdentityProvider[]>(["access-idps"], "/access/identity_providers");
  const tokens = useAccountQuery<AccessServiceToken[]>(["access-tokens"], "/access/service_tokens");

  const [editingApp, setEditingApp] = useState<AccessApp | "new">();
  const [selectedAppId, setSelectedAppId] = useState<string>();
  const [testingApp, setTestingApp] = useState<AccessApp>();
  const [deletingApp, setDeletingApp] = useState<AccessApp>();
  const [attachingApp, setAttachingApp] = useState<AccessApp>();
  const [editingPolicy, setEditingPolicy] = useState<{ app: AccessApp; policy: AccessPolicy | "new" }>();
  const [filter, setFilter] = useState("");

  const removeApp = useChange((id: string) => call(`/access/apps/${id}`, { method: "DELETE" }), {
    done: t("access.appDeleted"),
    invalidate: [["access-apps"], ["access-policies"]],
    silentError: true,
  });

  const detachPolicy = useChange(
    ({ appId, policyId }: { appId: string; policyId: string }) =>
      call(`/access/apps/${appId}/policies/${policyId}`, { method: "DELETE" }),
    {
      done: t("access.policyDetached"),
      invalidate: [["access-apps"], ["access-policies"]],
      silentError: true,
    },
  );

  const reorderPolicies = useChange(
    ({ appId, orderedIds }: { appId: string; orderedIds: string[] }) =>
      call(`/access/apps/${appId}/policies`, {
        method: "PUT",
        json: { policies: orderedIds.map((id, i) => ({ id, precedence: i + 1 })) },
      }),
    {
      done: t("access.policiesAttached"),
      invalidate: [["access-apps"], ["access-policies"]],
      silentError: true,
    },
  );

  const appList = apps.data ?? [];
  const q = filter.trim().toLowerCase();
  const filteredApps = q
    ? appList.filter(
        (a) =>
          a.name.toLowerCase().includes(q) ||
          a.domain.toLowerCase().includes(q) ||
          (a.self_hosted_domains ?? []).some((d) => d.toLowerCase().includes(q)),
      )
    : appList;
  const selectedApp = appList.find((a) => a.id === selectedAppId) ?? filteredApps[0] ?? appList[0];
  const idpList = idps.data ?? [];
  const groupList = groups.data ?? [];
  const tokenList = tokens.data ?? [];

  const movePolicy = (app: AccessApp, index: number, delta: -1 | 1) => {
    const next = [...app.policies];
    const target = index + delta;
    if (target < 0 || target >= next.length) return;
    [next[index], next[target]] = [next[target], next[index]];
    reorderPolicies.mutate({ appId: app.id, orderedIds: next.map((p) => p.id) });
  };

  return (
    <div className="flex flex-col gap-6">
      <Section
        title={t("access.appsTitle")}
        description={t("access.appsHelp")}
        count={appList.length}
        toolbar={
          appList.length > 0 ? (
            <SearchField value={filter} onChange={setFilter} placeholder={t("access.filterApps")} />
          ) : undefined
        }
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
          {() =>
            filteredApps.length === 0 ? (
              <EmptyState title={t("common.noMatches")} />
            ) : (
              <Table>
                <Table.Header>
                  <Table.Row>
                    <Table.Head>{t("common.name")}</Table.Head>
                    <Table.Head>{t("access.domain")}</Table.Head>
                    <Table.Head>{t("access.tabs.idps")}</Table.Head>
                    <Table.Head>{t("common.status")}</Table.Head>
                    <Table.Head>{t("access.managePolicies")}</Table.Head>
                    <Table.Head />
                  </Table.Row>
                </Table.Header>
                <Table.Body>
                  {filteredApps.map((app) => {
                    const extraCount = app.self_hosted_domains?.length ?? 0;
                    const allowedCount = app.allowed_idps?.length ?? 0;
                    const isSelected = selectedApp?.id === app.id;
                    return (
                      <Table.Row key={app.id} className={isSelected ? "bg-kumo-brand/5" : undefined}>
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
                        <div className="flex flex-wrap items-center gap-1.5">
                          <Mono>{app.domain}</Mono>
                          {extraCount > 0 && (
                            <Badge variant="neutral">
                              {t("access.extraDomainsCount", { count: extraCount })}
                            </Badge>
                          )}
                        </div>
                      </Table.Cell>
                      <Table.Cell>
                        <Badge variant="neutral">
                          {allowedCount === 0
                            ? t("access.allIdps")
                            : t("access.idpsCount", { count: allowedCount })}
                        </Badge>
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
                    );
                  })}
                </Table.Body>
              </Table>
            )
          }
        </Async>
      </Section>

      {selectedApp && (
        <Section
          title={t("access.policiesFor", { name: selectedApp.name })}
          description={t("access.policiesHelp")}
          actions={
            <div className="flex flex-wrap items-center gap-2">
              <Button
                size="sm"
                variant="secondary"
                icon={LinkIcon}
                onClick={() => setAttachingApp(selectedApp)}
              >
                {t("access.attachPolicy")}
              </Button>
              <Button
                size="sm"
                icon={PlusIcon}
                onClick={() => setEditingPolicy({ app: selectedApp, policy: "new" })}
              >
                {t("access.createAndAttachPolicy")}
              </Button>
            </div>
          }
          flush
        >
          <div className="flex flex-col gap-3 border-b border-kumo-line px-4 py-3">
            <div className="flex flex-col gap-1">
              <Text variant="secondary" size="xs">
                {t("access.aud")}
              </Text>
              <ClipboardText text={selectedApp.aud} size="sm" />
            </div>
            {(selectedApp.self_hosted_domains?.length ?? 0) > 0 && (
              <div className="flex flex-wrap items-center gap-1.5">
                <Text variant="secondary" size="xs">
                  {t("access.extraDomains")}
                </Text>
                {selectedApp.self_hosted_domains?.map((d) => (
                  <Badge key={d} variant="neutral">
                    <Mono>{d}</Mono>
                  </Badge>
                ))}
              </div>
            )}
          </div>
          {selectedApp.policies.length === 0 ? (
            <EmptyState
              icon={<ShieldCheckIcon size={28} />}
              title={t("access.noPolicies")}
              description={t("access.noPoliciesHelp")}
              action={
                <div className="flex flex-wrap justify-center gap-2">
                  {(libraryPolicies.data?.length ?? 0) > 0 && (
                    <Button
                      size="sm"
                      variant="secondary"
                      icon={LinkIcon}
                      onClick={() => setAttachingApp(selectedApp)}
                    >
                      {t("access.attachPolicy")}
                    </Button>
                  )}
                  <Button
                    size="sm"
                    icon={PlusIcon}
                    onClick={() => setEditingPolicy({ app: selectedApp, policy: "new" })}
                  >
                    {t("access.createAndAttachPolicy")}
                  </Button>
                </div>
              }
            />
          ) : (
            <Table>
              <Table.Header>
                <Table.Row>
                  <Table.Head>{t("access.precedence")}</Table.Head>
                  <Table.Head>{t("access.policyName")}</Table.Head>
                  <Table.Head>{t("access.decision")}</Table.Head>
                  <Table.Head>{t("access.rules")}</Table.Head>
                  <Table.Head />
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {selectedApp.policies.map((p, idx) => (
                  <Table.Row key={p.id}>
                    <Table.Cell className="w-px tabular-nums text-kumo-subtle">{p.precedence}</Table.Cell>
                    <Table.Cell className="font-medium">{p.name}</Table.Cell>
                    <Table.Cell>
                      <Badge variant={decisionVariant(p.decision)}>
                        {t(`access.decisions.${p.decision}`)}
                      </Badge>
                    </Table.Cell>
                    <Table.Cell>
                      <RuleBadges
                        include={p.include}
                        require={p.require}
                        exclude={p.exclude}
                        tokens={tokenList}
                        groups={groupList}
                        idps={idpList}
                      />
                    </Table.Cell>
                    <Table.Cell className="w-px whitespace-nowrap text-right">
                      <div className="flex items-center justify-end gap-1">
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          aria-label={t("access.moveUp")}
                          disabled={idx === 0 || reorderPolicies.isPending}
                          onClick={() => movePolicy(selectedApp, idx, -1)}
                        >
                          <ArrowUpIcon size={14} />
                        </Button>
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          aria-label={t("access.moveDown")}
                          disabled={idx === selectedApp.policies.length - 1 || reorderPolicies.isPending}
                          onClick={() => movePolicy(selectedApp, idx, 1)}
                        >
                          <ArrowDownIcon size={14} />
                        </Button>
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
                          onClick={() => detachPolicy.mutate({ appId: selectedApp.id, policyId: p.id })}
                        >
                          {t("access.detach")}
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
          idps={idpList}
          onClose={() => setEditingApp(undefined)}
        />
      )}
      {attachingApp && (
        <AttachPoliciesDialog
          app={attachingApp}
          libraryPolicies={libraryPolicies.data ?? []}
          onClose={() => setAttachingApp(undefined)}
        />
      )}
      {editingPolicy && (
        <PolicyDialog
          app={editingPolicy.app}
          initial={editingPolicy.policy === "new" ? undefined : editingPolicy.policy}
          tokens={tokenList}
          groups={groupList}
          idps={idpList}
          onClose={() => setEditingPolicy(undefined)}
        />
      )}
      {testingApp && (
        <PolicyTestDialog
          app={testingApp}
          tokens={tokenList}
          idps={idpList}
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
    </div>
  );
}

function AppDialog({
  initial,
  idps,
  onClose,
}: {
  initial?: AccessApp;
  idps: AccessIdentityProvider[];
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const config = useQuery(authConfigQuery).data;
  const scripts = useAccountQuery<Script[]>(["scripts"], "/workers/scripts");
  const subdomain = useAccountQuery<{ subdomain: string }>(["subdomain"], "/workers/subdomain");
  const domains = useAccountQuery<Domain[]>(["domains"], "/workers/domains");

  const [name, setName] = useState(initial?.name ?? "");
  const [domain, setDomain] = useState(initial?.domain ?? "");
  const [extraDomains, setExtraDomains] = useState((initial?.self_hosted_domains ?? []).join(", "));
  const [duration, setDuration] = useState(String(initial?.session_duration ?? 86400));
  const [enabled, setEnabled] = useState(initial?.enabled ?? true);
  const [allowedIdps, setAllowedIdps] = useState<string[]>(initial?.allowed_idps ?? []);
  const [autoRedirect, setAutoRedirect] = useState(initial?.auto_redirect_to_identity ?? false);
  const [httpOnly, setHttpOnly] = useState(initial?.http_only_cookie_attribute ?? true);
  const [appLauncherVisible, setAppLauncherVisible] = useState(initial?.app_launcher_visible ?? true);
  const [sameSite, setSameSite] = useState<"lax" | "strict" | "none">(
    initial?.same_site_cookie_attribute ?? "lax",
  );

  const save = useChange(
    () =>
      call(initial ? `/access/apps/${initial.id}` : "/access/apps", {
        method: initial ? "PUT" : "POST",
        json: {
          name: name.trim(),
          domain: domain.trim(),
          self_hosted_domains: extraDomains
            .split(/[,\n]/)
            .map((s) => s.trim())
            .filter(Boolean),
          session_duration: Number(duration) || 86400,
          enabled,
          allowed_idps: allowedIdps,
          auto_redirect_to_identity: autoRedirect,
          http_only_cookie_attribute: httpOnly,
          same_site_cookie_attribute: sameSite,
          app_launcher_visible: appLauncherVisible,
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
  const sameSiteItems = Object.fromEntries(SAME_SITE_OPTIONS.map((s) => [s, t(`access.sameSite.${s}`)]));

  const idpOptions = [
    ...(config?.oidc ? [{ id: "platform", name: `${config.oidc.name} (${t("access.platformSso")})` }] : []),
    ...idps.filter((p) => p.enabled).map((p) => ({ id: p.id, name: `${p.name} (${t(`access.idpTypes.${p.type}`)})` })),
  ];

  const toggleIdp = (id: string) => {
    setAllowedIdps((prev) => (prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id]));
  };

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
      <Input
        label={t("access.extraDomains")}
        description={t("access.extraDomainsHelp")}
        placeholder="portal.example.com, admin.example.com/v2"
        value={extraDomains}
        onChange={(e) => setExtraDomains(e.target.value)}
        autoComplete="off"
      />
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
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
        <Select
          label={t("access.sameSiteCookie")}
          value={sameSite}
          onValueChange={(v) => v && setSameSite(String(v) as "lax" | "strict" | "none")}
          items={sameSiteItems}
        >
          {SAME_SITE_OPTIONS.map((s) => (
            <Select.Option key={s} value={s}>
              {t(`access.sameSite.${s}`)}
            </Select.Option>
          ))}
        </Select>
      </div>
      {idpOptions.length > 0 && (
        <div className="flex flex-col gap-2 rounded-lg border border-kumo-line bg-kumo-canvas p-3">
          <span className="text-sm font-medium">{t("access.allowedIdps")}</span>
          <Text variant="secondary" size="xs">
            {t("access.allowedIdpsHelp")}
          </Text>
          <div className="flex flex-wrap gap-1.5 pt-1">
            {idpOptions.map((opt) => {
              const selected = allowedIdps.includes(opt.id);
              return (
                <button
                  key={opt.id}
                  type="button"
                  onClick={() => toggleIdp(opt.id)}
                  className={
                    selected
                      ? "rounded-full border border-kumo-brand bg-kumo-brand/10 px-2.5 py-1 text-xs font-medium text-kumo-brand"
                      : "rounded-full border border-kumo-line bg-kumo-base px-2.5 py-1 text-xs text-kumo-subtle hover:border-kumo-brand"
                  }
                >
                  {opt.name}
                </button>
              );
            })}
          </div>
        </div>
      )}
      <div className="flex flex-col gap-2.5">
        <Switch label={t("access.enabled")} checked={enabled} onClick={() => setEnabled((v) => !v)} />
        <Switch
          label={t("access.autoRedirect")}
          checked={autoRedirect}
          onClick={() => setAutoRedirect((v) => !v)}
        />
        <Switch
          label={t("access.httpOnlyCookie")}
          checked={httpOnly}
          onClick={() => setHttpOnly((v) => !v)}
        />
        <Switch
          label={t("access.appLauncherVisible")}
          checked={appLauncherVisible}
          onClick={() => setAppLauncherVisible((v) => !v)}
        />
      </div>
    </FormDialog>
  );
}

function AttachPoliciesDialog({
  app,
  libraryPolicies,
  onClose,
}: {
  app: AccessApp;
  libraryPolicies: AccessPolicy[];
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [selectedIds, setSelectedIds] = useState<string[]>(app.policies.map((p) => p.id));

  const save = useChange(
    () =>
      call(`/access/apps/${app.id}/policies`, {
        method: "PUT",
        json: { policies: selectedIds.map((id, i) => ({ id, precedence: i + 1 })) },
      }),
    {
      done: t("access.policiesAttached"),
      invalidate: [["access-apps"], ["access-policies"]],
      silentError: true,
    },
  );

  const toggle = (id: string) => {
    setSelectedIds((prev) => (prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id]));
  };

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={t("access.attachPolicy")}
      description={t("access.attachPolicyHelp")}
      submitLabel={t("access.attachPolicySave")}
      onSubmit={async () => {
        await save.mutateAsync();
      }}
    >
      {libraryPolicies.length === 0 ? (
        <Banner variant="default" description={t("access.noLibraryPoliciesHelp")} />
      ) : (
        <div className="flex max-h-80 flex-col gap-2 overflow-y-auto">
          {libraryPolicies.map((p) => {
            const active = selectedIds.includes(p.id);
            return (
              <button
                key={p.id}
                type="button"
                onClick={() => toggle(p.id)}
                className={
                  active
                    ? "flex items-center justify-between gap-3 rounded-lg border border-kumo-brand bg-kumo-brand/5 px-3 py-2 text-left"
                    : "flex items-center justify-between gap-3 rounded-lg border border-kumo-line bg-kumo-canvas px-3 py-2 text-left hover:border-kumo-brand"
                }
              >
                <div className="flex min-w-0 flex-col gap-0.5">
                  <span className="truncate text-sm font-medium">{p.name}</span>
                  <span className="text-xs text-kumo-subtle">
                    {t("access.usedByApps", { count: p.app_count ?? 0 })}
                  </span>
                </div>
                <Badge variant={decisionVariant(p.decision)}>
                  {t(`access.decisions.${p.decision}`)}
                </Badge>
              </button>
            );
          })}
        </div>
      )}
    </FormDialog>
  );
}

// ---- Tab 2: Standalone Reusable Policies ----

function PoliciesTab() {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const policies = useAccountQuery<AccessPolicy[]>(["access-policies"], "/access/policies");
  const groups = useAccountQuery<AccessGroup[]>(["access-groups"], "/access/groups");
  const idps = useAccountQuery<AccessIdentityProvider[]>(["access-idps"], "/access/identity_providers");
  const tokens = useAccountQuery<AccessServiceToken[]>(["access-tokens"], "/access/service_tokens");
  const [editing, setEditing] = useState<AccessPolicy | "new">();
  const [deleting, setDeleting] = useState<AccessPolicy>();

  const remove = useChange((id: string) => call(`/access/policies/${id}`, { method: "DELETE" }), {
    done: t("access.policyDeleted"),
    invalidate: [["access-policies"], ["access-apps"]],
    silentError: true,
  });

  return (
    <div className="flex flex-col gap-6">
      <Section
        title={t("access.libraryTitle")}
        description={t("access.libraryHelp")}
        actions={
          <Button size="sm" icon={PlusIcon} onClick={() => setEditing("new")}>
            {t("access.addPolicy")}
          </Button>
        }
        flush
      >
        <Async
          query={policies}
          empty={(list) => list.length === 0}
          emptyState={
            <EmptyState
              icon={<ShieldCheckIcon size={32} />}
              title={t("access.noLibraryPolicies")}
              description={t("access.noLibraryPoliciesHelp")}
              action={
                <Button icon={PlusIcon} onClick={() => setEditing("new")}>
                  {t("access.addPolicy")}
                </Button>
              }
            />
          }
        >
          {(list) => (
            <Table>
              <Table.Header>
                <Table.Row>
                  <Table.Head>{t("access.policyName")}</Table.Head>
                  <Table.Head>{t("access.decision")}</Table.Head>
                  <Table.Head>{t("access.rules")}</Table.Head>
                  <Table.Head>{t("access.sessionDuration")}</Table.Head>
                  <Table.Head>{t("access.usedBy")}</Table.Head>
                  <Table.Head />
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {list.map((p) => (
                  <Table.Row key={p.id}>
                    <Table.Cell className="font-medium">{p.name}</Table.Cell>
                    <Table.Cell>
                      <Badge variant={decisionVariant(p.decision)}>
                        {t(`access.decisions.${p.decision}`)}
                      </Badge>
                    </Table.Cell>
                    <Table.Cell>
                      <RuleBadges
                        include={p.include}
                        require={p.require}
                        exclude={p.exclude}
                        tokens={tokens.data ?? []}
                        groups={groups.data ?? []}
                        idps={idps.data ?? []}
                      />
                    </Table.Cell>
                    <Table.Cell className="text-kumo-subtle">
                      {formatDuration(p.session_duration, t)}
                    </Table.Cell>
                    <Table.Cell>
                      <Badge variant="neutral">{t("access.usedByApps", { count: p.app_count ?? 0 })}</Badge>
                    </Table.Cell>
                    <Table.Cell className="w-px whitespace-nowrap text-right">
                      <div className="flex items-center justify-end gap-1">
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          aria-label={t("access.editPolicy")}
                          onClick={() => setEditing(p)}
                        >
                          <PencilSimpleIcon size={16} />
                        </Button>
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          aria-label={t("common.delete")}
                          onClick={() => setDeleting(p)}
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

      {editing && (
        <PolicyDialog
          initial={editing === "new" ? undefined : editing}
          tokens={tokens.data ?? []}
          groups={groups.data ?? []}
          idps={idps.data ?? []}
          onClose={() => setEditing(undefined)}
        />
      )}
      <ConfirmDelete
        open={deleting !== undefined}
        onOpenChange={(o) => !o && setDeleting(undefined)}
        kind={t("kinds.accessPolicy")}
        name={deleting?.name ?? ""}
        onConfirm={async () => {
          if (deleting) await remove.mutateAsync(deleting.id);
        }}
      />
    </div>
  );
}

// ---- Tab 3: Access Groups ----

function GroupsTab() {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const groups = useAccountQuery<AccessGroup[]>(["access-groups"], "/access/groups");
  const idps = useAccountQuery<AccessIdentityProvider[]>(["access-idps"], "/access/identity_providers");
  const tokens = useAccountQuery<AccessServiceToken[]>(["access-tokens"], "/access/service_tokens");
  const [editing, setEditing] = useState<AccessGroup | "new">();
  const [deleting, setDeleting] = useState<AccessGroup>();

  const remove = useChange((id: string) => call(`/access/groups/${id}`, { method: "DELETE" }), {
    done: t("access.groupDeleted"),
    invalidate: [["access-groups"]],
    silentError: true,
  });

  return (
    <div className="flex flex-col gap-6">
      <Section
        title={t("access.groupsTitle")}
        description={t("access.groupsHelp")}
        actions={
          <Button size="sm" icon={PlusIcon} onClick={() => setEditing("new")}>
            {t("access.addGroup")}
          </Button>
        }
        flush
      >
        <Async
          query={groups}
          empty={(list) => list.length === 0}
          emptyState={
            <EmptyState
              icon={<UsersThreeIcon size={32} />}
              title={t("access.noGroups")}
              description={t("access.noGroupsHelp")}
              action={
                <Button icon={PlusIcon} onClick={() => setEditing("new")}>
                  {t("access.addGroup")}
                </Button>
              }
            />
          }
        >
          {(list) => (
            <Table>
              <Table.Header>
                <Table.Row>
                  <Table.Head>{t("access.groupName")}</Table.Head>
                  <Table.Head>{t("access.rules")}</Table.Head>
                  <Table.Head>{t("common.created")}</Table.Head>
                  <Table.Head />
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {list.map((g) => (
                  <Table.Row key={g.id}>
                    <Table.Cell className="font-medium">{g.name}</Table.Cell>
                    <Table.Cell>
                      <RuleBadges
                        include={g.include}
                        require={g.require}
                        exclude={g.exclude}
                        tokens={tokens.data ?? []}
                        groups={list}
                        idps={idps.data ?? []}
                      />
                    </Table.Cell>
                    <Table.Cell className="text-kumo-subtle">
                      <Time value={g.created_at} />
                    </Table.Cell>
                    <Table.Cell className="w-px whitespace-nowrap text-right">
                      <div className="flex items-center justify-end gap-1">
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          aria-label={t("access.editGroup")}
                          onClick={() => setEditing(g)}
                        >
                          <PencilSimpleIcon size={16} />
                        </Button>
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          aria-label={t("common.delete")}
                          onClick={() => setDeleting(g)}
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

      {editing && (
        <GroupDialog
          initial={editing === "new" ? undefined : editing}
          tokens={tokens.data ?? []}
          groups={(groups.data ?? []).filter((x) => editing === "new" || x.id !== editing.id)}
          idps={idps.data ?? []}
          onClose={() => setEditing(undefined)}
        />
      )}
      <ConfirmDelete
        open={deleting !== undefined}
        onOpenChange={(o) => !o && setDeleting(undefined)}
        kind={t("kinds.accessGroup")}
        name={deleting?.name ?? ""}
        onConfirm={async () => {
          if (deleting) await remove.mutateAsync(deleting.id);
        }}
      />
    </div>
  );
}

function GroupDialog({
  initial,
  tokens,
  groups,
  idps,
  onClose,
}: {
  initial?: AccessGroup;
  tokens: AccessServiceToken[];
  groups: AccessGroup[];
  idps: AccessIdentityProvider[];
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [name, setName] = useState(initial?.name ?? "");
  const [include, setInclude] = useState<AccessRule[]>(initial?.include ?? []);
  const [exclude, setExclude] = useState<AccessRule[]>(initial?.exclude ?? []);
  const [require, setRequire] = useState<AccessRule[]>(initial?.require ?? []);

  const save = useChange(
    () =>
      call(initial ? `/access/groups/${initial.id}` : "/access/groups", {
        method: initial ? "PUT" : "POST",
        json: { name: name.trim(), include, exclude, require },
      }),
    { done: t("access.groupSaved"), invalidate: [["access-groups"]], silentError: true },
  );

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={initial ? t("access.editGroup") : t("access.addGroup")}
      submitLabel={t("common.save")}
      disabled={!name.trim() || include.length === 0}
      onSubmit={async () => {
        await save.mutateAsync();
      }}
    >
      <Input
        label={t("access.groupName")}
        placeholder="Engineering Team"
        value={name}
        onChange={(e) => setName(e.target.value)}
        autoComplete="off"
      />
      <RuleSetEditor
        title={t("access.include")}
        help={t("access.includeHelp")}
        rules={include}
        onChange={setInclude}
        tokens={tokens}
        groups={groups}
        idps={idps}
      />
      <RuleSetEditor
        title={t("access.require")}
        help={t("access.requireHelp")}
        rules={require}
        onChange={setRequire}
        tokens={tokens}
        groups={groups}
        idps={idps}
      />
      <RuleSetEditor
        title={t("access.exclude")}
        help={t("access.excludeHelp")}
        rules={exclude}
        onChange={setExclude}
        tokens={tokens}
        groups={groups}
        idps={idps}
      />
    </FormDialog>
  );
}

// ---- Tab 4: Identity Providers (Custom OAuth / OIDC Clients) ----

function IdpsTab() {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const config = useQuery(authConfigQuery).data;
  const idps = useAccountQuery<AccessIdentityProvider[]>(["access-idps"], "/access/identity_providers");
  const [editing, setEditing] = useState<AccessIdentityProvider | "new">();
  const [deleting, setDeleting] = useState<AccessIdentityProvider>();

  const remove = useChange((id: string) => call(`/access/identity_providers/${id}`, { method: "DELETE" }), {
    done: t("access.idpDeleted"),
    invalidate: [["access-idps"]],
    silentError: true,
  });

  const origin = (config?.dash_url || window.location.origin).replace(/\/+$/, "");
  const callbackUrl = `${origin}/auth/access/idp/callback`;

  return (
    <div className="flex flex-col gap-6">
      <Section title={t("access.callbackUrlLabel")} description={t("access.callbackUrlHelp")}>
        <ClipboardText text={callbackUrl} size="base" />
      </Section>

      <Section
        title={t("access.idpsTitle")}
        description={t("access.idpsHelp")}
        actions={
          <Button size="sm" icon={PlusIcon} onClick={() => setEditing("new")}>
            {t("access.addIdp")}
          </Button>
        }
        flush
      >
        <Async
          query={idps}
          empty={(list) => list.length === 0}
          emptyState={
            <EmptyState
              icon={<IdentificationCardIcon size={32} />}
              title={t("access.noIdps")}
              description={t("access.noIdpsHelp")}
              action={
                <Button icon={PlusIcon} onClick={() => setEditing("new")}>
                  {t("access.addIdp")}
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
                  <Table.Head>{t("common.type")}</Table.Head>
                  <Table.Head>{t("access.idpClientId")}</Table.Head>
                  <Table.Head>{t("access.idpClientSecret")}</Table.Head>
                  <Table.Head>{t("common.status")}</Table.Head>
                  <Table.Head />
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {list.map((idp) => (
                  <Table.Row key={idp.id}>
                    <Table.Cell className="font-medium">{idp.name}</Table.Cell>
                    <Table.Cell>
                      <Badge variant="info">{t(`access.idpTypes.${idp.type}`)}</Badge>
                    </Table.Cell>
                    <Table.Cell>
                      <Mono>{idp.client_id}</Mono>
                    </Table.Cell>
                    <Table.Cell>
                      <Badge variant={idp.has_client_secret ? "success" : "neutral"}>
                        {idp.has_client_secret ? t("access.idpSecretSet") : t("access.idpSecretEmpty")}
                      </Badge>
                    </Table.Cell>
                    <Table.Cell>
                      <Badge variant={idp.enabled ? "success" : "neutral"} appearance="dot">
                        {idp.enabled ? t("access.active") : t("access.disabled")}
                      </Badge>
                    </Table.Cell>
                    <Table.Cell className="w-px whitespace-nowrap text-right">
                      <div className="flex items-center justify-end gap-1">
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          aria-label={t("access.editIdp")}
                          onClick={() => setEditing(idp)}
                        >
                          <PencilSimpleIcon size={16} />
                        </Button>
                        <Button
                          size="sm"
                          variant="ghost"
                          shape="square"
                          aria-label={t("common.delete")}
                          onClick={() => setDeleting(idp)}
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

      {editing && (
        <IdpDialog
          initial={editing === "new" ? undefined : editing}
          onClose={() => setEditing(undefined)}
        />
      )}
      <ConfirmDelete
        open={deleting !== undefined}
        onOpenChange={(o) => !o && setDeleting(undefined)}
        kind={t("kinds.accessIdp")}
        name={deleting?.name ?? ""}
        onConfirm={async () => {
          if (deleting) await remove.mutateAsync(deleting.id);
        }}
      />
    </div>
  );
}

function IdpDialog({
  initial,
  onClose,
}: {
  initial?: AccessIdentityProvider;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [name, setName] = useState(initial?.name ?? "");
  const [providerType, setProviderType] = useState<AccessIdpType>(initial?.type ?? "oidc");
  const [clientId, setClientId] = useState(initial?.client_id ?? "");
  const [clientSecret, setClientSecret] = useState("");
  const [issuerUrl, setIssuerUrl] = useState(initial?.config.issuer_url ?? "");
  const [authUrl, setAuthUrl] = useState(initial?.config.authorization_url ?? "");
  const [tokenUrl, setTokenUrl] = useState(initial?.config.token_url ?? "");
  const [userinfoUrl, setUserinfoUrl] = useState(initial?.config.userinfo_url ?? "");
  const [scopes, setScopes] = useState((initial?.config.scopes ?? []).join(" "));
  const [groupsClaim, setGroupsClaim] = useState(initial?.config.groups_claim ?? "");
  const [emailClaim, setEmailClaim] = useState(initial?.config.email_claim ?? "");
  const [pkce, setPkce] = useState(initial?.config.pkce_enabled ?? true);
  const [trustUnverified, setTrustUnverified] = useState(initial?.config.trust_unverified_email ?? false);
  const [enabled, setEnabled] = useState(initial?.enabled ?? true);

  const save = useChange(
    () =>
      call(initial ? `/access/identity_providers/${initial.id}` : "/access/identity_providers", {
        method: initial ? "PUT" : "POST",
        json: {
          name: name.trim(),
          type: providerType,
          client_id: clientId.trim(),
          client_secret: clientSecret.trim() || undefined,
          config: {
            issuer_url: issuerUrl.trim() || undefined,
            authorization_url: authUrl.trim() || undefined,
            token_url: tokenUrl.trim() || undefined,
            userinfo_url: userinfoUrl.trim() || undefined,
            scopes: scopes
              .split(/[\s,]+/)
              .map((s) => s.trim())
              .filter(Boolean),
            groups_claim: groupsClaim.trim() || undefined,
            email_claim: emailClaim.trim() || undefined,
            pkce_enabled: pkce,
            trust_unverified_email: trustUnverified,
          },
          enabled,
        },
      }),
    { done: t("access.idpSaved"), invalidate: [["access-idps"]], silentError: true },
  );

  const typeItems = Object.fromEntries(IDP_TYPES.map((k) => [k, t(`access.idpTypes.${k}`)]));
  const missingRequired =
    !name.trim() ||
    !clientId.trim() ||
    (providerType === "oidc" && !issuerUrl.trim()) ||
    (providerType === "oauth2" && (!authUrl.trim() || !tokenUrl.trim() || !userinfoUrl.trim()));

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={initial ? t("access.editIdp") : t("access.addIdp")}
      submitLabel={t("common.save")}
      disabled={missingRequired}
      onSubmit={async () => {
        await save.mutateAsync();
      }}
    >
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <Input
          label={t("access.idpName")}
          placeholder="Corporate Okta"
          value={name}
          onChange={(e) => setName(e.target.value)}
          autoComplete="off"
        />
        <Select
          label={t("access.idpType")}
          value={providerType}
          onValueChange={(v) => v && setProviderType(String(v) as AccessIdpType)}
          items={typeItems}
        >
          {IDP_TYPES.map((k) => (
            <Select.Option key={k} value={k}>
              {t(`access.idpTypes.${k}`)}
            </Select.Option>
          ))}
        </Select>
      </div>
      <Input
        label={t("access.idpClientId")}
        placeholder="Iv1.a629723000000000"
        value={clientId}
        onChange={(e) => setClientId(e.target.value)}
        autoComplete="off"
      />
      <Input
        label={t("access.idpClientSecret")}
        type="password"
        placeholder={
          initial?.has_client_secret
            ? t("access.idpSecretKeepPlaceholder")
            : t("access.idpSecretPlaceholder")
        }
        value={clientSecret}
        onChange={(e) => setClientSecret(e.target.value)}
        autoComplete="new-password"
      />

      {(providerType === "oidc" || providerType === "google") && (
        <Input
          label={t("access.idpIssuerUrl")}
          description={t("access.idpIssuerHelp")}
          placeholder={providerType === "google" ? "https://accounts.google.com" : "https://idp.example.com"}
          value={issuerUrl}
          onChange={(e) => setIssuerUrl(e.target.value)}
          autoComplete="off"
        />
      )}

      {(providerType === "oauth2" || providerType === "github") && (
        <>
          <Input
            label={t("access.idpAuthUrl")}
            placeholder={
              providerType === "github"
                ? "https://github.com/login/oauth/authorize"
                : "https://provider.example.com/oauth/authorize"
            }
            value={authUrl}
            onChange={(e) => setAuthUrl(e.target.value)}
            autoComplete="off"
          />
          <Input
            label={t("access.idpTokenUrl")}
            placeholder={
              providerType === "github"
                ? "https://github.com/login/oauth/access_token"
                : "https://provider.example.com/oauth/token"
            }
            value={tokenUrl}
            onChange={(e) => setTokenUrl(e.target.value)}
            autoComplete="off"
          />
          <Input
            label={t("access.idpUserinfoUrl")}
            placeholder={
              providerType === "github"
                ? "https://api.github.com/user"
                : "https://provider.example.com/oauth/userinfo"
            }
            value={userinfoUrl}
            onChange={(e) => setUserinfoUrl(e.target.value)}
            autoComplete="off"
          />
        </>
      )}

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <Input
          label={t("access.idpScopes")}
          placeholder={providerType === "github" ? "read:user user:email" : "openid email profile"}
          value={scopes}
          onChange={(e) => setScopes(e.target.value)}
          autoComplete="off"
        />
        <Input
          label={t("access.idpGroupsClaim")}
          placeholder="groups"
          value={groupsClaim}
          onChange={(e) => setGroupsClaim(e.target.value)}
          autoComplete="off"
        />
      </div>

      {providerType === "oauth2" && (
        <Input
          label={t("access.idpEmailClaim")}
          placeholder="email"
          value={emailClaim}
          onChange={(e) => setEmailClaim(e.target.value)}
          autoComplete="off"
        />
      )}

      <div className="flex flex-col gap-2.5">
        <Switch label={t("access.idpPkce")} checked={pkce} onClick={() => setPkce((v) => !v)} />
        {(providerType === "oidc" || providerType === "google") && (
          <Switch
            label={t("access.idpTrustUnverified")}
            checked={trustUnverified}
            onClick={() => setTrustUnverified((v) => !v)}
          />
        )}
        <Switch label={t("access.idpEnabled")} checked={enabled} onClick={() => setEnabled((v) => !v)} />
      </div>
    </FormDialog>
  );
}

// ---- Shared Rule Builder & Policy Dialog ----

function RuleSetEditor({
  title,
  help,
  rules,
  onChange,
  tokens,
  groups,
  idps,
}: {
  title: string;
  help: string;
  rules: AccessRule[];
  onChange: (next: AccessRule[]) => void;
  tokens: AccessServiceToken[];
  groups: AccessGroup[];
  idps: AccessIdentityProvider[];
}) {
  const { t } = useTranslation();
  const [kind, setKind] = useState<RuleKind>("email_domain");
  const [value, setValue] = useState("");
  const needsValue = kind !== "everyone" && kind !== "any_valid_service_token";

  const kindItems = Object.fromEntries(RULE_KINDS.map((k) => [k, t(`access.ruleTypes.${k}`)]));
  const tokenItems = Object.fromEntries(tokens.map((tok) => [tok.id, `${tok.name} (${tok.client_id})`]));
  const groupItems = Object.fromEntries(groups.map((g) => [g.id, g.name]));
  const idpItems = {
    platform: t("access.platformSso"),
    ...Object.fromEntries(idps.map((p) => [p.id, `${p.name} (${t(`access.idpTypes.${p.type}`)})`])),
  };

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
              <span>{formatRule(r, t, tokens, groups, idps)}</span>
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
          ) : kind === "access_group" && groups.length > 0 ? (
            <div className="min-w-44 flex-1">
              <Select
                aria-label={t("access.ruleTypes.access_group")}
                value={value || null}
                placeholder={t("access.rulePlaceholders.access_group")}
                onValueChange={(v) => v && setValue(String(v))}
                items={groupItems}
              >
                {groups.map((g) => (
                  <Select.Option key={g.id} value={g.id}>
                    {g.name}
                  </Select.Option>
                ))}
              </Select>
            </div>
          ) : kind === "login_method" ? (
            <div className="min-w-44 flex-1">
              <Select
                aria-label={t("access.ruleTypes.login_method")}
                value={value || null}
                placeholder={t("access.rulePlaceholders.login_method")}
                onValueChange={(v) => v && setValue(String(v))}
                items={idpItems}
              >
                <Select.Option value="platform">{t("access.platformSso")}</Select.Option>
                {idps.map((p) => (
                  <Select.Option key={p.id} value={p.id}>
                    {p.name}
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
  groups,
  idps,
  onClose,
}: {
  app?: AccessApp;
  initial?: AccessPolicy;
  tokens: AccessServiceToken[];
  groups: AccessGroup[];
  idps: AccessIdentityProvider[];
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [name, setName] = useState(initial?.name ?? "");
  const [decision, setDecision] = useState<AccessDecision>(initial?.decision ?? "allow");
  const [precedence, setPrecedence] = useState(String(initial?.precedence ?? (app ? app.policies.length + 1 : 1)));
  const [sessionDuration, setSessionDuration] = useState(
    initial?.session_duration ? String(initial.session_duration) : "__inherit__",
  );
  const [include, setInclude] = useState<AccessRule[]>(initial?.include ?? []);
  const [exclude, setExclude] = useState<AccessRule[]>(initial?.exclude ?? []);
  const [require, setRequire] = useState<AccessRule[]>(initial?.require ?? []);

  const endpoint = app
    ? initial
      ? `/access/apps/${app.id}/policies/${initial.id}`
      : `/access/apps/${app.id}/policies`
    : initial
      ? `/access/policies/${initial.id}`
      : "/access/policies";

  const save = useChange(
    () =>
      call(endpoint, {
        method: initial ? "PUT" : "POST",
        json: {
          name: name.trim(),
          decision,
          precedence: Number(precedence) || 1,
          session_duration: sessionDuration === "__inherit__" ? null : Number(sessionDuration),
          include,
          exclude,
          require,
        },
      }),
    {
      done: t("access.policySaved"),
      invalidate: [["access-apps"], ["access-policies"]],
      silentError: true,
    },
  );

  const decisionItems: Record<AccessDecision, string> = {
    allow: t("access.decisions.allow"),
    deny: t("access.decisions.deny"),
    bypass: t("access.decisions.bypass"),
    non_identity: t("access.decisions.non_identity"),
  };

  const durationItems: Record<string, string> = {
    __inherit__: t("access.inheritAppDuration"),
    ...Object.fromEntries(DURATION_OPTIONS.map((o) => [String(o.secs), t(o.labelKey)])),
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
        <Select
          label={t("access.sessionDuration")}
          value={sessionDuration}
          onValueChange={(v) => v && setSessionDuration(String(v))}
          items={durationItems}
        >
          <Select.Option value="__inherit__">{t("access.inheritAppDuration")}</Select.Option>
          {DURATION_OPTIONS.map((o) => (
            <Select.Option key={o.secs} value={String(o.secs)}>
              {t(o.labelKey)}
            </Select.Option>
          ))}
        </Select>
      </div>
      {app && (
        <Input
          label={t("access.precedence")}
          type="number"
          min={1}
          value={precedence}
          onChange={(e) => setPrecedence(e.target.value)}
        />
      )}
      <RuleSetEditor
        title={t("access.include")}
        help={t("access.includeHelp")}
        rules={include}
        onChange={setInclude}
        tokens={tokens}
        groups={groups}
        idps={idps}
      />
      <RuleSetEditor
        title={t("access.require")}
        help={t("access.requireHelp")}
        rules={require}
        onChange={setRequire}
        tokens={tokens}
        groups={groups}
        idps={idps}
      />
      <RuleSetEditor
        title={t("access.exclude")}
        help={t("access.excludeHelp")}
        rules={exclude}
        onChange={setExclude}
        tokens={tokens}
        groups={groups}
        idps={idps}
      />
    </FormDialog>
  );
}

// ---- Policy Simulator ----

function PolicyTestDialog({
  app,
  tokens,
  idps,
  onClose,
}: {
  app: AccessApp;
  tokens: AccessServiceToken[];
  idps: AccessIdentityProvider[];
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [email, setEmail] = useState("");
  const [groups, setGroups] = useState("");
  const [idpId, setIdpId] = useState("__none__");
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
          idp_id: idpId !== "__none__" ? idpId : undefined,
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

  const idpItems = {
    __none__: t("access.testNone"),
    platform: t("access.platformSso"),
    ...Object.fromEntries(idps.map((p) => [p.id, p.name])),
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
          <Input
            label={t("access.testEmail")}
            placeholder="alice@example.com"
            value={email}
            onChange={(e) => setEmail(e.target.value)}
          />
          <Input
            label={t("access.testGroups")}
            placeholder="engineering, ops"
            value={groups}
            onChange={(e) => setGroups(e.target.value)}
          />
          <Select
            label={t("access.testIdp")}
            value={idpId}
            onValueChange={(v) => v && setIdpId(String(v))}
            items={idpItems}
          >
            <Select.Option value="__none__">{t("access.testNone")}</Select.Option>
            <Select.Option value="platform">{t("access.platformSso")}</Select.Option>
            {idps.map((p) => (
              <Select.Option key={p.id} value={p.id}>
                {p.name}
              </Select.Option>
            ))}
          </Select>
          <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
            <Input
              label={t("access.testIp")}
              placeholder="203.0.113.10"
              value={ip}
              onChange={(e) => setIp(e.target.value)}
            />
            <Input
              label={t("access.testCountry")}
              placeholder="US"
              value={country}
              onChange={(e) => setCountry(e.target.value)}
            />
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

// ---- Tab 5: Service Tokens ----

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
                    <Table.Cell className="w-px whitespace-nowrap text-right">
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
      <Input
        label={t("common.name")}
        placeholder="ci-pipeline"
        value={name}
        onChange={(e) => setName(e.target.value)}
        autoComplete="off"
      />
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

// ---- Tab 6: Authentication Logs ----

function logOutcomeVariant(outcome: string): "success" | "error" | "info" | "warning" | "neutral" {
  switch (outcome) {
    case "allow":
      return "success";
    case "deny":
      return "error";
    case "service_token":
      return "warning";
    case "bypass":
      return "info";
    default:
      return "neutral";
  }
}

function AuthLogsTab() {
  const { t } = useTranslation();
  const apps = useAccountQuery<AccessApp[]>(["access-apps"], "/access/apps");
  const [appId, setAppId] = useState("all");
  const [outcome, setOutcome] = useState("all");

  const params = new URLSearchParams({ limit: "100" });
  if (appId !== "all") params.set("app_id", appId);
  if (outcome !== "all") params.set("outcome", outcome);

  const logs = useAccountQuery<AccessAuthLog[]>(["access-logs", appId, outcome], `/access/logs?${params.toString()}`);

  const appItems: Record<string, string> = {
    all: t("access.logsFilterAllApps"),
    ...Object.fromEntries((apps.data ?? []).map((a) => [a.id, a.name])),
  };
  const outcomeItems: Record<string, string> = {
    all: t("access.logsFilterAllOutcomes"),
    allow: t("access.logOutcomes.allow"),
    deny: t("access.logOutcomes.deny"),
    service_token: t("access.logOutcomes.service_token"),
    bypass: t("access.logOutcomes.bypass"),
  };

  return (
    <Section
      title={t("access.logsTitle")}
      description={t("access.logsHelp")}
      count={logs.data?.length}
      toolbar={
        <div className="flex flex-wrap items-center gap-2">
          <div className="w-48">
            <Select
              aria-label={t("access.logsApp")}
              value={appId}
              onValueChange={(v) => setAppId(String(v || "all"))}
              items={appItems}
            >
              {Object.entries(appItems).map(([k, label]) => (
                <Select.Option key={k} value={k}>
                  {label}
                </Select.Option>
              ))}
            </Select>
          </div>
          <div className="w-44">
            <Select
              aria-label={t("access.logsOutcome")}
              value={outcome}
              onValueChange={(v) => setOutcome(String(v || "all"))}
              items={outcomeItems}
            >
              {Object.entries(outcomeItems).map(([k, label]) => (
                <Select.Option key={k} value={k}>
                  {label}
                </Select.Option>
              ))}
            </Select>
          </div>
        </div>
      }
      actions={
        <Button
          size="sm"
          variant="secondary"
          icon={ArrowsClockwiseIcon}
          loading={logs.isFetching}
          onClick={() => logs.refetch()}
        >
          {t("common.refresh")}
        </Button>
      }
      flush
    >
      <Async
        query={logs}
        empty={(list) => list.length === 0}
        emptyState={<EmptyState title={t("access.noLogs")} description={t("access.noLogsHelp")} />}
      >
        {(list) => (
          <Table>
            <Table.Header>
              <Table.Row>
                <Table.Head>{t("access.logsTime")}</Table.Head>
                <Table.Head>{t("access.logsApp")}</Table.Head>
                <Table.Head>{t("access.logsOutcome")}</Table.Head>
                <Table.Head>{t("access.logsIdentity")}</Table.Head>
                <Table.Head>{t("access.logsPolicy")}</Table.Head>
                <Table.Head>{t("access.logsSource")}</Table.Head>
              </Table.Row>
            </Table.Header>
            <Table.Body>
              {list.map((entry) => (
                <Table.Row key={entry.id}>
                  <Table.Cell className="whitespace-nowrap">
                    <Time value={entry.created_at} />
                  </Table.Cell>
                  <Table.Cell>
                    <div className="flex flex-col">
                      <span className="font-medium">{entry.app_name}</span>
                      <Mono className="text-xs text-kumo-subtle">{entry.domain}</Mono>
                    </div>
                  </Table.Cell>
                  <Table.Cell className="whitespace-nowrap">
                    <div className="flex items-center gap-1.5">
                      <Badge variant={logOutcomeVariant(entry.outcome)}>
                        {t(`access.logOutcomes.${entry.outcome}`, { defaultValue: entry.outcome })}
                      </Badge>
                      <Badge variant="neutral">
                        {t(`access.logEvents.${entry.event_type}`, { defaultValue: entry.event_type })}
                      </Badge>
                    </div>
                  </Table.Cell>
                  <Table.Cell>
                    {entry.user_email ? (
                      <span>{entry.user_email}</span>
                    ) : entry.service_token_id ? (
                      <Mono>{entry.service_token_id}</Mono>
                    ) : (
                      <span className="text-kumo-subtle">—</span>
                    )}
                  </Table.Cell>
                  <Table.Cell className="text-kumo-subtle">{entry.policy_name ?? "—"}</Table.Cell>
                  <Table.Cell className="whitespace-nowrap">
                    <div className="flex items-center gap-1.5">
                      {entry.client_ip ? <Mono>{entry.client_ip}</Mono> : <span className="text-kumo-subtle">—</span>}
                      {entry.country && <Badge variant="neutral">{entry.country}</Badge>}
                    </div>
                  </Table.Cell>
                </Table.Row>
              ))}
            </Table.Body>
          </Table>
        )}
      </Async>
    </Section>
  );
}

// ---- Tab 7: Certificates & Key Rotation ----

function CertsTab() {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const certs = useAccountQuery<{ keys: AccessJwk[] }>(["access-certs"], "/access/certs");
  const rotate = useChange(
    () => call<{ rotated_kid: string; keys: AccessJwk[] }>("/access/keys/rotate", { method: "POST" }),
    {
      done: (res) => t("access.keyRotated", { kid: res.rotated_kid }),
      invalidate: [["access-certs"]],
      silentError: true,
    },
  );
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
      <Section
        title={t("access.certsTitle")}
        description={t("access.certsHelp")}
        actions={
          <Button
            size="sm"
            variant="secondary"
            icon={ArrowsClockwiseIcon}
            loading={rotate.isPending}
            onClick={() => rotate.mutate()}
          >
            {t("access.rotateKey")}
          </Button>
        }
        flush
      >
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
