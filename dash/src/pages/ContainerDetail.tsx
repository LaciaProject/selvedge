import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { Input } from "@cloudflare/kumo/components/input";
import { Select } from "@cloudflare/kumo/components/select";
import { Table } from "@cloudflare/kumo/components/table";
import { PencilSimpleIcon, RocketLaunchIcon, TrashIcon } from "@phosphor-icons/react";
import { useNavigate, useParams, useSearch } from "@tanstack/react-router";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { Crumbs } from "../components/Crumbs";
import { ConfirmDelete, FormDialog } from "../components/dialogs";
import { UrlTabs } from "../components/TabbedPage";
import { Async, CopyChip, EmptyState, Facts, Mono, Page, Section, Time } from "../components/ui";
import { useAccountApi, useAccountQuery, useChange } from "../lib/hooks";
import type { ContainerApp } from "../lib/types";
import { INSTANCE_TYPES, RolloutDialog } from "./Containers";

type Rollout = { id: string; created_at: string; status: string; kind: string; strategy: string; description: string };
type AppStatus = {
  id: string;
  name: string;
  version: number;
  instances: { healthy: number; failed: number; starting: number; scheduling: number; max: number };
};
type ContainerInstance = {
  id: string;
  status?: string;
  location?: string | null;
  created_at?: string;
  durable_object_id?: string | null;
  message?: string | null;
};

function instanceBadgeVariant(status?: string): "success" | "destructive" | "neutral" {
  switch (status) {
    case "running":
      return "success";
    case "failed":
      return "destructive";
    default:
      return "neutral";
  }
}

export function ContainerDetail() {
  const { t } = useTranslation();
  const { container } = useParams({ strict: false }) as { container: string };
  const search = useSearch({ strict: false }) as { tab?: string };
  const { account, call } = useAccountApi();
  const navigate = useNavigate();

  const app = useAccountQuery<ContainerApp>(
    ["container", container],
    `/containers/applications/${encodeURIComponent(container)}`,
    { refetchInterval: 10_000 },
  );
  const status = useAccountQuery<AppStatus>(
    ["container-status", container],
    `/containers/applications/${encodeURIComponent(container)}/status`,
    { refetchInterval: 10_000 },
  );
  const instances = useAccountQuery<ContainerInstance[]>(
    ["container-instances", container],
    `/containers/applications/${encodeURIComponent(container)}/instances`,
    { refetchInterval: 10_000 },
  );
  const rollouts = useAccountQuery<Rollout[]>(
    ["container-rollouts", container],
    `/containers/applications/${encodeURIComponent(container)}/rollouts`,
  );

  const [editing, setEditing] = useState(false);
  const [rollingOut, setRollingOut] = useState(false);
  const [deleting, setDeleting] = useState(false);

  const remove = useChange(
    () => call(`/containers/applications/${encodeURIComponent(container)}`, { method: "DELETE" }),
    {
      done: t("containers.deleted"),
      invalidate: [["containers"]],
      silentError: true,
    },
  );

  const title = app.data?.name ?? container;

  return (
    <Page
      crumbs={<Crumbs items={[{ label: t("nav.containers"), href: `/accounts/${account}/containers` }]} current={title} />}
      title={title}
      description={<CopyChip value={container} />}
      actions={
        app.data ? (
          <>
            <Button variant="primary" icon={RocketLaunchIcon} onClick={() => setRollingOut(true)}>
              {t("containers.triggerRollout")}
            </Button>
            <Button variant="secondary" icon={PencilSimpleIcon} onClick={() => setEditing(true)}>
              {t("common.edit")}
            </Button>
            <Button variant="secondary-destructive" icon={TrashIcon} onClick={() => setDeleting(true)}>
              {t("common.delete")}
            </Button>
          </>
        ) : undefined
      }
    >
      <Async query={app}>
        {(a) => (
          <UrlTabs
            current={search.tab}
            tabs={[
              {
                value: "overview",
                label: t("containers.tabs.overview"),
                render: () => (
                  <Section title={t("containers.details")}>
                    <Facts
                      items={[
                        [t("common.id"), <Mono key="id">{a.id}</Mono>],
                        [t("containers.image"), <Mono key="img">{a.configuration?.image ?? "—"}</Mono>],
                        [
                          t("containers.instanceType"),
                          <Badge key="it" variant="neutral">
                            {a.configuration?.instance_type ?? "—"}
                          </Badge>,
                        ],
                        [t("containers.maxInstances"), String(a.max_instances ?? "—")],
                        [
                          t("containers.version"),
                          status.data ? `v${status.data.version}` : "—",
                        ],
                        [
                          t("containers.healthyInstances"),
                          status.data ? `${status.data.instances.healthy} / ${status.data.instances.max}` : "0",
                        ],
                        ...(a.durable_objects?.namespace_id
                          ? [[t("containers.doNamespace"), <Mono key="do">{a.durable_objects.namespace_id}</Mono>] as [string, React.ReactNode]]
                          : []),
                        [t("common.created"), <Time key="c" value={a.created_at} absolute />],
                      ]}
                    />
                  </Section>
                ),
              },
              {
                value: "instances",
                label: t("containers.tabs.instances"),
                render: () => (
                  <Section title={t("containers.tabs.instances")} count={instances.data?.length} flush>
                    <Async
                      query={instances}
                      empty={(list) => list.length === 0}
                      emptyState={
                        <EmptyState title={t("containers.noInstances")} description={t("containers.noInstancesHelp")} />
                      }
                    >
                      {(list) => (
                        <Table>
                          <Table.Header>
                            <Table.Row>
                              <Table.Head>{t("common.id")}</Table.Head>
                              <Table.Head>{t("common.status")}</Table.Head>
                              <Table.Head>{t("common.created")}</Table.Head>
                            </Table.Row>
                          </Table.Header>
                          <Table.Body>
                            {list.map((inst) => (
                              <Table.Row key={inst.id}>
                                <Table.Cell>
                                  <div className="flex flex-col gap-0.5">
                                    <Mono>{inst.id}</Mono>
                                    {inst.location && (
                                      <span className="font-mono text-xs text-kumo-subtle">{inst.location}</span>
                                    )}
                                    {inst.message && (
                                      <span className="text-xs text-kumo-danger">{inst.message}</span>
                                    )}
                                  </div>
                                </Table.Cell>
                                <Table.Cell>
                                  <Badge variant={instanceBadgeVariant(inst.status)}>{inst.status ?? "running"}</Badge>
                                </Table.Cell>
                                <Table.Cell>{inst.created_at ? <Time value={inst.created_at} /> : "—"}</Table.Cell>
                              </Table.Row>
                            ))}
                          </Table.Body>
                        </Table>
                      )}
                    </Async>
                  </Section>
                ),
              },
              {
                value: "rollouts",
                label: t("containers.rollouts"),
                render: () => (
                  <Section
                    title={t("containers.rollouts")}
                    description={t("containers.rolloutsHelp")}
                    count={rollouts.data?.length}
                    actions={
                      <Button size="sm" variant="primary" icon={RocketLaunchIcon} onClick={() => setRollingOut(true)}>
                        {t("containers.triggerRollout")}
                      </Button>
                    }
                    flush
                  >
                    <Async query={rollouts} empty={(r) => r.length === 0} emptyState={<EmptyState title={t("containers.noRollouts")} />}>
                      {(list) => (
                        <Table>
                          <Table.Header>
                            <Table.Row>
                              <Table.Head>{t("common.created")}</Table.Head>
                              <Table.Head>{t("workflows.status")}</Table.Head>
                              <Table.Head>{t("containers.kind")}</Table.Head>
                              <Table.Head>{t("containers.strategy")}</Table.Head>
                              <Table.Head>{t("containers.rolloutNote")}</Table.Head>
                            </Table.Row>
                          </Table.Header>
                          <Table.Body>
                            {list.map((r) => (
                              <Table.Row key={r.id}>
                                <Table.Cell>
                                  <Time value={r.created_at} />
                                </Table.Cell>
                                <Table.Cell>
                                  <Badge variant="success">{r.status}</Badge>
                                </Table.Cell>
                                <Table.Cell>{r.kind}</Table.Cell>
                                <Table.Cell>{r.strategy}</Table.Cell>
                                <Table.Cell className="text-kumo-subtle">{r.description || "—"}</Table.Cell>
                              </Table.Row>
                            ))}
                          </Table.Body>
                        </Table>
                      )}
                    </Async>
                  </Section>
                ),
              },
              {
                value: "config",
                label: t("containers.configuration"),
                render: () => (
                  <Section
                    title={t("containers.configuration")}
                    actions={
                      <CopyChip value={JSON.stringify(a.configuration ?? {}, null, 2)} label={t("common.copy")} />
                    }
                  >
                    <pre className="max-h-[60vh] overflow-auto rounded-lg border border-kumo-hairline bg-kumo-canvas p-4 font-mono text-xs">
                      {JSON.stringify(a.configuration ?? {}, null, 2)}
                    </pre>
                  </Section>
                ),
              },
            ]}
          />
        )}
      </Async>

      {editing && app.data && <EditContainerDialog app={app.data} onClose={() => setEditing(false)} />}
      {rollingOut && app.data && <RolloutDialog app={app.data} onClose={() => setRollingOut(false)} />}
      <ConfirmDelete
        open={deleting}
        onOpenChange={setDeleting}
        kind={t("kinds.container")}
        name={title}
        onConfirm={async () => {
          await remove.mutateAsync();
          navigate({ to: "/accounts/$account/containers", params: { account } });
        }}
      />
    </Page>
  );
}

