import { Badge } from "@cloudflare/kumo/components/badge";
import { Banner } from "@cloudflare/kumo/components/banner";
import { Button } from "@cloudflare/kumo/components/button";
import { Input, InputArea } from "@cloudflare/kumo/components/input";
import { Radio } from "@cloudflare/kumo/components/radio";
import { Select } from "@cloudflare/kumo/components/select";
import { Switch } from "@cloudflare/kumo/components/switch";
import { Table } from "@cloudflare/kumo/components/table";
import {
  ArrowCounterClockwiseIcon,
  BroomIcon,
  CheckIcon,
  DownloadSimpleIcon,
  InfoIcon,
  PaperPlaneTiltIcon,
  PencilSimpleIcon,
  PlusIcon,
  TrashIcon,
} from "@phosphor-icons/react";
import { useNavigate, useParams, useSearch } from "@tanstack/react-router";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { Crumbs } from "../../components/Crumbs";
import { ConfirmDelete, FormDialog } from "../../components/dialogs";
import { UrlTabs } from "../../components/TabbedPage";
import { Async, EmptyState, Facts, Mono, Page, Section, Time } from "../../components/ui";
import { useFormat } from "../../lib/format";
import { useAccountApi, useAccountQuery, useChange } from "../../lib/hooks";
import { notifyDone, notifyFailed } from "../../lib/toast";
import type { Consumer, PulledQueueMessage, Queue as QueueInfo, Script } from "../../lib/types";

export function Queue() {
  const { t } = useTranslation();
  const { queue } = useParams({ strict: false }) as { queue: string };
  const search = useSearch({ strict: false }) as { tab?: string };
  const { account, call } = useAccountApi();
  const navigate = useNavigate();
  const info = useAccountQuery<QueueInfo>(["queues", queue], `/queues/${queue}`, { refetchInterval: 10_000 });
  const [dialog, setDialog] = useState<"send" | "batch" | "purge" | "delete" | "settings">();

  const purge = useChange(
    () => call(`/queues/${queue}/purge`, { method: "POST", json: { delete_messages_permanently: true } }),
    {
      done: t("queues.purged"),
      invalidate: [["queues", queue]],
      silentError: true,
    },
  );
  const remove = useChange(() => call(`/queues/${queue}`, { method: "DELETE" }), {
    invalidate: [["queues"]],
    silentError: true,
  });

  const name = info.data?.queue_name ?? queue;

  return (
    <Page
      crumbs={<Crumbs items={[{ label: t("nav.queues"), href: `/accounts/${account}/queues` }]} current={name} />}
      title={name}
      meta={
        info.data?.settings.delivery_paused ? (
          <Badge variant="warning">{t("queues.paused")}</Badge>
        ) : undefined
      }
      actions={
        <>
          <Button variant="primary" icon={PaperPlaneTiltIcon} onClick={() => setDialog("send")}>
            {t("queues.send")}
          </Button>
          <Button variant="secondary" icon={BroomIcon} onClick={() => setDialog("purge")}>
            {t("queues.purge")}
          </Button>
          <Button variant="secondary-destructive" icon={TrashIcon} onClick={() => setDialog("delete")}>
            {t("common.delete")}
          </Button>
        </>
      }
    >
      <Async query={info}>
        {(q) => (
          <UrlTabs
            current={search.tab}
            tabs={[
              {
                value: "overview",
                label: t("queues.tabs.overview"),
                render: () => <OverviewTab queue={q} onEditSettings={() => setDialog("settings")} />,
              },
              {
                value: "consumers",
                label: t("queues.tabs.consumers"),
                render: () => <ConsumersTab queue={q} />,
              },
              {
                value: "messages",
                label: t("queues.tabs.messages"),
                render: () => (
                  <MessagesTab
                    queue={q}
                    onSendSingle={() => setDialog("send")}
                    onSendBatch={() => setDialog("batch")}
                    onGoConsumers={() =>
                      navigate({ to: ".", search: (s: Record<string, unknown>) => ({ ...s, tab: "consumers" }) })
                    }
                  />
                ),
              },
            ]}
          />
        )}
      </Async>

      <SendMessage queue={queue} open={dialog === "send"} onOpenChange={(o) => !o && setDialog(undefined)} />
      <SendBatchDialog queue={queue} open={dialog === "batch"} onOpenChange={(o) => !o && setDialog(undefined)} />
      {dialog === "settings" && info.data && (
        <EditQueueSettingsDialog queue={info.data} onClose={() => setDialog(undefined)} />
      )}
      <ConfirmDelete
        open={dialog === "purge"}
        onOpenChange={(o) => !o && setDialog(undefined)}
        kind={t("kinds.queue")}
        name={name}
        confirmLabel={t("queues.purge")}
        consequence={t("queues.purgeConsequence")}
        onConfirm={async () => {
          await purge.mutateAsync();
        }}
      />
      <ConfirmDelete
        open={dialog === "delete"}
        onOpenChange={(o) => !o && setDialog(undefined)}
        kind={t("kinds.queue")}
        name={name}
        onConfirm={async () => {
          await remove.mutateAsync();
          navigate({ to: "/accounts/$account/queues", params: { account } });
        }}
      />
    </Page>
  );
}

