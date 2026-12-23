import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { Input } from "@cloudflare/kumo/components/input";
import { Link } from "@cloudflare/kumo/components/link";
import { Select } from "@cloudflare/kumo/components/select";
import { Table } from "@cloudflare/kumo/components/table";
import { PauseCircleIcon, PlayCircleIcon, PlusIcon, SlidersHorizontalIcon, TrashIcon } from "@phosphor-icons/react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useSearch } from "@tanstack/react-router";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { AuditLogSection } from "../../components/AuditLogSection";
import { ConfirmDelete, FormDialog } from "../../components/dialogs";
import { UrlTabs } from "../../components/TabbedPage";
import { Async, EmptyState, Loading, Mono, Page, Section, Time } from "../../components/ui";
import { api } from "../../lib/api";
import { useChange } from "../../lib/hooks";
import type { Account, AccountQuotas, QuotaOverrides, User, Zone } from "../../lib/types";
import { AiWholesaleTab } from "./AiWholesaleTab";

const accountsQuery = { queryKey: ["admin", "accounts"], queryFn: () => api<Account[]>("/client/v4/accounts") };

export function Admin() {
  const { t } = useTranslation();
  const search = useSearch({ strict: false }) as { tab?: string };
  return (
    <Page title={t("nav.admin")} description={t("admin.description")}>
      <UrlTabs
        current={search.tab}
        tabs={[
          { value: "accounts", label: t("admin.tabs.accounts"), render: () => <Accounts /> },
          { value: "users", label: t("admin.tabs.users"), render: () => <Users /> },
          { value: "zones", label: t("admin.tabs.zones"), render: () => <Zones /> },
          { value: "ai-wholesale", label: t("admin.tabs.aiWholesale"), render: () => <AiWholesaleTab /> },
          {
            value: "audit",
            label: t("admin.tabs.audit"),
            render: () => <AuditLogSection queryKey={["admin", "audit-logs"]} path="/client/v4/selvedge/audit-logs" showAccount />,
          },
        ]}
      />
    </Page>
  );
}

