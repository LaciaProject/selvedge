import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { DropdownMenu } from "@cloudflare/kumo/components/dropdown";
import { Input, InputArea } from "@cloudflare/kumo/components/input";
import { Link } from "@cloudflare/kumo/components/link";
import { Pagination } from "@cloudflare/kumo/components/pagination";
import { Table } from "@cloudflare/kumo/components/table";
import {
  CheckCircleIcon,
  ClockIcon,
  DotsThreeIcon,
  PaperPlaneTiltIcon,
  PencilSimpleIcon,
  PlusIcon,
  TrashIcon,
  WarningCircleIcon,
} from "@phosphor-icons/react";
import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { useNavigate, useParams } from "@tanstack/react-router";
import { type ReactNode, useState } from "react";
import { useTranslation } from "react-i18next";

import { BulkBar, RowCheck } from "../../components/BulkBar";
import { Crumbs } from "../../components/Crumbs";
import { ConfirmDelete, FormDialog } from "../../components/dialogs";
import { Drawer } from "../../components/Drawer";
import { CopyChip, EmptyState, ErrorBanner, Facts, Loading, Mono, Page, SearchField, Section, Time } from "../../components/ui";
import { accountPath, apiPage } from "../../lib/api";
import { useAccountApi, useAccountQuery, useChange } from "../../lib/hooks";
import type { Workflow as WorkflowInfo, WorkflowInstance } from "../../lib/types";
import { WorkflowEditorDialog } from "./Workflows";

const PER_PAGE = 25;
const ACTIONS = ["pause", "resume", "terminate", "restart"] as const;
const STATUS_FILTERS = ["all", "running", "queued", "complete", "errored", "paused", "waiting", "terminated"] as const;

function statusVariant(s: string) {
  if (s === "complete") return "success" as const;
  if (s === "errored" || s === "terminated") return "error" as const;
  if (s === "paused" || s === "waiting") return "warning" as const;
  return "info" as const;
}

/** JSON text, or undefined if it is not JSON. Empty text is `{}`. */
function parseJson(text: string): { ok: boolean; value?: unknown } {
  if (!text.trim()) return { ok: true, value: {} };
  try {
    return { ok: true, value: JSON.parse(text) };
  } catch {
    return { ok: false };
  }
}

