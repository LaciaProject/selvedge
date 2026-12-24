import { Badge } from "@cloudflare/kumo/components/badge";
import { Banner } from "@cloudflare/kumo/components/banner";
import { Button } from "@cloudflare/kumo/components/button";
import { ClipboardText } from "@cloudflare/kumo/components/clipboard-text";
import { Code } from "@cloudflare/kumo/components/code";
import { Input } from "@cloudflare/kumo/components/input";
import { Select } from "@cloudflare/kumo/components/select";
import { Table } from "@cloudflare/kumo/components/table";
import { KeyIcon, PencilSimpleIcon, PlusIcon, TrashIcon, UserPlusIcon, WarningIcon } from "@phosphor-icons/react";
import { useQuery } from "@tanstack/react-query";
import { useNavigate, useSearch } from "@tanstack/react-router";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { AuditLogSection } from "../../components/AuditLogSection";
import { ConfirmDelete, FormDialog } from "../../components/dialogs";
import { UrlTabs } from "../../components/TabbedPage";
import { WorkersTlsBadge } from "../../components/TlsStatus";
import {
  isPermissionsEmpty,
  presetPermissions,
  summarizeTokenPermissions,
  TokenPermissionEditor,
} from "../../components/TokenPermissionEditor";
import { Async, EmptyState, Page, SearchField, Section, Time } from "../../components/ui";
import { useAccount, useAccountApi, useAccountQuery, useChange } from "../../lib/hooks";
import { meQuery, queryClient } from "../../lib/session";
import type {
  Account,
  AccountRole,
  AiGateway,
  Member,
  NewToken,
  Token,
  TokenPermissions,
  TokenScope,
  User,
} from "../../lib/types";

export function Settings() {
  const { t } = useTranslation();
  const accountId = useAccount();
  const search = useSearch({ strict: false }) as { tab?: string };
  const me = useQuery(meQuery).data;
  const info = useAccountQuery<Account>(["account"], "");
  const currentRole = me?.accounts.find((a) => a.id === accountId)?.role ?? null;
  const canManageMembers = Boolean(me?.admin || (me?.user && currentRole === "owner"));
  const canCreateFullToken = Boolean(me?.admin || currentRole === "owner");
  const tabs = [
    {
      value: "members",
      label: t("settings.tabs.members"),
      render: () => <Members admin={!!me?.admin} canManage={canManageMembers} />,
    },
    { value: "tokens", label: t("settings.tabs.tokens"), render: () => <Tokens canCreateFull={canCreateFullToken} /> },
    {
      value: "audit",
      label: t("settings.tabs.audit"),
      render: () => (
        <AuditLogSection queryKey={[accountId, "audit-logs"]} path={`/client/v4/accounts/${accountId}/selvedge/audit-logs`} />
      ),
    },
    { value: "general", label: t("settings.tabs.general"), render: () => <General account={info.data} /> },
  ];
  if (me?.admin) tabs.push({ value: "danger", label: t("settings.tabs.danger"), render: () => <Danger name={info.data?.name} /> });
  return (
    <Page title={t("nav.settings")} description={info.data?.name}>
      <UrlTabs current={search.tab} tabs={tabs} />
    </Page>
  );
}