function OverviewTab({ queue: q, onEditSettings }: { queue: QueueInfo; onEditSettings: () => void }) {
  const { t } = useTranslation();
  const f = useFormat();
  return (
    <div className="flex flex-col gap-6">
      <Section
        title={t("queues.details")}
        actions={
          <Button size="sm" variant="secondary" icon={PencilSimpleIcon} onClick={onEditSettings}>
            {t("queues.editSettings")}
          </Button>
        }
      >
        <Facts
          items={[
            [t("common.id"), <Mono key="id">{q.queue_id}</Mono>],
            [t("queues.backlog"), f.number(q.message_backlog_count ?? 0)],
            [
              t("queues.deliveryStatus"),
              <Badge key="st" variant={q.settings.delivery_paused ? "warning" : "success"}>
                {q.settings.delivery_paused ? t("queues.paused") : t("queues.active")}
              </Badge>,
            ],
            [t("queues.deliveryDelay"), t("common.seconds", { count: q.settings.delivery_delay ?? 0 })],
            [t("queues.retention"), t("common.seconds", { count: q.settings.message_retention_period ?? 0 })],
            [t("common.created"), <Time key="c" value={q.created_on} absolute />],
          ]}
        />
      </Section>

      <ConsumersTab queue={q} />
    </div>
  );
}