export function Workflow() {
  const { t } = useTranslation();
  const { workflow } = useParams({ strict: false }) as { workflow: string };
  const { account, call } = useAccountApi();
  const navigate = useNavigate();
  const [page, setPage] = useState(1);
  const [statusFilter, setStatusFilter] = useState<string>("all");
  const [searchId, setSearchId] = useState("");
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [confirmBatchDelete, setConfirmBatchDelete] = useState(false);
  const [editingWorkflow, setEditingWorkflow] = useState(false);
  const [deletingWorkflow, setDeletingWorkflow] = useState(false);

  const base = `/workflows/${encodeURIComponent(workflow)}`;
  const info = useAccountQuery<WorkflowInfo>(["workflow", workflow], base);
  const instances = useQuery({
    queryKey: [account, "workflow-instances", workflow, page],
    queryFn: () => apiPage<WorkflowInstance[]>(accountPath(account, `${base}/instances`), { query: { page, per_page: PER_PAGE } }),
    placeholderData: keepPreviousData,
    refetchInterval: 10_000,
  });
  const [dialog, setDialog] = useState<{ kind: "create" } | { kind: "event"; id: string } | { kind: "details"; id: string }>();

  const act = useChange(
    ({ id, status }: { id: string; status: string }) =>
      call(`${base}/instances/${encodeURIComponent(id)}/status`, { method: "PATCH", json: { status } }),
    {
      done: (_, v) => t(`workflows.did.${v.status}`),
      invalidate: [["workflow-instances", workflow], ["workflow-instance", workflow]],
    },
  );

  const batchDelete = useChange(
    (ids: string[]) => call(`${base}/instances/batch/delete`, { method: "POST", json: { instances: ids } }),
    {
      done: (_, ids) => t("workflows.batchDeleted", { count: ids.length }),
      invalidate: [["workflow-instances", workflow]],
      silentError: true,
    },
  );

  const deleteWf = useChange(() => call(base, { method: "DELETE" }), {
    done: t("workflows.deleted", { name: workflow }),
    invalidate: [["workflows"]],
    silentError: true,
  });

  const rows = instances.data?.result ?? [];
  const needle = searchId.trim().toLowerCase();
  const filtered = rows.filter(
    (i) => (statusFilter === "all" || i.status === statusFilter) && (!needle || i.id.toLowerCase().includes(needle)),
  );
  const allChecked = filtered.length > 0 && filtered.every((i) => selected.has(i.id));

  return (
    <Page
      crumbs={<Crumbs items={[{ label: t("nav.workflows"), href: `/accounts/${account}/workflows` }]} current={workflow} />}
      title={workflow}
      description={
        info.data ? (
          <span className="inline-flex flex-wrap items-center gap-2">
            <Link href={`/accounts/${account}/workers/${encodeURIComponent(info.data.script_name)}`}>
              {info.data.script_name}
            </Link>
            <span>·</span>
            <Mono>{info.data.class_name}</Mono>
          </span>
        ) : undefined
      }
      actions={
        <>
          <Button variant="primary" icon={PlusIcon} onClick={() => setDialog({ kind: "create" })}>
            {t("workflows.trigger")}
          </Button>
          {info.data && (
            <Button variant="secondary" icon={PencilSimpleIcon} onClick={() => setEditingWorkflow(true)}>
              {t("common.edit")}
            </Button>
          )}
          <Button variant="secondary-destructive" icon={TrashIcon} onClick={() => setDeletingWorkflow(true)}>
            {t("common.delete")}
          </Button>
        </>
      }
    >
      <Section
        title={t("workflows.instances")}
        count={instances.data?.result_info?.total_count ?? rows.length}
        toolbar={
          <div className="flex w-full flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-1">
              {STATUS_FILTERS.map((st) => (
                <Button
                  key={st}
                  size="sm"
                  variant={statusFilter === st ? "primary" : "ghost"}
                  onClick={() => setStatusFilter(st)}
                >
                  {st === "all" ? t("logs.all") : t(`workflows.statuses.${st}`, { defaultValue: st })}
                </Button>
              ))}
            </div>
            <SearchField value={searchId} onChange={setSearchId} placeholder={t("workflows.filterInstance")} className="max-w-xs" />
          </div>
        }
        flush
      >
        <BulkBar count={selected.size} onClear={() => setSelected(new Set())}>
          <Button
            type="button"
            size="sm"
            variant="secondary-destructive"
            icon={TrashIcon}
            onClick={() => setConfirmBatchDelete(true)}
          >
            {t("bulk.deleteSelected")}
          </Button>
        </BulkBar>

        {instances.isPending ? (
          <Loading />
        ) : instances.isError ? (
          <ErrorBanner error={instances.error} onRetry={() => instances.refetch()} />
        ) : rows.length === 0 ? (
          <EmptyState title={t("workflows.noInstances")} />
        ) : filtered.length === 0 ? (
          <EmptyState title={t("common.noMatches")} />
        ) : (
          <>
            <Table>
              <Table.Header>
                <Table.Row>
                  <Table.Head className="w-9">
                    <RowCheck
                      checked={allChecked}
                      indeterminate={selected.size > 0 && !allChecked}
                      label={t("bulk.selectAll")}
                      onChange={(checked) => {
                        if (checked) setSelected(new Set(filtered.map((i) => i.id)));
                        else setSelected(new Set());
                      }}
                    />
                  </Table.Head>
                  <Table.Head>{t("common.id")}</Table.Head>
                  <Table.Head>{t("workflows.status")}</Table.Head>
                  <Table.Head>{t("common.created")}</Table.Head>
                  <Table.Head />
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {filtered.map((i) => (
                  <Table.Row key={i.id}>
                    <Table.Cell className="w-9">
                      <RowCheck
                        checked={selected.has(i.id)}
                        label={i.id}
                        onChange={(checked) => {
                          setSelected((prev) => {
                            const next = new Set(prev);
                            if (checked) next.add(i.id);
                            else next.delete(i.id);
                            return next;
                          });
                        }}
                      />
                    </Table.Cell>
                    <Table.Cell>
                      <button type="button" className="text-kumo-link hover:underline" onClick={() => setDialog({ kind: "details", id: i.id })}>
                        <Mono>{i.id}</Mono>
                      </button>
                    </Table.Cell>
                    <Table.Cell>
                      <Badge variant={statusVariant(i.status)}>{t(`workflows.statuses.${i.status}`, { defaultValue: i.status })}</Badge>
                    </Table.Cell>
                    <Table.Cell>
                      <Time value={i.created_on} />
                    </Table.Cell>
                    <Table.Cell className="w-px text-right whitespace-nowrap">
                      <DropdownMenu>
                        <DropdownMenu.Trigger
                          render={
                            <Button variant="ghost" size="sm" shape="square" aria-label={t("common.actions")}>
                              <DotsThreeIcon size={18} />
                            </Button>
                          }
                        />
                        <DropdownMenu.Content>
                          {ACTIONS.map((a) => (
                            <DropdownMenu.Item
                              key={a}
                              variant={a === "terminate" ? "danger" : "default"}
                              onClick={() => act.mutate({ id: i.id, status: a })}
                            >
                              {t(`workflows.actions.${a}`)}
                            </DropdownMenu.Item>
                          ))}
                          <DropdownMenu.Item onClick={() => setDialog({ kind: "event", id: i.id })}>
                            {t("workflows.sendEvent")}
                          </DropdownMenu.Item>
                        </DropdownMenu.Content>
                      </DropdownMenu>
                    </Table.Cell>
                  </Table.Row>
                ))}
              </Table.Body>
            </Table>
            <div className="border-t border-kumo-hairline p-2">
              <Pagination
                page={page}
                setPage={(p) => {
                  setSelected(new Set());
                  setPage(p);
                }}
                perPage={PER_PAGE}
                totalCount={instances.data.result_info?.total_count ?? rows.length}
                controls="simple"
              />
            </div>
          </>
        )}
      </Section>

      {dialog?.kind === "create" && <Trigger workflow={workflow} onClose={() => setDialog(undefined)} />}
      {dialog?.kind === "event" && <SendEvent workflow={workflow} instance={dialog.id} onClose={() => setDialog(undefined)} />}
      {dialog?.kind === "details" && (
        <InstanceTimelineDrawer
          workflow={workflow}
          instance={dialog.id}
          onAction={(status) => act.mutate({ id: dialog.id, status })}
          onSendEvent={() => setDialog({ kind: "event", id: dialog.id })}
          onClose={() => setDialog(undefined)}
        />
      )}

      {editingWorkflow && info.data && (
        <WorkflowEditorDialog existing={info.data} onClose={() => setEditingWorkflow(false)} />
      )}

      <FormDialog
        open={confirmBatchDelete}
        onOpenChange={setConfirmBatchDelete}
        title={t("workflows.batchDeleteTitle", { count: selected.size })}
        description={t("workflows.batchDeleteHelp", { count: selected.size })}
        submitLabel={t("bulk.deleteSelected")}
        destructive
        onSubmit={async () => {
          await batchDelete.mutateAsync(Array.from(selected));
          setSelected(new Set());
        }}
      />

      <ConfirmDelete
        open={deletingWorkflow}
        onOpenChange={setDeletingWorkflow}
        kind={t("kinds.workflow")}
        name={workflow}
        onConfirm={async () => {
          await deleteWf.mutateAsync();
          navigate({ to: "/accounts/$account/workflows", params: { account } });
        }}
      />
    </Page>
  );
}