function General({ account }: { account?: Account }) {
  const { t } = useTranslation();
  const { account: accountId, call } = useAccountApi();
  const subdomain = useAccountQuery<{ subdomain: string }>(["subdomain"], "/workers/subdomain");
  const [name, setName] = useState(account?.name ?? "");
  const [sub, setSub] = useState(subdomain.data?.subdomain ?? "");
  const [nameDirty, setNameDirty] = useState(false);
  const [subDirty, setSubDirty] = useState(false);

  const displayedName = nameDirty ? name : (account?.name ?? "");
  const displayedSub = subDirty ? sub : (subdomain.data?.subdomain ?? "");

  const saveName = useChange(() => call("", { method: "PATCH", json: { name: displayedName.trim() } }), {
    done: t("settings.nameSaved"),
    invalidate: [["account"]],
  });
  const saveSub = useChange(
    () => call("/workers/subdomain", { method: "PUT", json: { subdomain: displayedSub.trim().toLowerCase() } }),
    {
      done: t("settings.subdomainSaved"),
      invalidate: [["subdomain"], ["workers-tls"]],
    },
  );

  return (
    <div className="flex flex-col gap-6">
      <Section title={t("settings.accountProfile")} description={t("settings.accountProfileHelp")}>
        <div className="flex max-w-lg flex-col gap-4">
          <div className="flex flex-col gap-1">
            <span className="text-sm text-kumo-subtle">{t("overview.accountId")}</span>
            <ClipboardText text={accountId} size="base" />
          </div>
          <form
            className="flex flex-col gap-3"
            onSubmit={(e) => {
              e.preventDefault();
              saveName.mutate(undefined, {
                onSuccess: () => {
                  setNameDirty(false);
                  queryClient.invalidateQueries({ queryKey: ["me"] });
                },
              });
            }}
          >
            <Input
              label={t("settings.accountName")}
              value={displayedName}
              onChange={(e) => {
                setName(e.target.value);
                setNameDirty(true);
              }}
              autoComplete="off"
            />
            <div>
              <Button
                type="submit"
                size="sm"
                loading={saveName.isPending}
                disabled={!displayedName.trim() || displayedName.trim() === (account?.name ?? "")}
              >
                {t("common.save")}
              </Button>
            </div>
          </form>
        </div>
      </Section>

      <Section title={t("overview.subdomain")} description={t("settings.subdomainHelp")}>
        <div className="flex max-w-lg flex-col gap-3">
          <WorkersTlsBadge />
          <form
            className="flex flex-col gap-3"
          onSubmit={(e) => {
            e.preventDefault();
            saveSub.mutate(undefined, {
              onSuccess: () => {
                setSubDirty(false);
                queryClient.invalidateQueries({ queryKey: ["me"] });
              },
            });
          }}
        >
          <Input
            label={t("overview.subdomain")}
            value={displayedSub}
            onChange={(e) => {
              setSub(e.target.value);
              setSubDirty(true);
            }}
            autoComplete="off"
          />
            <div>
              <Button
                type="submit"
                size="sm"
                loading={saveSub.isPending}
                disabled={
                  !/^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(displayedSub.trim().toLowerCase()) ||
                  displayedSub.trim().toLowerCase() === (subdomain.data?.subdomain ?? "")
                }
              >
                {t("common.save")}
              </Button>
            </div>
          </form>
        </div>
      </Section>
    </div>
  );
}

function who(u: User | null | undefined, fallback = "—") {
  return u ? (u.name ?? u.email ?? u.id) : fallback;
}

function roleVariant(role: AccountRole): "info" | "neutral" | "warning" {
  if (role === "owner") return "info";
  if (role === "viewer") return "warning";
  return "neutral";
}

function scopeVariant(scope: TokenScope): "info" | "neutral" | "warning" | "success" {
  if (scope === "full") return "info";
  if (scope === "ai_gateway") return "success";
  if (scope === "read") return "warning";
  return "neutral";
}