function ConsumersTab({ queue: q }: { queue: QueueInfo }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [editing, setEditing] = useState<"add" | Consumer>();
  const [removing, setRemoving] = useState<Consumer>();

  const remove = useChange(
    (consumerId: string) => call(`/queues/${q.queue_id}/consumers/${encodeURIComponent(consumerId)}`, { method: "DELETE" }),
    {
      done: t("queues.consumerDeleted"),
      invalidate: [["queues"], ["queues", q.queue_id]],
      silentError: true,
    },
  );

  return (
    <Section
      title={t("queues.consumers")}
      description={t("queues.consumersHelp")}
      actions={
        q.consumers.length === 0 ? (
          <Button size="sm" variant="primary" icon={PlusIcon} onClick={() => setEditing("add")}>
            {t("queues.addConsumer")}
          </Button>
        ) : undefined
      }
      flush
    >
      {q.consumers.length === 0 ? (
        <EmptyState
          title={t("queues.noConsumer")}
          description={t("queues.noConsumerHelp")}
          action={
            <Button size="sm" icon={PlusIcon} onClick={() => setEditing("add")}>
              {t("queues.addConsumer")}
            </Button>
          }
        />
      ) : (
        <Table>
          <Table.Header>
            <Table.Row>
              <Table.Head>{t("queues.consumer")}</Table.Head>
              <Table.Head>{t("common.type")}</Table.Head>
              <Table.Head>{t("queues.batchSize")}</Table.Head>
              <Table.Head>{t("queues.maxRetries")}</Table.Head>
              <Table.Head>{t("queues.maxWait")}</Table.Head>
              <Table.Head>{t("queues.deadLetter")}</Table.Head>
              <Table.Head />
            </Table.Row>
          </Table.Header>
          <Table.Body>
            {q.consumers.map((c) => (
              <Table.Row key={c.consumer_id}>
                <Table.Cell className="font-medium">
                  {c.type === "http_pull" ? t("queues.httpPull") : <Mono>{c.script_name ?? "—"}</Mono>}
                </Table.Cell>
                <Table.Cell>
                  <Badge variant={c.type === "http_pull" ? "info" : "neutral"}>{c.type}</Badge>
                </Table.Cell>
                <Table.Cell>{c.settings.batch_size ?? "—"}</Table.Cell>
                <Table.Cell>{c.settings.max_retries ?? "—"}</Table.Cell>
                <Table.Cell>
                  {c.type === "http_pull"
                    ? c.settings.visibility_timeout_ms !== undefined
                      ? t("common.ms", { count: c.settings.visibility_timeout_ms })
                      : "—"
                    : c.settings.max_wait_time_ms !== undefined
                      ? t("common.ms", { count: c.settings.max_wait_time_ms })
                      : "—"}
                </Table.Cell>
                <Table.Cell>{c.dead_letter_queue ? <Mono>{c.dead_letter_queue}</Mono> : "—"}</Table.Cell>
                <Table.Cell className="w-px text-right whitespace-nowrap">
                  <div className="inline-flex items-center gap-1">
                    <Button
                      size="sm"
                      variant="ghost"
                      shape="square"
                      aria-label={t("queues.editConsumer")}
                      onClick={() => setEditing(c)}
                    >
                      <PencilSimpleIcon size={15} />
                    </Button>
                    <Button
                      size="sm"
                      variant="ghost"
                      shape="square"
                      aria-label={t("queues.deleteConsumer")}
                      onClick={() => setRemoving(c)}
                    >
                      <TrashIcon size={15} />
                    </Button>
                  </div>
                </Table.Cell>
              </Table.Row>
            ))}
          </Table.Body>
        </Table>
      )}

      {editing && (
        <ConsumerEditorDialog
          queue={q}
          existing={editing === "add" ? undefined : editing}
          onClose={() => setEditing(undefined)}
        />
      )}

      <FormDialog
        open={removing !== undefined}
        onOpenChange={(o) => !o && setRemoving(undefined)}
        title={t("queues.deleteConsumer")}
        description={t("queues.deleteConsumerHelp")}
        submitLabel={t("common.remove")}
        destructive
        onSubmit={async () => {
          await remove.mutateAsync(removing!.consumer_id);
        }}
      />
    </Section>
  );
}

