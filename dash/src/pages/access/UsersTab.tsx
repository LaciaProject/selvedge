import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { Table } from "@cloudflare/kumo/components/table";
import { Text } from "@cloudflare/kumo/components/text";
import {
  ArrowsClockwiseIcon,
  ShieldCheckIcon,
  SignOutIcon,
  UserCircleIcon,
} from "@phosphor-icons/react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { Drawer } from "../../components/Drawer";
import { Async, EmptyState, Facts, Mono, SearchField, Section, Time } from "../../components/ui";
import { useAccountApi, useAccountQuery, useChange } from "../../lib/hooks";
import type { AccessAuthLog, AccessSession, AccessUserSummary } from "../../lib/types";

type UserDrawerTab = "sessions" | "devices" | "activity";

export function UsersTab() {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [search, setSearch] = useState("");
  const [selectedUser, setSelectedUser] = useState<AccessUserSummary>();

  const trimmed = search.trim();
  const usersPath = trimmed ? `/access/users?search=${encodeURIComponent(trimmed)}` : "/access/users";
  const users = useAccountQuery<AccessUserSummary[]>(["access-users", trimmed], usersPath);

  const revokeAllForUser = useChange(
    (email: string) =>
      call<{ email: string; revoked_count: number }>("/access/users/revoke", {
        method: "POST",
        json: { email },
      }),
    {
      done: t("access.usersTab.revokedAllDone"),
      invalidate: [["access-users"], ["access-user-sessions"]],
      silentError: true,
    },
  );

  return (
    <div className="flex flex-col gap-5">
      <Section
        title={t("access.usersTab.title")}
        description={t("access.usersTab.help")}
        count={users.data?.length}
        toolbar={
          <SearchField
            value={search}
            onChange={setSearch}
            placeholder={t("access.usersTab.searchPlaceholder")}
          />
        }
        actions={
          <Button
            size="sm"
            variant="secondary"
            icon={ArrowsClockwiseIcon}
            loading={users.isFetching}
            onClick={() => users.refetch()}
          >
            {t("common.refresh")}
          </Button>
        }
        flush
      >
        <Async
          query={users}
          empty={(rows) => rows.length === 0}
          emptyState={
            <EmptyState
              icon={<UserCircleIcon size={32} />}
              title={t("access.usersTab.empty")}
              description={t("access.usersTab.emptyHelp")}
            />
          }
        >
          {(rows) => (
            <Table>
              <Table.Header>
                <Table.Row>
                  <Table.Head>{t("access.usersTab.userCol")}</Table.Head>
                  <Table.Head>{t("access.usersTab.idpCol")}</Table.Head>
                  <Table.Head>{t("access.usersTab.activeSessionsCol")}</Table.Head>
                  <Table.Head>{t("access.usersTab.devicesCol")}</Table.Head>
                  <Table.Head>{t("access.usersTab.appsCol")}</Table.Head>
                  <Table.Head>{t("access.usersTab.lastSeenCol")}</Table.Head>
                  <Table.Head />
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {rows.map((u) => (
                  <Table.Row key={u.email}>
                    <Table.Cell>
                      <button
                        type="button"
                        onClick={() => setSelectedUser(u)}
                        className="flex flex-col gap-0.5 text-left hover:text-kumo-brand"
                      >
                        <span className="font-medium text-kumo-default">{u.email}</span>
                        {u.name && <span className="text-xs text-kumo-subtle">{u.name}</span>}
                      </button>
                    </Table.Cell>
                    <Table.Cell>
                      <Badge variant="neutral">{u.idp_name || t("access.platformSso")}</Badge>
                    </Table.Cell>
                    <Table.Cell>
                      <Badge
                        variant={u.active_sessions > 0 ? "success" : "neutral"}
                        appearance="dot"
                        className="tabular-nums"
                      >
                        {t("access.usersTab.sessionsCount", { count: u.active_sessions })}
                      </Badge>
                    </Table.Cell>
                    <Table.Cell className="font-mono text-xs tabular-nums">{u.device_count}</Table.Cell>
                    <Table.Cell>
                      <div className="flex flex-wrap gap-1">
                        {u.apps_accessed.slice(0, 2).map((app) => (
                          <Badge key={app} variant="neutral">
                            {app}
                          </Badge>
                        ))}
                        {u.apps_accessed.length > 2 && (
                          <Badge variant="neutral">{`+${u.apps_accessed.length - 2}`}</Badge>
                        )}
                      </div>
                    </Table.Cell>
                    <Table.Cell>
                      <div className="flex flex-col gap-0.5 text-xs">
                        <Time value={u.last_seen_at} />
                        {u.last_ip && <Mono className="text-[11px] text-kumo-subtle">{u.last_ip}</Mono>}
                      </div>
                    </Table.Cell>
                    <Table.Cell className="w-px whitespace-nowrap">
                      <div className="flex items-center justify-end gap-1.5">
                        <Button size="sm" variant="secondary" onClick={() => setSelectedUser(u)}>
                          {t("access.usersTab.inspect")}
                        </Button>
                        {u.active_sessions > 0 && (
                          <Button
                            size="sm"
                            variant="destructive"
                            icon={SignOutIcon}
                            loading={revokeAllForUser.isPending}
                            onClick={() => revokeAllForUser.mutate(u.email)}
                          >
                            {t("access.usersTab.revokeAllShort")}
                          </Button>
                        )}
                      </div>
                    </Table.Cell>
                  </Table.Row>
                ))}
              </Table.Body>
            </Table>
          )}
        </Async>
      </Section>

      {selectedUser && (
        <UserDetailDrawer user={selectedUser} onClose={() => setSelectedUser(undefined)} />
      )}
    </div>
  );
}