function Members({ admin, canManage }: { admin: boolean; canManage: boolean }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const members = useAccountQuery<Member[]>(["members"], "/selvedge/members");
  const group = useAccountQuery<{ group: string | null }>(["oidc-group"], "/selvedge/oidc-group");
  const [inviting, setInviting] = useState(false);
  const [editingGroup, setEditingGroup] = useState(false);
  const [editingRole, setEditingRole] = useState<Member>();
  const [removing, setRemoving] = useState<Member>();
  const [memberFilter, setMemberFilter] = useState("");
  const remove = useChange((id: string) => call(`/selvedge/members/${id}`, { method: "DELETE" }), {
    invalidate: [["members"]],
    silentError: true,
  });
  const mq = memberFilter.trim().toLowerCase();
  return (
    <div className="flex flex-col gap-6">
      <Section
        title={t("settings.members")}
        description={t("settings.membersHelp")}
        count={members.data?.length}
        toolbar={
          (members.data?.length ?? 0) > 0 ? (
            <SearchField value={memberFilter} onChange={setMemberFilter} placeholder={t("common.search")} />
          ) : undefined
        }
        actions={
          canManage && (
            <Button size="sm" icon={UserPlusIcon} onClick={() => setInviting(true)}>
              {t("settings.invite")}
            </Button>
          )
        }
        flush
      >
        <Async query={members} empty={(m) => m.length === 0} emptyState={<EmptyState title={t("settings.noMembers")} />}>
          {(list) => {
            const shown = mq
              ? list.filter(
                  (m) =>
                    (m.user?.name ?? "").toLowerCase().includes(mq) ||
                    (m.user?.email ?? m.email ?? "").toLowerCase().includes(mq) ||
                    m.role.toLowerCase().includes(mq),
                )
              : list;
            if (shown.length === 0) return <EmptyState title={t("common.noMatches")} />;
            return (
              <Table>
                <Table.Header>
                  <Table.Row>
                    <Table.Head>{t("settings.person")}</Table.Head>
                    <Table.Head>{t("settings.email")}</Table.Head>
                    <Table.Head>{t("governance.role")}</Table.Head>
                    <Table.Head>{t("settings.lastLogin")}</Table.Head>
                    {canManage && <Table.Head />}
                  </Table.Row>
                </Table.Header>
                <Table.Body>
                  {shown.map((m) => (
                  <Table.Row key={m.id}>
                    <Table.Cell>
                      {m.user ? who(m.user) : <Badge variant="warning">{t("settings.invited")}</Badge>}
                    </Table.Cell>
                    <Table.Cell>{m.user?.email ?? m.email}</Table.Cell>
                    <Table.Cell>
                      <Badge variant={roleVariant(m.role)}>{t(`governance.roles.${m.role}`)}</Badge>
                    </Table.Cell>
                    <Table.Cell>{m.user ? <Time value={m.user.last_login_on} /> : "—"}</Table.Cell>
                    {canManage && (
                      <Table.Cell className="w-px text-right whitespace-nowrap">
                        <div className="inline-flex items-center gap-1">
                          <Button
                            variant="ghost"
                            size="sm"
                            shape="square"
                            aria-label={t("governance.changeRole")}
                            onClick={() => setEditingRole(m)}
                          >
                            <PencilSimpleIcon size={16} />
                          </Button>
                          <Button
                            variant="ghost"
                            size="sm"
                            shape="square"
                            aria-label={t("settings.removeMember", { name: m.user?.email ?? m.email })}
                            onClick={() => setRemoving(m)}
                          >
                            <TrashIcon size={16} />
                          </Button>
                        </div>
                      </Table.Cell>
                    )}
                  </Table.Row>
                ))}
              </Table.Body>
            </Table>
            );
          }}
        </Async>
      </Section>
      <Section
        title={t("settings.group")}
        description={t("settings.groupHelp")}
        actions={
          admin && (
            <Button size="sm" onClick={() => setEditingGroup(true)}>
              {t("common.edit")}
            </Button>
          )
        }
      >
        <Async query={group}>
          {(g) => (g.group ? <Badge variant="neutral">{g.group}</Badge> : <span className="text-kumo-subtle">{t("settings.noGroup")}</span>)}
        </Async>
      </Section>
      <Invite open={inviting} onOpenChange={setInviting} />
      {editingRole && <EditRoleDialog member={editingRole} onClose={() => setEditingRole(undefined)} />}
      {editingGroup && <EditGroup current={group.data?.group ?? ""} onClose={() => setEditingGroup(false)} />}
      <ConfirmDelete
        open={removing !== undefined}
        onOpenChange={(o) => !o && setRemoving(undefined)}
        kind={t("kinds.member")}
        name={removing?.user?.email ?? removing?.email ?? removing?.user?.id ?? ""}
        confirmLabel={t("common.remove")}
        consequence={t("settings.removeMemberConsequence")}
        onConfirm={async () => {
          await remove.mutateAsync(removing!.id);
        }}
      />
    </div>
  );
}