function ConsumerEditorDialog({
  queue: q,
  existing,
  onClose,
}: {
  queue: QueueInfo;
  existing?: Consumer;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const scripts = useAccountQuery<Script[]>(["scripts"], "/workers/scripts");
  const allQueues = useAccountQuery<QueueInfo[]>(["queues"], "/queues");

  const [kind, setKind] = useState<"worker" | "http_pull">(
    existing?.type === "http_pull" ? "http_pull" : "worker",
  );
  const [scriptName, setScriptName] = useState(existing?.script_name ?? "");
  const [batchSize, setBatchSize] = useState(String(existing?.settings.batch_size ?? 10));
  const [maxRetries, setMaxRetries] = useState(String(existing?.settings.max_retries ?? 3));
  const [maxWaitMs, setMaxWaitMs] = useState(String(existing?.settings.max_wait_time_ms ?? 5000));
  const [visibilityMs, setVisibilityMs] = useState(String(existing?.settings.visibility_timeout_ms ?? 30000));
  const [retryDelay, setRetryDelay] = useState(String(existing?.settings.retry_delay ?? 0));
  const [dlq, setDlq] = useState(existing?.dead_letter_queue ?? "");

  const chosenScript = scriptName || scripts.data?.[0]?.id || "";
  const otherQueues = (allQueues.data ?? []).filter((item) => item.queue_id !== q.queue_id);

  const save = useChange(
    () => {
      const payload = {
        type: kind,
        ...(kind === "worker" ? { script_name: chosenScript } : {}),
        dead_letter_queue: dlq || null,
        settings: {
          batch_size: Number(batchSize) || 10,
          max_retries: Number(maxRetries) || 0,
          retry_delay: Number(retryDelay) || 0,
          ...(kind === "worker"
            ? { max_wait_time_ms: Number(maxWaitMs) || 5000 }
            : { visibility_timeout_ms: Number(visibilityMs) || 30000 }),
        },
      };
      if (existing) {
        return call(`/queues/${q.queue_id}/consumers/${encodeURIComponent(existing.consumer_id)}`, {
          method: "PUT",
          json: payload,
        });
      }
      return call(`/queues/${q.queue_id}/consumers`, { method: "POST", json: payload });
    },
    {
      done: t("queues.consumerSaved"),
      invalidate: [["queues"], ["queues", q.queue_id]],
      silentError: true,
    },
  );

  const valid = kind === "http_pull" || Boolean(chosenScript);

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={existing ? t("queues.editConsumer") : t("queues.addConsumer")}
      submitLabel={t("common.save")}
      disabled={!valid}
      onSubmit={async () => {
        await save.mutateAsync();
      }}
    >
      <Radio.Group
        legend={t("queues.consumerType")}
        value={kind}
        onValueChange={(v) => setKind(v as "worker" | "http_pull")}
        orientation="horizontal"
      >
        <Radio.Item value="worker" label="Worker" />
        <Radio.Item value="http_pull" label={t("queues.httpPull")} />
      </Radio.Group>

      {kind === "worker" && (
        <Select
          label={t("domains.worker")}
          value={chosenScript || null}
          onValueChange={(v) => v && setScriptName(String(v))}
          items={Object.fromEntries((scripts.data ?? []).map((s) => [s.id, s.id]))}
          loading={scripts.isPending}
        >
          {(scripts.data ?? []).map((s) => (
            <Select.Option key={s.id} value={s.id}>
              {s.id}
            </Select.Option>
          ))}
        </Select>
      )}

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <Input
          label={t("queues.batchSize")}
          type="number"
          min={1}
          max={100}
          value={batchSize}
          onChange={(e) => setBatchSize(e.target.value)}
        />
        <Input
          label={t("queues.maxRetries")}
          type="number"
          min={0}
          max={100}
          value={maxRetries}
          onChange={(e) => setMaxRetries(e.target.value)}
        />
        {kind === "worker" ? (
          <Input
            label={t("queues.maxWait")}
            type="number"
            min={0}
            max={60000}
            value={maxWaitMs}
            onChange={(e) => setMaxWaitMs(e.target.value)}
          />
        ) : (
          <Input
            label={t("queues.visibilityTimeout")}
            type="number"
            min={1000}
            max={43200000}
            value={visibilityMs}
            onChange={(e) => setVisibilityMs(e.target.value)}
          />
        )}
        <Input
          label={t("queues.retryDelay")}
          type="number"
          min={0}
          max={43200}
          value={retryDelay}
          onChange={(e) => setRetryDelay(e.target.value)}
        />
      </div>

      <Select
        label={t("queues.deadLetter")}
        value={dlq}
        onValueChange={(v) => setDlq(String(v))}
        items={{ "": t("queues.noDlq"), ...Object.fromEntries(otherQueues.map((o) => [o.queue_name, o.queue_name])) }}
      >
        <Select.Option value="">{t("queues.noDlq")}</Select.Option>
        {otherQueues.map((o) => (
          <Select.Option key={o.queue_id} value={o.queue_name}>
            {o.queue_name}
          </Select.Option>
        ))}
      </Select>
    </FormDialog>
  );
}