function UserDetailDrawer({ user, onClose }: { user: AccessUserSummary; onClose: () => void }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [tab, setTab] = useState<UserDrawerTab>("sessions");

  const sessions = useAccountQuery<AccessSession[]>(
    ["access-user-sessions", user.email],
    `/access/users/sessions?email=${encodeURIComponent(user.email)}&limit=100`,
  );
  const logs = useAccountQuery<AccessAuthLog[]>(
    ["access-logs", "user", user.email],
    `/access/logs?email=${encodeURIComponent(user.email)}&limit=50`,
  );

  const revokeOne = useChange(
    (sid: string) => call(`/access/sessions/${encodeURIComponent(sid)}/revoke`, { method: "POST" }),
    {
      done: t("access.usersTab.revokedOneDone"),
      invalidate: [["access-user-sessions", user.email], ["access-users"]],
      silentError: true,
    },
  );

  const revokeAll = useChange(
    () =>
      call("/access/users/revoke", {
        method: "POST",
        json: { email: user.email },
      }),
    {
      done: t("access.usersTab.revokedAllDone"),
      invalidate: [["access-user-sessions", user.email], ["access-users"]],
      silentError: true,
    },
  );

  const sessionList = sessions.data ?? [];
  const activeCount = sessionList.filter((s) => s.active).length;

  // Deduplicate devices seen across this user's sessions.
  const devices = (() => {
    const map = new Map<
      string,
      {
        key: string;
        os: string;
        browser: string;
        type: string;
        ua: string | null;
        lastIp: string | null;
        lastSeen: string;
        activeSessions: number;
        totalSessions: number;
      }
    >();
    for (const s of sessionList) {
      const key = `${s.device_os}|${s.device_browser}|${s.device_type}`;
      const existing = map.get(key);
      if (!existing) {
        map.set(key, {
          key,
          os: s.device_os,
          browser: s.device_browser,
          type: s.device_type,
          ua: s.user_agent,
          lastIp: s.client_ip,
          lastSeen: s.last_seen_at,
          activeSessions: s.active ? 1 : 0,
          totalSessions: 1,
        });
      } else {
        existing.totalSessions += 1;
        if (s.active) existing.activeSessions += 1;
        if (s.last_seen_at > existing.lastSeen) {
          existing.lastSeen = s.last_seen_at;
          existing.lastIp = s.client_ip;
        }
      }
    }
    return [...map.values()];
  })();

  return (
    <Drawer
      open
      onOpenChange={(o) => !o && onClose()}
      title={user.name || user.email}
      description={user.email}
      size="xl"
      actions={
        activeCount > 0 ? (
          <Button
            size="sm"
            variant="destructive"
            icon={SignOutIcon}
            loading={revokeAll.isPending}
            onClick={() => revokeAll.mutate()}
          >
            {t("access.usersTab.revokeAll")}
          </Button>
        ) : undefined
      }
    >
      <div className="flex flex-col gap-5">
        <Facts
          items={[
            { label: t("access.usersTab.idpCol"), value: user.idp_name || t("access.platformSso") },
            {
              label: t("access.usersTab.activeSessionsCol"),
              value: (
                <Badge variant={activeCount > 0 ? "success" : "neutral"} appearance="dot">
                  {t("access.usersTab.sessionsCount", { count: activeCount })}
                </Badge>
              ),
            },
            { label: t("access.usersTab.devicesCol"), value: String(devices.length || user.device_count) },
            { label: t("access.usersTab.lastIp"), value: user.last_ip ? <Mono>{user.last_ip}</Mono> : "—" },
          ]}
        />

        <div className="flex items-center gap-1 border-b border-kumo-line">
          {(["sessions", "devices", "activity"] as const).map((k) => (
            <button
              key={k}
              type="button"
              onClick={() => setTab(k)}
              className={`border-b-2 px-3 py-2 text-sm font-medium transition-colors ${
                tab === k
                  ? "border-kumo-brand text-kumo-default"
                  : "border-transparent text-kumo-subtle hover:text-kumo-default"
              }`}
            >
              {t(`access.usersTab.drawerTabs.${k}`)}
            </button>
          ))}
        </div>

        {tab === "sessions" && (
          <Async
            query={sessions}
            empty={(list) => list.length === 0}
            emptyState={
              <EmptyState
                icon={<ShieldCheckIcon size={28} />}
                title={t("access.usersTab.noSessions")}
                description={t("access.usersTab.noSessionsHelp")}
              />
            }
          >
            {(list) => (
              <div className="overflow-x-auto rounded-lg border border-kumo-line">
                <Table>
                  <Table.Header>
                    <Table.Row>
                      <Table.Head>{t("access.usersTab.appCol")}</Table.Head>
                      <Table.Head>{t("access.usersTab.deviceCol")}</Table.Head>
                      <Table.Head>{t("access.usersTab.ipCol")}</Table.Head>
                      <Table.Head>{t("access.usersTab.expiresCol")}</Table.Head>
                      <Table.Head>{t("common.status")}</Table.Head>
                      <Table.Head />
                    </Table.Row>
                  </Table.Header>
                  <Table.Body>
                    {list.map((s) => (
                      <Table.Row key={s.id}>
                        <Table.Cell>
                          <div className="flex flex-col gap-0.5">
                            <span className="font-medium text-kumo-default">{s.app_name || s.app_id}</span>
                            <Mono className="text-[11px] text-kumo-subtle">{s.app_domain}</Mono>
                          </div>
                        </Table.Cell>
                        <Table.Cell>
                          <div className="flex flex-col gap-0.5 text-xs">
                            <span>{`${s.device_os} · ${s.device_browser}`}</span>
                            <span className="text-kumo-subtle">{s.device_type}</span>
                          </div>
                        </Table.Cell>
                        <Table.Cell>
                          <Mono className="text-xs">{s.client_ip || "—"}</Mono>
                        </Table.Cell>
                        <Table.Cell className="text-xs">
                          <Time value={s.expires_at} />
                        </Table.Cell>
                        <Table.Cell>
                          {s.active ? (
                            <Badge variant="success" appearance="dot">
                              {t("access.usersTab.statusActive")}
                            </Badge>
                          ) : s.revoked_at ? (
                            <Badge variant="error">{t("access.usersTab.statusRevoked")}</Badge>
                          ) : (
                            <Badge variant="neutral">{t("access.usersTab.statusExpired")}</Badge>
                          )}
                        </Table.Cell>
                        <Table.Cell className="w-px whitespace-nowrap text-right">
                          {s.active && (
                            <Button
                              size="sm"
                              variant="destructive"
                              loading={revokeOne.isPending}
                              onClick={() => revokeOne.mutate(s.id)}
                            >
                              {t("access.usersTab.revokeOne")}
                            </Button>
                          )}
                        </Table.Cell>
                      </Table.Row>
                    ))}
                  </Table.Body>
                </Table>
              </div>
            )}
          </Async>
        )}

        {tab === "devices" && (
          <div className="flex flex-col gap-3">
            {devices.length === 0 ? (
              <EmptyState
                icon={<ShieldCheckIcon size={28} />}
                title={t("access.usersTab.noDevices")}
                description={t("access.usersTab.noSessionsHelp")}
              />
            ) : (
              <div className="overflow-x-auto rounded-lg border border-kumo-line">
                <Table>
                  <Table.Header>
                    <Table.Row>
                      <Table.Head>{t("access.usersTab.deviceCol")}</Table.Head>
                      <Table.Head>{t("access.usersTab.deviceTypeCol")}</Table.Head>
                      <Table.Head>{t("access.usersTab.activeSessionsCol")}</Table.Head>
                      <Table.Head>{t("access.usersTab.lastSeenCol")}</Table.Head>
                    </Table.Row>
                  </Table.Header>
                  <Table.Body>
                    {devices.map((d) => (
                      <Table.Row key={d.key}>
                        <Table.Cell>
                          <div className="flex flex-col gap-0.5">
                            <span className="font-medium text-kumo-default">{`${d.os} · ${d.browser}`}</span>
                            {d.ua && (
                              <Text variant="secondary" size="xs" className="max-w-md truncate font-mono">
                                {d.ua}
                              </Text>
                            )}
                          </div>
                        </Table.Cell>
                        <Table.Cell>
                          <Badge variant="neutral">{d.type}</Badge>
                        </Table.Cell>
                        <Table.Cell>
                          <Badge variant={d.activeSessions > 0 ? "success" : "neutral"} appearance="dot">
                            {`${d.activeSessions} / ${d.totalSessions}`}
                          </Badge>
                        </Table.Cell>
                        <Table.Cell>
                          <div className="flex flex-col gap-0.5 text-xs">
                            <Time value={d.lastSeen} />
                            {d.lastIp && <Mono className="text-[11px] text-kumo-subtle">{d.lastIp}</Mono>}
                          </div>
                        </Table.Cell>
                      </Table.Row>
                    ))}
                  </Table.Body>
                </Table>
              </div>
            )}
          </div>
        )}

        {tab === "activity" && (
          <Async
            query={logs}
            empty={(list) => list.length === 0}
            emptyState={
              <EmptyState
                icon={<ShieldCheckIcon size={28} />}
                title={t("access.usersTab.noActivity")}
                description={t("access.usersTab.noActivityHelp")}
              />
            }
          >
            {(list) => (
              <div className="overflow-x-auto rounded-lg border border-kumo-line">
                <Table>
                  <Table.Header>
                    <Table.Row>
                      <Table.Head>{t("access.usersTab.timeCol")}</Table.Head>
                      <Table.Head>{t("access.usersTab.appCol")}</Table.Head>
                      <Table.Head>{t("access.usersTab.outcomeCol")}</Table.Head>
                      <Table.Head>{t("access.usersTab.policyCol")}</Table.Head>
                      <Table.Head>{t("access.usersTab.ipCol")}</Table.Head>
                    </Table.Row>
                  </Table.Header>
                  <Table.Body>
                    {list.map((entry) => (
                      <Table.Row key={entry.id}>
                        <Table.Cell className="whitespace-nowrap text-xs">
                          <Time value={entry.created_at} />
                        </Table.Cell>
                        <Table.Cell>
                          <div className="flex flex-col gap-0.5">
                            <span className="text-xs font-medium">{entry.app_name || entry.domain}</span>
                            <Mono className="text-[11px] text-kumo-subtle">{entry.domain}</Mono>
                          </div>
                        </Table.Cell>
                        <Table.Cell>
                          <Badge
                            variant={
                              entry.outcome === "allow" || entry.outcome === "bypass"
                                ? "success"
                                : entry.outcome === "deny" || entry.outcome === "revoked"
                                  ? "error"
                                  : "neutral"
                            }
                          >
                            {entry.outcome}
                          </Badge>
                        </Table.Cell>
                        <Table.Cell className="text-xs text-kumo-subtle">{entry.policy_name || "—"}</Table.Cell>
                        <Table.Cell>
                          <Mono className="text-xs">{entry.client_ip || "—"}</Mono>
                        </Table.Cell>
                      </Table.Row>
                    ))}
                  </Table.Body>
                </Table>
              </div>
            )}
          </Async>
        )}
      </div>
    </Drawer>
  );
}