function Invite({ open, onOpenChange }: { open: boolean; onOpenChange: (o: boolean) => void }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [email, setEmail] = useState("");
  const [role, setRole] = useState<AccountRole>("owner");
  const add = useChange(() => call("/selvedge/members", { method: "POST", json: { email: email.trim(), role } }), {
    done: t("settings.invitedDone", { email: email.trim() }),
    invalidate: [["members"]],
    silentError: true,
  });
  const roleItems: Record<AccountRole, string> = {
    owner: t("governance.roles.owner"),
    developer: t("governance.roles.developer"),
    viewer: t("governance.roles.viewer"),
  };
  return (
    <FormDialog
      open={open}
      onOpenChange={(o) => {
        onOpenChange(o);
        if (!o) {
          setEmail("");
          setRole("owner");
        }
      }}
      title={t("settings.invite")}
      description={t("settings.inviteHelp")}
      submitLabel={t("settings.inviteButton")}
      disabled={!/^\S+@\S+\.\S+$/.test(email.trim())}
      onSubmit={async () => {
        await add.mutateAsync();
      }}
    >
      <Input label={t("settings.email")} type="email" value={email} onChange={(e) => setEmail(e.target.value)} autoComplete="off" />
      <Select
        label={t("governance.role")}
        hideLabel={false}
        description={t("governance.roleHelp")}
        value={role}
        onValueChange={(v) => setRole(v as AccountRole)}
        items={roleItems}
      >
        {(["owner", "developer", "viewer"] as const).map((r) => (
          <Select.Option key={r} value={r}>
            {t(`governance.roles.${r}`)}
          </Select.Option>
        ))}
      </Select>
    </FormDialog>
  );
}

function EditRoleDialog({ member, onClose }: { member: Member; onClose: () => void }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [role, setRole] = useState<AccountRole>(member.role);
  const save = useChange(() => call(`/selvedge/members/${member.id}`, { method: "PUT", json: { role } }), {
    done: t("governance.roleSaved"),
    invalidate: [["members"]],
    silentError: true,
  });
  const roleItems: Record<AccountRole, string> = {
    owner: t("governance.roles.owner"),
    developer: t("governance.roles.developer"),
    viewer: t("governance.roles.viewer"),
  };
  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={t("governance.changeRoleTitle", { name: member.user?.email ?? member.email ?? member.id })}
      description={t("governance.roleHelp")}
      submitLabel={t("common.save")}
      onSubmit={async () => {
        await save.mutateAsync();
      }}
    >
      <Select
        label={t("governance.role")}
        hideLabel={false}
        value={role}
        onValueChange={(v) => setRole(v as AccountRole)}
        items={roleItems}
      >
        {(["owner", "developer", "viewer"] as const).map((r) => (
          <Select.Option key={r} value={r}>
            {t(`governance.roles.${r}`)}
          </Select.Option>
        ))}
      </Select>
    </FormDialog>
  );
}

function EditGroup({ current, onClose }: { current: string; onClose: () => void }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [group, setGroup] = useState(current);
  const save = useChange(() => call("/selvedge/oidc-group", { method: "PUT", json: { group: group.trim() || null } }), {
    done: t("settings.groupSaved"),
    invalidate: [["oidc-group"]],
    silentError: true,
  });
  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={t("settings.group")}
      description={t("settings.groupEditHelp")}
      submitLabel={t("common.save")}
      onSubmit={async () => {
        await save.mutateAsync();
      }}
    >
      <Input label={t("settings.groupName")} value={group} onChange={(e) => setGroup(e.target.value)} autoComplete="off" />
    </FormDialog>
  );
}