function EditQueueSettingsDialog({ queue: q, onClose }: { queue: QueueInfo; onClose: () => void }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [name, setName] = useState(q.queue_name);
  const [delay, setDelay] = useState(String(q.settings.delivery_delay ?? 0));
  const [retention, setRetention] = useState(String(q.settings.message_retention_period ?? 345600));
  const [paused, setPaused] = useState(Boolean(q.settings.delivery_paused));

  const dNum = Number(delay);
  const rNum = Number(retention);
  const valid =
    /^[a-z0-9][a-z0-9-_]{0,62}$/.test(name.trim()) &&
    Number.isFinite(dNum) &&
    dNum >= 0 &&
    dNum <= 43200 &&
    Number.isFinite(rNum) &&
    rNum >= 60 &&
    rNum <= 1209600;

  const update = useChange(
    () =>
      call(`/queues/${q.queue_id}`, {
        method: "PATCH",
        json: {
          queue_name: name.trim(),
          settings: {
            delivery_delay: Math.round(dNum),
            message_retention_period: Math.round(rNum),
            delivery_paused: paused,
          },
        },
      }),
    {
      done: t("queues.settingsSaved"),
      invalidate: [["queues"], ["queues", q.queue_id]],
      silentError: true,
    },
  );

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={t("queues.editSettings")}
      submitLabel={t("common.save")}
      disabled={!valid}
      onSubmit={async () => {
        await update.mutateAsync();
      }}
    >
      <Input label={t("common.name")} value={name} onChange={(e) => setName(e.target.value)} autoComplete="off" />
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <Input
          label={t("queues.deliveryDelay")}
          description="0 – 43,200 s"
          type="number"
          min={0}
          max={43200}
          value={delay}
          onChange={(e) => setDelay(e.target.value)}
        />
        <Input
          label={t("queues.retention")}
          description="60 – 1,209,600 s"
          type="number"
          min={60}
          max={1209600}
          value={retention}
          onChange={(e) => setRetention(e.target.value)}
        />
      </div>
      <Switch label={t("queues.pauseDelivery")} checked={paused} onClick={() => setPaused((p) => !p)} />
    </FormDialog>
  );
}