function Trigger({ workflow, onClose }: { workflow: string; onClose: () => void }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [id, setId] = useState("");
  const [params, setParams] = useState("{}");
  const parsed = parseJson(params);
  const create = useChange(
    () =>
      call(`/workflows/${encodeURIComponent(workflow)}/instances`, {
        method: "POST",
        json: { instance_id: id.trim() || undefined, params: parsed.value },
      }),
    { done: t("workflows.triggered"), invalidate: [["workflow-instances", workflow]], silentError: true },
  );
  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={t("workflows.trigger")}
      submitLabel={t("workflows.triggerButton")}
      disabled={!parsed.ok}
      onSubmit={async () => {
        await create.mutateAsync();
      }}
    >
      <Input label={t("workflows.instanceId")} description={t("workflows.instanceIdHelp")} value={id} onChange={(e) => setId(e.target.value)} />
      <InputArea
        label={t("workflows.params")}
        value={params}
        onValueChange={setParams}
        rows={6}
        className="font-mono"
        spellCheck={false}
        error={parsed.ok ? undefined : t("queues.invalidJson")}
      />
    </FormDialog>
  );
}

function SendEvent({ workflow, instance, onClose }: { workflow: string; instance: string; onClose: () => void }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [type, setType] = useState("");
  const [payload, setPayload] = useState("{}");
  const parsed = parseJson(payload);
  const send = useChange(
    () =>
      call(
        `/workflows/${encodeURIComponent(workflow)}/instances/${encodeURIComponent(instance)}/events/${encodeURIComponent(type.trim())}`,
        { method: "POST", json: parsed.value },
      ),
    { done: t("workflows.eventSent"), invalidate: [["workflow-instances", workflow]], silentError: true },
  );
  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={t("workflows.sendEvent")}
      submitLabel={t("queues.sendButton")}
      disabled={!type.trim() || !parsed.ok}
      onSubmit={async () => {
        await send.mutateAsync();
      }}
    >
      <Input label={t("workflows.eventType")} value={type} onChange={(e) => setType(e.target.value)} />
      <InputArea
        label={t("workflows.payload")}
        value={payload}
        onValueChange={setPayload}
        rows={6}
        className="font-mono"
        spellCheck={false}
        error={parsed.ok ? undefined : t("queues.invalidJson")}
      />
    </FormDialog>
  );
}