function Tokens({ canCreateFull }: { canCreateFull: boolean }) {
  const { t } = useTranslation();
  const me = useQuery(meQuery).data;
  // An account token does not make more of itself (RFC 0003 §6).
  if (me && !me.admin && !me.user) {
    return (
      <Section title={t("settings.tokens")} description={t("settings.tokensHelp")}>
        <EmptyState icon={<KeyIcon size={32} />} title={t("settings.tokensNeedPerson")} />
      </Section>
    );
  }
  return <TokenList canCreateFull={canCreateFull} />;
}

function TokenList({ canCreateFull }: { canCreateFull: boolean }) {
  const { t } = useTranslation();
  const { account, call } = useAccountApi();
  const tokens = useAccountQuery<Token[]>(["tokens"], "/selvedge/tokens");
  const [creating, setCreating] = useState(false);
  const [created, setCreated] = useState<NewToken>();
  const [revoking, setRevoking] = useState<Token>();
  const [tokenFilter, setTokenFilter] = useState("");
  const [scopeFilter, setScopeFilter] = useState<"all" | TokenScope>("all");
  const revoke = useChange((id: string) => call(`/selvedge/tokens/${id}`, { method: "DELETE" }), {
    invalidate: [["tokens"]],
    silentError: true,
  });
  const tq = tokenFilter.trim().toLowerCase();
  return (
    <div className="flex flex-col gap-6">
      {created && (
        <Banner
          variant="alert"
          icon={<WarningIcon weight="fill" />}
          title={t("settings.tokenCreated", { name: created.name })}
          description={
            <div className="flex flex-col gap-3 pt-2">
              <span>{t("settings.tokenOnce")}</span>
              <ClipboardText text={created.value} size="base" />
              {created.scope === "ai_gateway" ? (
                <span className="text-xs text-kumo-subtle">{t("settings.aiGatewayTokenHint")}</span>
              ) : (
                <>
                  {(!created.permissions ||
                    created.permissions.workers !== "none" ||
                    created.permissions.kv !== "none" ||
                    created.permissions.d1 !== "none" ||
                    created.permissions.queues !== "none") && (
                    <>
                      <span>{t("settings.wranglerSetup")}</span>
                      <Code
                        lang="bash"
                        code={`export CLOUDFLARE_API_BASE_URL=<API URL>/client/v4\nexport CLOUDFLARE_API_TOKEN=${created.value}\nexport CLOUDFLARE_ACCOUNT_ID=${account}`}
                      />
                    </>
                  )}
                  {(!created.permissions || created.permissions.r2 !== "none") && (
                    <>
                      <span>{t("settings.s3Keys")}</span>
                      <ClipboardText text={created.s3.access_key_id} size="sm" />
                      <ClipboardText text={created.s3.secret_access_key} size="sm" masked />
                    </>
                  )}
                </>
              )}
            </div>
          }
          action={
            <Button size="sm" variant="secondary" onClick={() => setCreated(undefined)}>
              {t("settings.tokenSaved")}
            </Button>
          }
        />
      )}
      <Section
        title={t("settings.tokens")}
        description={t("settings.tokensHelp")}
        count={tokens.data?.length}
        toolbar={
          (tokens.data?.length ?? 0) > 0 ? (
            <div className="flex w-full flex-wrap items-center justify-between gap-2">
              <div className="flex flex-wrap items-center gap-1">
                {(["all", "full", "deploy", "read", "ai_gateway", "custom"] as const).map((sc) => (
                  <Button
                    key={sc}
                    size="sm"
                    variant={scopeFilter === sc ? "primary" : "ghost"}
                    onClick={() => setScopeFilter(sc)}
                  >
                    {sc === "all" ? t("logs.all") : t(`governance.scopes.${sc}`)}
                  </Button>
                ))}
              </div>
              <SearchField value={tokenFilter} onChange={setTokenFilter} placeholder={t("common.search")} className="max-w-xs" />
            </div>
          ) : undefined
        }
        actions={
          <Button size="sm" icon={PlusIcon} onClick={() => setCreating(true)}>
            {t("settings.createToken")}
          </Button>
        }
        flush
      >
        <Async
          query={tokens}
          empty={(l) => l.length === 0}
          emptyState={<EmptyState icon={<KeyIcon size={32} />} title={t("settings.noTokens")} />}
        >
          {(list) => {
            const shown = list.filter(
              (tk) =>
                (scopeFilter === "all" || tk.scope === scopeFilter) &&
                (!tq || tk.name.toLowerCase().includes(tq) || who(tk.created_by, "").toLowerCase().includes(tq)),
            );
            if (shown.length === 0) return <EmptyState title={t("common.noMatches")} />;
            return (
              <Table>
                <Table.Header>
                  <Table.Row>
                    <Table.Head>{t("common.name")}</Table.Head>
                    <Table.Head>{t("governance.scope")}</Table.Head>
                    <Table.Head>{t("settings.createdBy")}</Table.Head>
                    <Table.Head>{t("governance.expires")}</Table.Head>
                    <Table.Head>{t("governance.lastUsed")}</Table.Head>
                    <Table.Head>{t("common.created")}</Table.Head>
                    <Table.Head />
                  </Table.Row>
                </Table.Header>
                <Table.Body>
                  {shown.map((tk) => (
                    <Table.Row key={tk.id}>
                      <Table.Cell>{tk.name}</Table.Cell>
                      <Table.Cell>
                        <div className="flex flex-col gap-1">
                          <div>
                            <Badge variant={scopeVariant(tk.scope)}>{t(`governance.scopes.${tk.scope}`)}</Badge>
                          </div>
                          {(tk.scope === "custom" ||
                            (tk.scope === "ai_gateway" && (tk.permissions?.ai_gateway_ids.length ?? 0) > 0)) && (
                            <div className="flex flex-wrap gap-1">
                              {summarizeTokenPermissions(tk.permissions, t)
                                .slice(0, 4)
                                .map((lbl) => (
                                  <span
                                    key={lbl}
                                    className="rounded border border-kumo-hairline bg-kumo-canvas px-1.5 py-0.5 text-[11px] text-kumo-subtle"
                                  >
                                    {lbl}
                                  </span>
                                ))}
                              {summarizeTokenPermissions(tk.permissions, t).length > 4 && (
                                <span className="px-1 py-0.5 text-[11px] text-kumo-subtle">
                                  {`+${summarizeTokenPermissions(tk.permissions, t).length - 4}`}
                                </span>
                              )}
                            </div>
                          )}
                        </div>
                      </Table.Cell>
                      <Table.Cell>
                        <span className="flex flex-wrap items-center gap-2">
                          {who(tk.created_by, t("settings.byToken"))}
                          {tk.creator_is_member === false && <Badge variant="warning">{t("settings.creatorLeft")}</Badge>}
                        </span>
                      </Table.Cell>
                      <Table.Cell className="text-kumo-subtle">
                        {tk.expires_at ? <Time value={tk.expires_at} /> : t("governance.never")}
                      </Table.Cell>
                      <Table.Cell className="text-kumo-subtle">
                        {tk.last_used_at ? <Time value={tk.last_used_at} /> : "—"}
                      </Table.Cell>
                      <Table.Cell>
                        <Time value={tk.created_on} />
                      </Table.Cell>
                      <Table.Cell className="w-px text-right whitespace-nowrap">
                        <Button variant="ghost" size="sm" shape="square" aria-label={t("settings.revoke", { name: tk.name })} onClick={() => setRevoking(tk)}>
                          <TrashIcon size={16} />
                        </Button>
                      </Table.Cell>
                    </Table.Row>
                  ))}
                </Table.Body>
              </Table>
            );
          }}
        </Async>
      </Section>
      <CreateToken open={creating} onOpenChange={setCreating} onCreated={setCreated} canCreateFull={canCreateFull} />
      <ConfirmDelete
        open={revoking !== undefined}
        onOpenChange={(o) => !o && setRevoking(undefined)}
        kind={t("kinds.token")}
        name={revoking?.name ?? ""}
        confirmLabel={t("settings.revokeButton")}
        consequence={t("settings.revokeConsequence")}
        onConfirm={async () => {
          await revoke.mutateAsync(revoking!.id);
        }}
      />
    </div>
  );
}