function MessagesTab({
  queue: q,
  onSendSingle,
  onSendBatch,
  onGoConsumers,
}: {
  queue: QueueInfo;
  onSendSingle: () => void;
  onSendBatch: () => void;
  onGoConsumers: () => void;
}) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const hasHttpPull = q.consumers.some((c) => c.type === "http_pull");
  const [batchSize, setBatchSize] = useState("10");
  const [visibilityMs, setVisibilityMs] = useState("30000");
  const [messages, setMessages] = useState<PulledQueueMessage[]>([]);

  const pull = useChange(
    () =>
      call<{ messages: PulledQueueMessage[]; message_backlog_count: number }>(`/queues/${q.queue_id}/messages/pull`, {
        method: "POST",
        json: {
          batch_size: Math.max(1, Math.min(100, Number(batchSize) || 10)),
          visibility_timeout_ms: Math.max(1000, Number(visibilityMs) || 30000),
        },
      }),
    {
      invalidate: [["queues", q.queue_id]],
    },
  );

  const settle = async (action: "ack" | "retry", leases: string[]) => {
    if (leases.length === 0) return;
    try {
      const refs = leases.map((lease_id) => ({ lease_id }));
      await call(`/queues/${q.queue_id}/messages/ack`, {
        method: "POST",
        json: action === "ack" ? { acks: refs, retries: [] } : { acks: [], retries: refs },
      });
      setMessages((prev) => prev.filter((m) => !leases.includes(m.lease_id)));
      notifyDone(action === "ack" ? t("queues.acked", { count: leases.length }) : t("queues.retried", { count: leases.length }));
    } catch (e) {
      notifyFailed(e, t);
    }
  };

  return (
    <div className="flex flex-col gap-6">
      <Section
        title={t("queues.produce")}
        description={t("queues.produceHelp")}
        actions={
          <div className="flex items-center gap-2">
            <Button size="sm" variant="primary" icon={PaperPlaneTiltIcon} onClick={onSendSingle}>
              {t("queues.send")}
            </Button>
            <Button size="sm" variant="secondary" icon={PlusIcon} onClick={onSendBatch}>
              {t("queues.sendBatch")}
            </Button>
          </div>
        }
      >
        <p className="text-sm text-kumo-subtle">
          {t("queues.backlogSummary", { count: q.message_backlog_count ?? 0 })}
        </p>
      </Section>

      <Section
        title={t("queues.inspector")}
        description={t("queues.inspectorHelp")}
        actions={
          hasHttpPull && messages.length > 0 ? (
            <div className="flex items-center gap-2">
              <Button
                size="sm"
                variant="secondary"
                icon={CheckIcon}
                onClick={() => settle("ack", messages.map((m) => m.lease_id))}
              >
                {t("queues.ackAll")}
              </Button>
              <Button
                size="sm"
                variant="secondary"
                icon={ArrowCounterClockwiseIcon}
                onClick={() => settle("retry", messages.map((m) => m.lease_id))}
              >
                {t("queues.retryAll")}
              </Button>
            </div>
          ) : undefined
        }
        flush
      >
        {!hasHttpPull ? (
          <div className="p-4">
            <Banner
              variant="default"
              icon={<InfoIcon weight="fill" />}
              title={t("queues.pullNeedsConsumerTitle")}
              description={t("queues.pullNeedsConsumerHelp")}
              action={
                <Button size="sm" variant="secondary" onClick={onGoConsumers}>
                  {t("queues.configureConsumer")}
                </Button>
              }
            />
          </div>
        ) : (
          <>
            <div className="flex flex-wrap items-end gap-3 border-b border-kumo-hairline bg-kumo-canvas/50 px-4 py-3">
              <Input
                label={t("queues.batchSize")}
                type="number"
                min={1}
                max={100}
                value={batchSize}
                onChange={(e) => setBatchSize(e.target.value)}
                className="w-28"
              />
              <Input
                label={t("queues.visibilityTimeout")}
                type="number"
                min={1000}
                value={visibilityMs}
                onChange={(e) => setVisibilityMs(e.target.value)}
                className="w-36"
              />
              <Button
                size="sm"
                variant="primary"
                icon={DownloadSimpleIcon}
                loading={pull.isPending}
                onClick={() =>
                  pull.mutate(undefined, {
                    onSuccess: (res) => {
                      setMessages(res.messages);
                      if (res.messages.length === 0) notifyDone(t("queues.pullEmpty"));
                    },
                  })
                }
              >
                {t("queues.pullMessages")}
              </Button>
            </div>
            {messages.length === 0 ? (
              <EmptyState title={t("queues.noPulled")} description={t("queues.noPulledHelp")} />
            ) : (
              <Table>
                <Table.Header>
                  <Table.Row>
                    <Table.Head>{t("common.id")}</Table.Head>
                    <Table.Head>{t("queues.attempts")}</Table.Head>
                    <Table.Head>{t("queues.body")}</Table.Head>
                    <Table.Head>{t("common.created")}</Table.Head>
                    <Table.Head />
                  </Table.Row>
                </Table.Header>
                <Table.Body>
                  {messages.map((m) => (
                    <Table.Row key={m.lease_id}>
                      <Table.Cell>
                        <Mono className="text-xs">{m.id.slice(0, 12)}</Mono>
                      </Table.Cell>
                      <Table.Cell>
                        <Badge variant={m.attempts > 1 ? "warning" : "neutral"}>{m.attempts}</Badge>
                      </Table.Cell>
                      <Table.Cell className="max-w-md">
                        <pre className="max-h-24 overflow-auto font-mono text-xs">
                          {typeof m.body === "string" ? m.body : JSON.stringify(m.body, null, 2)}
                        </pre>
                      </Table.Cell>
                      <Table.Cell className="text-kumo-subtle">
                        <Time value={m.timestamp_ms} />
                      </Table.Cell>
                      <Table.Cell className="w-px text-right whitespace-nowrap">
                        <div className="inline-flex items-center gap-1">
                          <Button size="sm" variant="secondary" icon={CheckIcon} onClick={() => settle("ack", [m.lease_id])}>
                            {t("queues.ack")}
                          </Button>
                          <Button
                            size="sm"
                            variant="ghost"
                            icon={ArrowCounterClockwiseIcon}
                            onClick={() => settle("retry", [m.lease_id])}
                          >
                            {t("queues.retry")}
                          </Button>
                        </div>
                      </Table.Cell>
                    </Table.Row>
                  ))}
                </Table.Body>
              </Table>
            )}
          </>
        )}
      </Section>
    </div>
  );
}