function Accounts() {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const accounts = useQuery(accountsQuery);
  const [creating, setCreating] = useState(false);
  const [name, setName] = useState("");
  const [removing, setRemoving] = useState<Account>();
  const [quotaAccount, setQuotaAccount] = useState<Account>();
  const [suspendAccount, setSuspendAccount] = useState<Account>();
  const refresh = async () => {
    await qc.invalidateQueries({ queryKey: ["admin", "accounts"] });
    await qc.invalidateQueries({ queryKey: ["me"] });
  };
  const create = useChange((name: string) => api<Account>("/client/v4/accounts", { method: "POST", json: { name } }), {
    done: (_, name) => t("admin.accountCreated", { name }),
    silentError: true,
  });
  const remove = useChange((id: string) => api(`/client/v4/accounts/${id}`, { method: "DELETE" }), { silentError: true });
  return (
    <Section
      title={t("admin.accounts")}
      actions={
        <Button size="sm" icon={PlusIcon} onClick={() => setCreating(true)}>
          {t("admin.createAccount")}
        </Button>
      }
      flush
    >
      <Async query={accounts} empty={(a) => a.length === 0} emptyState={<EmptyState title={t("admin.noAccounts")} />}>
        {(list) => (
          <Table>
            <Table.Header>
              <Table.Row>
                <Table.Head>{t("common.name")}</Table.Head>
                <Table.Head>{t("quotas.status")}</Table.Head>
                <Table.Head>{t("common.id")}</Table.Head>
                <Table.Head />
              </Table.Row>
            </Table.Header>
            <Table.Body>
              {list.map((a) => (
                <Table.Row key={a.id}>
                  <Table.Cell>
                    <Link href={`/accounts/${a.id}`}>{a.name}</Link>
                  </Table.Cell>
                  <Table.Cell>
                    <Badge variant={a.suspended ? "error" : "success"} appearance="dot">
                      {a.suspended ? t("quotas.suspended") : t("quotas.active")}
                    </Badge>
                  </Table.Cell>
                  <Table.Cell>
                    <Mono className="text-kumo-subtle">{a.id}</Mono>
                  </Table.Cell>
                  <Table.Cell className="w-px text-right whitespace-nowrap">
                    <div className="inline-flex items-center gap-1">
                      <Button variant="ghost" size="sm" icon={SlidersHorizontalIcon} onClick={() => setQuotaAccount(a)}>
                        {t("quotas.edit")}
                      </Button>
                      <Button
                        variant="ghost"
                        size="sm"
                        icon={a.suspended ? PlayCircleIcon : PauseCircleIcon}
                        onClick={() => setSuspendAccount(a)}
                      >
                        {a.suspended ? t("quotas.unsuspend") : t("quotas.suspend")}
                      </Button>
                      <Button variant="ghost" size="sm" shape="square" aria-label={t("admin.deleteAccount", { name: a.name })} onClick={() => setRemoving(a)}>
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
      <FormDialog
        open={creating}
        onOpenChange={(o) => {
          setCreating(o);
          if (!o) setName("");
        }}
        title={t("admin.createAccount")}
        submitLabel={t("common.create")}
        disabled={!name.trim()}
        onSubmit={async () => {
          await create.mutateAsync(name.trim());
          await refresh();
        }}
      >
        <Input label={t("common.name")} value={name} onChange={(e) => setName(e.target.value)} autoComplete="off" />
      </FormDialog>
      <ConfirmDelete
        open={removing !== undefined}
        onOpenChange={(o) => !o && setRemoving(undefined)}
        kind={t("kinds.account")}
        name={removing?.name ?? ""}
        consequence={t("settings.deleteAccountConsequence", { name: removing?.name })}
        onConfirm={async () => {
          await remove.mutateAsync(removing!.id);
          await refresh();
        }}
      />
      {quotaAccount && (
        <EditQuotasDialog
          account={quotaAccount}
          onClose={() => setQuotaAccount(undefined)}
          onSaved={async () => {
            await qc.invalidateQueries({ queryKey: [quotaAccount.id, "quotas"] });
            await refresh();
          }}
        />
      )}
      {suspendAccount && (
        <SuspendAccountDialog
          account={suspendAccount}
          onClose={() => setSuspendAccount(undefined)}
          onSaved={async () => {
            await qc.invalidateQueries({ queryKey: [suspendAccount.id, "quotas"] });
            await refresh();
          }}
        />
      )}
    </Section>
  );
}

type QuotaKey = keyof QuotaOverrides;

const QUOTA_FIELDS: { key: QuotaKey; labelKey: string }[] = [
  { key: "max_scripts", labelKey: "quotas.fields.scripts" },
  { key: "max_kv_namespaces", labelKey: "quotas.fields.kv" },
  { key: "max_d1_databases", labelKey: "quotas.fields.d1" },
  { key: "max_r2_buckets", labelKey: "quotas.fields.r2" },
  { key: "max_queues", labelKey: "quotas.fields.queues" },
  { key: "max_access_apps", labelKey: "quotas.fields.access" },
  { key: "requests_per_minute", labelKey: "quotas.fields.rpm" },
];

function EditQuotasDialog({
  account,
  onClose,
  onSaved,
}: {
  account: Account;
  onClose: () => void;
  onSaved: () => Promise<void>;
}) {
  const { t } = useTranslation();
  const quotas = useQuery({
    queryKey: ["admin", "account-quotas", account.id],
    queryFn: () => api<AccountQuotas>(`/client/v4/accounts/${account.id}/selvedge/quotas`),
  });
  const [draft, setDraft] = useState<Partial<Record<QuotaKey, string>>>({});
  const save = useChange(
    (payload: QuotaOverrides) =>
      api<AccountQuotas>(`/client/v4/accounts/${account.id}/selvedge/quotas`, { method: "PUT", json: payload }),
    { done: t("quotas.saved"), silentError: true },
  );

  const valueFor = (k: QuotaKey): string => {
    if (draft[k] !== undefined) return draft[k]!;
    const v = quotas.data?.overrides[k];
    return v === null || v === undefined ? "" : String(v);
  };

  const invalid = QUOTA_FIELDS.some(({ key }) => {
    const raw = valueFor(key).trim();
    if (raw === "") return false;
    return !/^\d+$/.test(raw);
  });

  const buildPayload = (): QuotaOverrides => {
    const parse = (k: QuotaKey): number | null => {
      const raw = valueFor(k).trim();
      return raw === "" ? null : Number.parseInt(raw, 10);
    };
    return {
      max_scripts: parse("max_scripts"),
      max_kv_namespaces: parse("max_kv_namespaces"),
      max_d1_databases: parse("max_d1_databases"),
      max_r2_buckets: parse("max_r2_buckets"),
      max_queues: parse("max_queues"),
      max_access_apps: parse("max_access_apps"),
      requests_per_minute: parse("requests_per_minute"),
    };
  };

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={t("quotas.editTitle", { name: account.name })}
      description={t("quotas.editHelp")}
      submitLabel={t("common.save")}
      disabled={quotas.isPending || invalid}
      onSubmit={async () => {
        await save.mutateAsync(buildPayload());
        await onSaved();
      }}
    >
      {quotas.isPending ? (
        <Loading />
      ) : (
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
          {QUOTA_FIELDS.map(({ key, labelKey }) => {
            const def = quotas.data?.defaults[key] ?? 0;
            const hint = t("quotas.defaultHint", { value: def === 0 ? t("quotas.unlimited") : String(def) });
            return (
              <Input
                key={key}
                label={t(labelKey)}
                description={hint}
                placeholder={def === 0 ? t("quotas.unlimited") : String(def)}
                inputMode="numeric"
                value={valueFor(key)}
                onChange={(e) => setDraft((prev) => ({ ...prev, [key]: e.target.value }))}
                autoComplete="off"
              />
            );
          })}
        </div>
      )}
    </FormDialog>
  );
}

function SuspendAccountDialog({
  account,
  onClose,
  onSaved,
}: {
  account: Account;
  onClose: () => void;
  onSaved: () => Promise<void>;
}) {
  const { t } = useTranslation();
  const nextSuspended = !account.suspended;
  const [reason, setReason] = useState(account.suspended_reason ?? "");
  const submit = useChange(
    () =>
      api(`/client/v4/accounts/${account.id}/selvedge/suspend`, {
        method: "PUT",
        json: { suspended: nextSuspended, reason: nextSuspended ? reason.trim() || null : null },
      }),
    {
      done: nextSuspended
        ? t("quotas.suspendedDone", { name: account.name })
        : t("quotas.unsuspendedDone", { name: account.name }),
      silentError: true,
    },
  );
  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={nextSuspended ? t("quotas.suspendTitle", { name: account.name }) : t("quotas.unsuspendTitle", { name: account.name })}
      description={nextSuspended ? t("quotas.suspendHelp") : t("quotas.unsuspendHelp")}
      submitLabel={nextSuspended ? t("quotas.suspend") : t("quotas.unsuspend")}
      onSubmit={async () => {
        await submit.mutateAsync();
        await onSaved();
      }}
    >
      {nextSuspended && (
        <Input
          label={t("quotas.reasonLabel")}
          placeholder={t("quotas.reasonPlaceholder")}
          value={reason}
          onChange={(e) => setReason(e.target.value)}
          autoComplete="off"
        />
      )}
    </FormDialog>
  );
}

function Users() {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const users = useQuery({ queryKey: ["admin", "users"], queryFn: () => api<User[]>("/client/v4/selvedge/users") });
  const [removing, setRemoving] = useState<User>();
  const remove = useChange((id: string) => api(`/client/v4/selvedge/users/${id}`, { method: "DELETE" }), { silentError: true });
  return (
    <Section title={t("admin.users")} description={t("admin.usersHelp")} flush>
      <Async query={users} empty={(u) => u.length === 0} emptyState={<EmptyState title={t("admin.noUsers")} />}>
        {(list) => (
          <Table>
            <Table.Header>
              <Table.Row>
                <Table.Head>{t("common.name")}</Table.Head>
                <Table.Head>{t("settings.email")}</Table.Head>
                <Table.Head>{t("settings.lastLogin")}</Table.Head>
                <Table.Head />
              </Table.Row>
            </Table.Header>
            <Table.Body>
              {list.map((u) => (
                <Table.Row key={u.id}>
                  <Table.Cell>
                    <span className="flex items-center gap-2">
                      {u.name ?? "—"}
                      {u.admin && <Badge variant="info">{t("admin.admin")}</Badge>}
                    </span>
                  </Table.Cell>
                  <Table.Cell>{u.email ?? "—"}</Table.Cell>
                  <Table.Cell>
                    <Time value={u.last_login_on} />
                  </Table.Cell>
                  <Table.Cell className="w-px text-right whitespace-nowrap">
                    <Button variant="ghost" size="sm" shape="square" aria-label={t("admin.removeUser", { name: u.email ?? u.id })} onClick={() => setRemoving(u)}>
                      <TrashIcon size={16} />
                    </Button>
                  </Table.Cell>
                </Table.Row>
              ))}
            </Table.Body>
          </Table>
        )}
      </Async>
      <ConfirmDelete
        open={removing !== undefined}
        onOpenChange={(o) => !o && setRemoving(undefined)}
        kind={t("kinds.user")}
        name={removing?.email ?? removing?.id ?? ""}
        confirmLabel={t("common.remove")}
        consequence={t("admin.removeUserConsequence")}
        onConfirm={async () => {
          await remove.mutateAsync(removing!.id);
          await qc.invalidateQueries({ queryKey: ["admin", "users"] });
        }}
      />
    </Section>
  );
}

function Zones() {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const zones = useQuery({ queryKey: ["admin", "zones"], queryFn: () => api<Zone[]>("/client/v4/zones") });
  const accounts = useQuery(accountsQuery);
  const names = new Map((accounts.data ?? []).map((a) => [a.id, a.name]));
  const [creating, setCreating] = useState(false);
  const [name, setName] = useState("");
  const [owner, setOwner] = useState("");
  const [removing, setRemoving] = useState<Zone>();
  const refresh = () => qc.invalidateQueries({ queryKey: ["admin", "zones"] });
  const create = useChange(
    () => api<Zone>("/client/v4/zones", { method: "POST", json: { name: name.trim(), account: { id: owner } } }),
    { done: t("admin.zoneCreated", { name: name.trim() }), silentError: true },
  );
  const remove = useChange((id: string) => api(`/client/v4/zones/${id}`, { method: "DELETE" }), { silentError: true });
  return (
    <Section
      title={t("admin.zones")}
      description={t("admin.zonesHelp")}
      actions={
        <Button size="sm" icon={PlusIcon} onClick={() => setCreating(true)}>
          {t("admin.addZone")}
        </Button>
      }
      flush
    >
      <Async query={zones} empty={(z) => z.length === 0} emptyState={<EmptyState title={t("admin.noZones")} />}>
        {(list) => (
          <Table>
            <Table.Header>
              <Table.Row>
                <Table.Head>{t("admin.zone")}</Table.Head>
                <Table.Head>{t("admin.account")}</Table.Head>
                <Table.Head />
              </Table.Row>
            </Table.Header>
            <Table.Body>
              {list.map((z) => (
                <Table.Row key={z.id}>
                  <Table.Cell>
                    <Mono>{z.name}</Mono>
                  </Table.Cell>
                  <Table.Cell>
                    <Link href={`/accounts/${z.account.id}`}>{names.get(z.account.id) ?? z.account.id}</Link>
                  </Table.Cell>
                  <Table.Cell className="w-px text-right whitespace-nowrap">
                    <Button variant="ghost" size="sm" shape="square" aria-label={t("admin.removeZone", { name: z.name })} onClick={() => setRemoving(z)}>
                      <TrashIcon size={16} />
                    </Button>
                  </Table.Cell>
                </Table.Row>
              ))}
            </Table.Body>
          </Table>
        )}
      </Async>
      <FormDialog
        open={creating}
        onOpenChange={(o) => {
          setCreating(o);
          if (!o) setName("");
        }}
        title={t("admin.addZone")}
        description={t("admin.addZoneHelp")}
        submitLabel={t("common.add")}
        disabled={!name.trim() || !owner}
        onSubmit={async () => {
          await create.mutateAsync();
          await refresh();
        }}
      >
        <Input label={t("admin.zone")} placeholder="example.com" value={name} onChange={(e) => setName(e.target.value)} autoComplete="off" />
        <Select
          label={t("admin.account")}
          hideLabel={false}
          value={owner}
          onValueChange={(v) => setOwner(String(v))}
          items={Object.fromEntries((accounts.data ?? []).map((a) => [a.id, a.name]))}
        >
          {(accounts.data ?? []).map((a) => (
            <Select.Option key={a.id} value={a.id}>
              {a.name}
            </Select.Option>
          ))}
        </Select>
      </FormDialog>
      <ConfirmDelete
        open={removing !== undefined}
        onOpenChange={(o) => !o && setRemoving(undefined)}
        kind={t("kinds.zone")}
        name={removing?.name ?? ""}
        consequence={t("admin.removeZoneConsequence")}
        onConfirm={async () => {
          await remove.mutateAsync(removing!.id);
          await refresh();
        }}
      />
    </Section>
  );
}