function CreateToken(props: {
  open: boolean;
  onOpenChange: (o: boolean) => void;
  onCreated: (t: NewToken) => void;
  canCreateFull: boolean;
}) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const gatewaysQuery = useAccountQuery<AiGateway[]>(["ai-gateways"], "/ai-gateway/gateways", {
    enabled: props.open,
  });
  const initialPerms = (): TokenPermissions => presetPermissions("deploy");
  const [name, setName] = useState("");
  const [permissions, setPermissions] = useState<TokenPermissions>(initialPerms);
  const [expiry, setExpiry] = useState<string>("never");
  const create = useChange(
    () =>
      call<NewToken>("/selvedge/tokens", {
        method: "POST",
        json: {
          name: name.trim(),
          permissions,
          ...(expiry !== "never" ? { expires_in_days: Number.parseInt(expiry, 10) } : {}),
        },
      }),
    {
      invalidate: [["tokens"]],
      silentError: true,
    },
  );
  const expiryKeys = ["never", "7", "30", "90", "365"] as const;
  const expiryItems = Object.fromEntries(expiryKeys.map((k) => [k, t(`governance.expiryOptions.${k}`)]));
  const gatewayIds = (gatewaysQuery.data ?? []).map((g) => g.id);
  return (
    <FormDialog
      open={props.open}
      size="lg"
      onOpenChange={(o) => {
        props.onOpenChange(o);
        if (!o) {
          setName("");
          setPermissions(initialPerms());
          setExpiry("never");
        }
      }}
      title={t("settings.createToken")}
      description={t("settings.createTokenHelp")}
      submitLabel={t("common.create")}
      disabled={!name.trim() || isPermissionsEmpty(permissions)}
      onSubmit={async () => {
        props.onCreated(await create.mutateAsync());
      }}
    >
      <div className="grid grid-cols-1 items-start gap-3 sm:grid-cols-2">
        <Input
          label={t("common.name")}
          placeholder={t("settings.tokenNameHint")}
          value={name}
          onChange={(e) => setName(e.target.value)}
          autoComplete="off"
        />
        <Select
          label={t("governance.expires")}
          hideLabel={false}
          className="w-full"
          value={expiry}
          onValueChange={(v) => setExpiry(String(v))}
          items={expiryItems}
        >
          {expiryKeys.map((k) => (
            <Select.Option key={k} value={k}>
              {t(`governance.expiryOptions.${k}`)}
            </Select.Option>
          ))}
        </Select>
      </div>
      <TokenPermissionEditor
        value={permissions}
        onChange={setPermissions}
        canCreateFull={props.canCreateFull}
        gateways={gatewayIds}
      />
    </FormDialog>
  );
}

function Danger({ name }: { name?: string }) {
  const { t } = useTranslation();
  const { account, call } = useAccountApi();
  const navigate = useNavigate();
  const [deleting, setDeleting] = useState(false);
  const remove = useChange(() => call("", { method: "DELETE" }), { silentError: true });
  return (
    <Section title={t("settings.deleteAccount")} description={t("settings.deleteAccountHelp")}>
      <div>
        <Button variant="destructive" icon={TrashIcon} onClick={() => setDeleting(true)} disabled={!name}>
          {t("settings.deleteAccount")}
        </Button>
      </div>
      <ConfirmDelete
        open={deleting}
        onOpenChange={setDeleting}
        kind={t("kinds.account")}
        name={name ?? account}
        consequence={t("settings.deleteAccountConsequence", { name })}
        onConfirm={async () => {
          await remove.mutateAsync();
          await queryClient.invalidateQueries({ queryKey: ["me"] });
          navigate({ to: "/" });
        }}
      />
    </Section>
  );
}