function EditContainerDialog({ app, onClose }: { app: ContainerApp; onClose: () => void }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [image, setImage] = useState(app.configuration?.image ?? "");
  const [instanceType, setInstanceType] = useState(app.configuration?.instance_type ?? "lite");
  const [maxInstances, setMaxInstances] = useState(String(app.max_instances ?? 20));

  const save = useChange(
    () =>
      call(`/containers/applications/${encodeURIComponent(app.id)}`, {
        method: "PATCH",
        json: {
          max_instances: Number(maxInstances) || 20,
          configuration: {
            image: image.trim(),
            instance_type: instanceType,
          },
        },
      }),
    {
      done: t("containers.updated"),
      invalidate: [["containers"], ["container", app.id], ["container-status", app.id]],
      silentError: true,
    },
  );

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={t("containers.edit")}
      submitLabel={t("common.save")}
      disabled={!image.trim() || Number(maxInstances) < 0}
      onSubmit={async () => {
        await save.mutateAsync();
      }}
    >
      <Input label={t("containers.image")} value={image} onChange={(e) => setImage(e.target.value)} autoComplete="off" />
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <Select
          label={t("containers.instanceType")}
          value={instanceType}
          onValueChange={(v) => setInstanceType(String(v))}
          items={Object.fromEntries(INSTANCE_TYPES.map((ty) => [ty, ty]))}
        >
          {INSTANCE_TYPES.map((ty) => (
            <Select.Option key={ty} value={ty}>
              {ty}
            </Select.Option>
          ))}
        </Select>
        <Input
          label={t("containers.maxInstances")}
          type="number"
          min={0}
          max={100000}
          value={maxInstances}
          onChange={(e) => setMaxInstances(e.target.value)}
        />
      </div>
    </FormDialog>
  );
}