type WorkflowStep = {
  name?: string;
  type?: string;
  start?: string;
  end?: string;
  success?: boolean;
  output?: unknown;
  error?: unknown;
  attempts?: { start?: string; end?: string; success?: boolean; error?: unknown }[];
};

type InstanceDetailPayload = {
  status?: string;
  start?: string;
  end?: string;
  params?: unknown;
  output?: unknown;
  error?: unknown;
  steps?: WorkflowStep[];
  [k: string]: unknown;
};

function formatDurationMs(start?: string, end?: string): string | undefined {
  if (!start || !end) return undefined;
  const ms = Date.parse(end) - Date.parse(start);
  if (!Number.isFinite(ms) || ms < 0) return undefined;
  if (ms < 1000) return `${ms} ms`;
  return `${(ms / 1000).toFixed(2)} s`;
}

function InstanceTimelineDrawer({
  workflow,
  instance,
  onAction,
  onSendEvent,
  onClose,
}: {
  workflow: string;
  instance: string;
  onAction: (status: string) => void;
  onSendEvent: () => void;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const { account } = useAccountApi();
  const [view, setView] = useState<"timeline" | "json">("timeline");

  const details = useQuery({
    queryKey: [account, "workflow-instance", workflow, instance],
    queryFn: () =>
      apiPage<InstanceDetailPayload>(
        accountPath(account, `/workflows/${encodeURIComponent(workflow)}/instances/${encodeURIComponent(instance)}`),
      ),
    refetchInterval: 5_000,
  });

  const data = details.data?.result;
  const steps = Array.isArray(data?.steps) ? data.steps : [];

  return (
    <Drawer
      open
      onOpenChange={(o) => !o && onClose()}
      size="xl"
      title={<Mono>{instance}</Mono>}
      description={
        <div className="flex flex-wrap items-center gap-2">
          {data?.status && (
            <Badge variant={statusVariant(data.status)}>
              {t(`workflows.statuses.${data.status}`, { defaultValue: data.status })}
            </Badge>
          )}
          <CopyChip value={instance} />
        </div>
      }
      actions={
        <div className="inline-flex items-center rounded-md border border-kumo-line bg-kumo-canvas p-0.5">
          {(["timeline", "json"] as const).map((m) => (
            <button
              key={m}
              type="button"
              onClick={() => setView(m)}
              className={
                view === m
                  ? "rounded bg-kumo-base px-2.5 py-1 text-xs font-medium text-kumo-default shadow-xs"
                  : "rounded px-2.5 py-1 text-xs text-kumo-subtle hover:text-kumo-default"
              }
            >
              {t(`workflows.views.${m}`)}
            </button>
          ))}
        </div>
      }
      footer={
        <>
          <div className="flex flex-wrap items-center gap-1.5">
            {ACTIONS.map((a) => (
              <Button
                key={a}
                type="button"
                size="sm"
                variant={a === "terminate" ? "secondary-destructive" : "secondary"}
                onClick={() => onAction(a)}
              >
                {t(`workflows.actions.${a}`)}
              </Button>
            ))}
            <Button type="button" size="sm" variant="secondary" icon={PaperPlaneTiltIcon} onClick={onSendEvent}>
              {t("workflows.sendEvent")}
            </Button>
          </div>
          <Button type="button" variant="secondary" onClick={onClose}>
            {t("common.close")}
          </Button>
        </>
      }
    >
      {details.isPending ? (
        <Loading />
      ) : details.isError ? (
        <ErrorBanner error={details.error} onRetry={() => details.refetch()} />
      ) : !data ? null : view === "json" ? (
        <pre className="overflow-auto rounded-lg border border-kumo-hairline bg-kumo-canvas p-4 font-mono text-xs">
          {JSON.stringify(data, null, 2)}
        </pre>
      ) : (
        <div className="flex flex-col gap-5">
          <Facts
            items={[
              [
                t("workflows.status"),
                <Badge key="st" variant={statusVariant(data.status ?? "")}>
                  {t(`workflows.statuses.${data.status ?? "unknown"}`, { defaultValue: data.status ?? "—" })}
                </Badge>,
              ],
              ...(data.start ? [[t("workflows.startedAt"), <Time key="s" value={data.start} absolute />] as [string, ReactNode]] : []),
              ...(data.end ? [[t("workflows.endedAt"), <Time key="e" value={data.end} absolute />] as [string, ReactNode]] : []),
              ...(formatDurationMs(data.start, data.end)
                ? [[t("workflows.duration"), formatDurationMs(data.start, data.end)!] as [string, string]]
                : []),
            ]}
          />

          {data.params !== undefined && (
            <div className="flex flex-col gap-1.5">
              <span className="text-sm font-medium">{t("workflows.params")}</span>
              <pre className="max-h-40 overflow-auto rounded-lg border border-kumo-hairline bg-kumo-canvas p-3 font-mono text-xs">
                {JSON.stringify(data.params, null, 2)}
              </pre>
            </div>
          )}

          <div className="flex flex-col gap-2">
            <div className="flex items-center justify-between">
              <span className="text-sm font-medium">{t("workflows.steps")}</span>
              <Badge variant="neutral">{steps.length}</Badge>
            </div>
            {steps.length === 0 ? (
              <p className="rounded-lg border border-kumo-hairline bg-kumo-canvas p-4 text-sm text-kumo-subtle">
                {t("workflows.noSteps")}
              </p>
            ) : (
              <ol className="relative flex flex-col gap-3 border-l-2 border-kumo-line pl-5">
                {steps.map((step, idx) => {
                  const failed = step.success === false || Boolean(step.error);
                  const ok = step.success === true;
                  const dur = formatDurationMs(step.start, step.end);
                  return (
                    <li key={`${step.name ?? idx}-${idx}`} className="relative rounded-lg border border-kumo-line bg-kumo-canvas/50 p-3.5">
                      <span className="absolute -left-[29px] top-3.5 flex size-4 items-center justify-center rounded-full bg-kumo-base">
                        {failed ? (
                          <WarningCircleIcon size={16} weight="fill" className="text-kumo-danger" />
                        ) : ok ? (
                          <CheckCircleIcon size={16} weight="fill" className="text-kumo-brand" />
                        ) : (
                          <ClockIcon size={16} className="text-kumo-subtle" />
                        )}
                      </span>
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <div className="flex flex-wrap items-center gap-2">
                          <Mono className="text-sm font-medium">{step.name ?? `#${idx + 1}`}</Mono>
                          {step.type && <Badge variant="neutral">{step.type}</Badge>}
                          {step.attempts && step.attempts.length > 1 && (
                            <Badge variant="warning">
                              {t("workflows.attemptsCount", { count: step.attempts.length })}
                            </Badge>
                          )}
                        </div>
                        {dur && <span className="font-mono text-xs text-kumo-subtle">{dur}</span>}
                      </div>
                      {step.output !== undefined && (
                        <pre className="mt-2 max-h-40 overflow-auto rounded bg-kumo-base p-2 font-mono text-xs">
                          {typeof step.output === "string" ? step.output : JSON.stringify(step.output, null, 2)}
                        </pre>
                      )}
                      {step.error !== undefined && step.error !== null && (
                        <pre className="mt-2 max-h-40 overflow-auto rounded border border-kumo-danger/40 bg-kumo-danger/5 p-2 font-mono text-xs text-kumo-danger">
                          {typeof step.error === "string" ? step.error : JSON.stringify(step.error, null, 2)}
                        </pre>
                      )}
                    </li>
                  );
                })}
              </ol>
            )}
          </div>

          {data.output !== undefined && data.output !== null && (
            <div className="flex flex-col gap-1.5">
              <span className="text-sm font-medium">{t("workflows.output")}</span>
              <pre className="max-h-48 overflow-auto rounded-lg border border-kumo-hairline bg-kumo-canvas p-3 font-mono text-xs">
                {typeof data.output === "string" ? data.output : JSON.stringify(data.output, null, 2)}
              </pre>
            </div>
          )}

          {data.error !== undefined && data.error !== null && (
            <div className="flex flex-col gap-1.5">
              <span className="text-sm font-medium text-kumo-danger">{t("workflows.error")}</span>
              <pre className="max-h-48 overflow-auto rounded-lg border border-kumo-danger/40 bg-kumo-danger/5 p-3 font-mono text-xs text-kumo-danger">
                {typeof data.error === "string" ? data.error : JSON.stringify(data.error, null, 2)}
              </pre>
            </div>
          )}
        </div>
      )}
    </Drawer>
  );
}
