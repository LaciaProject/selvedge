import { Badge } from "@cloudflare/kumo/components/badge";
import { Banner } from "@cloudflare/kumo/components/banner";
import { Button } from "@cloudflare/kumo/components/button";
import { ClipboardText } from "@cloudflare/kumo/components/clipboard-text";
import { Code } from "@cloudflare/kumo/components/code";
import { Dialog } from "@cloudflare/kumo/components/dialog";
import { Input } from "@cloudflare/kumo/components/input";
import { Select } from "@cloudflare/kumo/components/select";
import { Table } from "@cloudflare/kumo/components/table";
import { Text } from "@cloudflare/kumo/components/text";
import { ArrowsClockwiseIcon, KeyIcon, PlusIcon, TrashIcon } from "@phosphor-icons/react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { ConfirmDelete, FormDialog } from "../../components/dialogs";
import { Drawer } from "../../components/Drawer";
import { Async, CopyChip, EmptyState, Facts, Mono, SearchField, Section, Time } from "../../components/ui";
import { useAccountApi, useAccountQuery, useChange } from "../../lib/hooks";
import type {
  AccessApp,
  AccessAuthLog,
  AccessJwk,
  AccessServiceToken,
  NewAccessServiceToken,
} from "../../lib/types";

export function TokensTab() {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const tokens = useAccountQuery<AccessServiceToken[]>(["access-tokens"], "/access/service_tokens");
  const [creating, setCreating] = useState(false);
  const [created, setCreated] = useState<NewAccessServiceToken>();
  const [revoking, setRevoking] = useState<AccessServiceToken>();
  const [filter, setFilter] = useState("");

  const revoke = useChange((id: string) => call(`/access/service_tokens/${id}`, { method: "DELETE" }), {
    done: t("access.tokenDeleted"),
    invalidate: [["access-tokens"]],
    silentError: true,
  });

  const q = filter.trim().toLowerCase();

  return (
    <div className="flex flex-col gap-6">
      <Section
        title={t("access.tokensTitle")}
        description={t("access.tokensHelp")}
        count={tokens.data?.length}
        toolbar={
          (tokens.data?.length ?? 0) > 0 ? (
            <SearchField value={filter} onChange={setFilter} placeholder={t("common.search")} />
          ) : undefined
        }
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
          {(list) => {
            const shown = q
              ? list.filter((tok) => tok.name.toLowerCase().includes(q) || tok.client_id.toLowerCase().includes(q))
              : list;
            if (shown.length === 0) return <EmptyState title={t("common.noMatches")} />;
            return (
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
                  {shown.map((tok) => (
                    <Table.Row key={tok.id}>
                      <Table.Cell className="font-medium">{tok.name}</Table.Cell>
                      <Table.Cell>
                        <CopyChip value={tok.client_id} />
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
            );
          }}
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

export function AuthLogsTab() {
  const { t } = useTranslation();
  const apps = useAccountQuery<AccessApp[]>(["access-apps"], "/access/apps");
  const [appId, setAppId] = useState("all");
  const [outcome, setOutcome] = useState("all");
  const [search, setSearch] = useState("");
  const [selectedLog, setSelectedLog] = useState<AccessAuthLog>();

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

  const q = search.trim().toLowerCase();

  return (
    <Section
      title={t("access.logsTitle")}
      description={t("access.logsHelp")}
      count={logs.data?.length}
      toolbar={
        <div className="flex w-full flex-wrap items-center justify-between gap-2">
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
          <SearchField value={search} onChange={setSearch} placeholder={t("common.search")} className="max-w-xs" />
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
        {(list) => {
          const shown = q
            ? list.filter(
                (e) =>
                  e.app_name.toLowerCase().includes(q) ||
                  e.domain.toLowerCase().includes(q) ||
                  (e.user_email ?? "").toLowerCase().includes(q) ||
                  (e.client_ip ?? "").toLowerCase().includes(q) ||
                  (e.policy_name ?? "").toLowerCase().includes(q),
              )
            : list;
          if (shown.length === 0) return <EmptyState title={t("common.noMatches")} />;
          return (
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
                {shown.map((entry) => (
                  <Table.Row key={entry.id}>
                    <Table.Cell className="whitespace-nowrap">
                      <button
                        type="button"
                        className="text-left text-kumo-link hover:underline"
                        onClick={() => setSelectedLog(entry)}
                      >
                        <Time value={entry.created_at} />
                      </button>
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
          );
        }}
      </Async>

      {selectedLog && (
        <Drawer
          open
          onOpenChange={(o) => !o && setSelectedLog(undefined)}
          title={selectedLog.app_name}
          description={<Time value={selectedLog.created_at} absolute />}
          actions={<CopyChip value={JSON.stringify(selectedLog, null, 2)} label={t("common.copy")} />}
          footer={
            <>
              <span />
              <Button type="button" variant="secondary" onClick={() => setSelectedLog(undefined)}>
                {t("common.close")}
              </Button>
            </>
          }
        >
          <div className="flex flex-col gap-5">
            <Facts
              items={[
                [t("access.logsApp"), selectedLog.app_name],
                [t("domains.title"), <Mono key="d">{selectedLog.domain}</Mono>],
                [
                  t("access.logsOutcome"),
                  <Badge key="o" variant={logOutcomeVariant(selectedLog.outcome)}>
                    {t(`access.logOutcomes.${selectedLog.outcome}`, { defaultValue: selectedLog.outcome })}
                  </Badge>,
                ],
                [t("access.logsIdentity"), selectedLog.user_email ?? selectedLog.service_token_id ?? "—"],
                [t("access.logsPolicy"), selectedLog.policy_name ?? "—"],
                [
                  t("access.logsSource"),
                  `${selectedLog.client_ip ?? "—"}${selectedLog.country ? ` (${selectedLog.country})` : ""}`,
                ],
              ]}
            />
            <div className="flex flex-col gap-1.5">
              <span className="text-sm font-medium">{t("logs.rawEvent")}</span>
              <pre className="max-h-80 overflow-auto rounded-lg border border-kumo-hairline bg-kumo-canvas p-3 font-mono text-xs">
                {JSON.stringify(selectedLog, null, 2)}
              </pre>
            </div>
          </div>
        </Drawer>
      )}
    </Section>
  );
}

export function CertsTab() {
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
    // Public JWKS is served on the same host at /cdn-cgi/access/certs (alg: RS256 / EdDSA)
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
                      <ClipboardText text={k.x ?? k.n ?? ""} size="sm" />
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