function SendMessage({ queue, open, onOpenChange }: { queue: string; open: boolean; onOpenChange: (o: boolean) => void }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [kind, setKind] = useState<"json" | "text">("json");
  const [body, setBody] = useState('{ "hello": "world" }');
  const [delay, setDelay] = useState("");
  let parsed: unknown = body;
  let valid = true;
  if (kind === "json") {
    try {
      parsed = JSON.parse(body);
    } catch {
      valid = false;
    }
  }
  const delayValid = delay.trim() === "" || (/^\d+$/.test(delay.trim()) && Number(delay) <= 43200);
  const send = useChange(
    () =>
      call(`/queues/${queue}/messages`, {
        method: "POST",
        json: {
          body: parsed,
          content_type: kind,
          ...(delay.trim() ? { delay_seconds: Number(delay.trim()) } : {}),
        },
      }),
    {
      done: t("queues.sent"),
      invalidate: [["queues", queue]],
      silentError: true,
    },
  );
  return (
    <FormDialog
      open={open}
      onOpenChange={onOpenChange}
      title={t("queues.send")}
      description={t("queues.sendHelp")}
      submitLabel={t("queues.sendButton")}
      disabled={!valid || !delayValid}
      onSubmit={async () => {
        await send.mutateAsync();
      }}
    >
      <Radio.Group legend={t("queues.format")} value={kind} onValueChange={(v) => setKind(v as "json" | "text")} orientation="horizontal">
        <Radio.Item value="json" label="JSON" />
        <Radio.Item value="text" label={t("queues.text")} />
      </Radio.Group>
      <InputArea
        aria-label={t("queues.body")}
        value={body}
        onValueChange={setBody}
        rows={6}
        spellCheck={false}
        className="font-mono"
        error={valid ? undefined : t("queues.invalidJson")}
      />
      <Input
        label={t("queues.delaySeconds")}
        placeholder="0"
        value={delay}
        onChange={(e) => setDelay(e.target.value)}
        inputMode="numeric"
        error={delayValid ? undefined : "0 – 43200"}
      />
    </FormDialog>
  );
}

const BATCH_SAMPLE = JSON.stringify(
  [
    { body: { event: "order.created", id: 1 }, content_type: "json" },
    { body: "plain text message", content_type: "text" },
  ],
  null,
  2,
);

function SendBatchDialog({
  queue,
  open,
  onOpenChange,
}: {
  queue: string;
  open: boolean;
  onOpenChange: (o: boolean) => void;
}) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [text, setText] = useState(BATCH_SAMPLE);

  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    parsed = undefined;
  }
  const valid = Array.isArray(parsed) && parsed.length > 0 && parsed.length <= 100;

  const send = useChange(
    () => call(`/queues/${queue}/messages/batch`, { method: "POST", json: { messages: parsed } }),
    {
      done: () => t("queues.batchSent", { count: Array.isArray(parsed) ? parsed.length : 0 }),
      invalidate: [["queues", queue]],
      silentError: true,
    },
  );

  return (
    <FormDialog
      open={open}
      onOpenChange={(o) => {
        onOpenChange(o);
        if (!o) setText(BATCH_SAMPLE);
      }}
      title={t("queues.sendBatch")}
      description={t("queues.sendBatchHelp")}
      size="xl"
      submitLabel={t("queues.sendButton")}
      disabled={!valid}
      onSubmit={async () => {
        await send.mutateAsync();
      }}
    >
      <InputArea
        aria-label={t("queues.sendBatch")}
        value={text}
        onValueChange={setText}
        rows={10}
        spellCheck={false}
        className="font-mono text-xs"
        error={valid ? undefined : t("queues.invalidJson")}
      />
    </FormDialog>
  );
}
