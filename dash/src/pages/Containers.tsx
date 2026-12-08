import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { Input } from "@cloudflare/kumo/components/input";
import { Link } from "@cloudflare/kumo/components/link";
import { Select } from "@cloudflare/kumo/components/select";
import { Table } from "@cloudflare/kumo/components/table";
import { CubeIcon, PlusIcon, RocketLaunchIcon, TrashIcon } from "@phosphor-icons/react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { ConfirmDelete, FormDialog } from "../components/dialogs";
import { Async, CopyChip, EmptyState, Mono, Page, SearchField, Section, Time } from "../components/ui";
import { ApiError } from "../lib/api";
import { useAccount, useAccountApi, useAccountQuery, useChange } from "../lib/hooks";
import type { ContainerApp, DoNamespace } from "../lib/types";

export const INSTANCE_TYPES = ["lite", "basic", "standard-1", "standard-2", "standard-3", "standard-4"] as const;

type RegistryInfo = { domain: string; public_key?: string | null };

export function Containers() {
  const { t } = useTranslation();
  const account = useAccount();
  const { call } = useAccountApi();
  const apps = useAccountQuery<ContainerApp[]>(["containers"], "/containers/applications", {
    refetchInterval: 10_000,
  });
  const registries = useAccountQuery<RegistryInfo[]>(["container-registries"], "/containers/registries");
  const [filter, setFilter] = useState("");
  const [creating, setCreating] = useState(false);
  const [rollingOut, setRollingOut] = useState<ContainerApp>();
  const [removing, setRemoving] = useState<ContainerApp>();

  const remove = useChange((id: string) => call(`/containers/applications/${encodeURIComponent(id)}`, { method: "DELETE" }), {
    done: t("containers.deleted"),
    invalidate: [["containers"]],
    silentError: true,
  });

  // Without a registry the containers API is off.
  const off = apps.error instanceof ApiError && (apps.error.status === 400 || apps.error.status === 404 || apps.error.status === 501);
  const registryHost = registries.data?.[0]?.domain;
  const q = filter.trim().toLowerCase();

  return (
    <Page
      title={t("nav.containers")}
      description={
        registryHost ? (
          <span className="inline-flex flex-wrap items-center gap-2">
            <span>{t("containers.description")}</span>
            <CopyChip value={registryHost} label={`${t("containers.registry")}: ${registryHost}`} />
          </span>
        ) : (
          t("containers.description")
        )
      }
      actions={
        !off ? (
          <Button variant="primary" icon={PlusIcon} onClick={() => setCreating(true)}>
            {t("containers.create")}
          </Button>
        ) : undefined
      }
    >
      <Section
        title={t("containers.applications")}
        count={apps.data?.length}
        toolbar={
          (apps.data?.length ?? 0) > 0 ? (
            <SearchField value={filter} onChange={setFilter} placeholder={t("common.search")} />
          ) : undefined
        }
        flush
      >
        {off ? (
          <EmptyState icon={<CubeIcon size={32} />} title={t("containers.disabled")} description={t("containers.disabledHelp")} />
        ) : (
          <Async
            query={apps}
            empty={(a) => a.length === 0}
            emptyState={
              <EmptyState
                icon={<CubeIcon size={32} />}
                title={t("containers.empty")}
                description={t("containers.emptyHelp")}
                action={
                  <Button icon={PlusIcon} onClick={() => setCreating(true)}>
                    {t("containers.create")}
                  </Button>
                }
              />
            }
          >
            {(list) => {
              const shown = q
                ? list.filter(
                    (a) =>
                      a.name.toLowerCase().includes(q) ||
                      (a.configuration?.image ?? "").toLowerCase().includes(q),
                  )
                : list;
              if (shown.length === 0) return <EmptyState title={t("common.noMatches")} />;
              return (
                <Table>
                  <Table.Header>
                    <Table.Row>
                      <Table.Head>{t("common.name")}</Table.Head>
                      <Table.Head>{t("containers.image")}</Table.Head>
                      <Table.Head>{t("containers.instanceType")}</Table.Head>
                      <Table.Head>{t("containers.tabs.instances")}</Table.Head>
                      <Table.Head>{t("common.created")}</Table.Head>
                      <Table.Head />
                    </Table.Row>
                  </Table.Header>
                  <Table.Body>
                    {shown.map((a) => (
                      <Table.Row key={a.id} className="group">
                        <Table.Cell className="font-medium">
                          <Link href={`/accounts/${account}/containers/${encodeURIComponent(a.id)}`}>{a.name}</Link>
                        </Table.Cell>
                        <Table.Cell className="max-w-xs">
                          <Mono className="block truncate">{a.configuration?.image ?? "—"}</Mono>
                        </Table.Cell>
                        <Table.Cell>
                          <Badge variant="neutral">{a.configuration?.instance_type ?? "—"}</Badge>
                        </Table.Cell>
                        <Table.Cell className="tabular-nums">
                          {a.max_instances != null ? `${a.instances ?? 0} / ${a.max_instances}` : String(a.instances ?? 0)}
                        </Table.Cell>
                        <Table.Cell className="text-kumo-subtle">
                          <Time value={a.created_at} />
                        </Table.Cell>
                        <Table.Cell className="w-px text-right whitespace-nowrap">
                          <div className="inline-flex items-center gap-1 opacity-75 transition-opacity group-hover:opacity-100">
                            <Button
                              size="sm"
                              variant="ghost"
                              shape="square"
                              aria-label={t("containers.triggerRollout")}
                              onClick={() => setRollingOut(a)}
                            >
                              <RocketLaunchIcon size={15} />
                            </Button>
                            <Button
                              size="sm"
                              variant="ghost"
                              shape="square"
                              aria-label={t("common.delete")}
                              onClick={() => setRemoving(a)}
                            >
                              <TrashIcon size={15} />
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
        )}
      </Section>

      <CreateContainerDialog
        open={creating}
        onOpenChange={setCreating}
        registryHost={registryHost}
      />

      {rollingOut && <RolloutDialog app={rollingOut} onClose={() => setRollingOut(undefined)} />}

      <ConfirmDelete
        open={removing !== undefined}
        onOpenChange={(o) => !o && setRemoving(undefined)}
        kind={t("kinds.container")}
        name={removing?.name ?? ""}
        onConfirm={async () => {
          await remove.mutateAsync(removing!.id);
        }}
      />
    </Page>
  );
}

function CreateContainerDialog({
  open,
  onOpenChange,
  registryHost,
}: {
  open: boolean;
  onOpenChange: (o: boolean) => void;
  registryHost?: string;
}) {
  const { t } = useTranslation();
  const { account, call } = useAccountApi();
  const namespaces = useAccountQuery<DoNamespace[]>(["do"], "/workers/durable_objects/namespaces", { enabled: open });

  const [name, setName] = useState("");
  const [nsId, setNsId] = useState("");
  const [image, setImage] = useState("");
  const [instanceType, setInstanceType] = useState<string>("lite");
  const [maxInstances, setMaxInstances] = useState("20");

  const chosenNs = nsId || namespaces.data?.[0]?.id || "";
  const placeholderImg = registryHost ? `${registryHost}/${account}/app:latest` : `registry.example.com/${account}/app:latest`;

  const create = useChange(
    () =>
      call("/containers/applications", {
        method: "POST",
        json: {
          name: name.trim(),
          max_instances: Number(maxInstances) || 20,
          durable_objects: { namespace_id: chosenNs },
          configuration: {
            image: image.trim(),
            instance_type: instanceType,
          },
        },
      }),
    {
      done: () => t("containers.created", { name: name.trim() }),
      invalidate: [["containers"]],
      silentError: true,
    },
  );

  const valid = Boolean(name.trim() && chosenNs && image.trim() && Number(maxInstances) >= 0);

  return (
    <FormDialog
      open={open}
      onOpenChange={(o) => {
        onOpenChange(o);
        if (!o) {
          setName("");
          setNsId("");
          setImage("");
          setInstanceType("lite");
          setMaxInstances("20");
        }
      }}
      title={t("containers.create")}
      description={t("containers.createHelp")}
      submitLabel={t("common.create")}
      disabled={!valid}
      onSubmit={async () => {
        await create.mutateAsync();
      }}
    >
      <Input label={t("common.name")} placeholder="my-container" value={name} onChange={(e) => setName(e.target.value)} autoComplete="off" />
      {namespaces.data && namespaces.data.length === 0 ? (
        <p className="text-sm text-kumo-subtle">{t("containers.noDoNamespaces")}</p>
      ) : (
        <Select
          label={t("containers.doNamespace")}
          value={chosenNs || null}
          onValueChange={(v) => v && setNsId(String(v))}
          items={Object.fromEntries((namespaces.data ?? []).map((n) => [n.id, `${n.script} · ${n.class}`]))}
          loading={namespaces.isPending}
        >
          {(namespaces.data ?? []).map((n) => (
            <Select.Option key={n.id} value={n.id}>
              {n.script} · {n.class}
            </Select.Option>
          ))}
        </Select>
      )}
      <Input
        label={t("containers.image")}
        placeholder={placeholderImg}
        value={image}
        onChange={(e) => setImage(e.target.value)}
        autoComplete="off"
      />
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

export function RolloutDialog({ app, onClose }: { app: ContainerApp; onClose: () => void }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [image, setImage] = useState(app.configuration?.image ?? "");
  const [instanceType, setInstanceType] = useState(app.configuration?.instance_type ?? "lite");
  const [description, setDescription] = useState("");

  const trigger = useChange(
    () =>
      call(`/containers/applications/${encodeURIComponent(app.id)}/rollouts`, {
        method: "POST",
        json: {
          description: description.trim() || "Dashboard rollout",
          strategy: "rolling",
          kind: "full_auto",
          target_configuration: {
            image: image.trim(),
            instance_type: instanceType,
          },
        },
      }),
    {
      done: t("containers.rolloutTriggered"),
      invalidate: [["containers"], ["container", app.id], ["container-rollouts", app.id], ["container-status", app.id]],
      silentError: true,
    },
  );

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={t("containers.triggerRollout")}
      description={t("containers.rolloutsHelp")}
      submitLabel={t("containers.rolloutButton")}
      disabled={!image.trim()}
      onSubmit={async () => {
        await trigger.mutateAsync();
      }}
    >
      <Input label={t("containers.image")} value={image} onChange={(e) => setImage(e.target.value)} autoComplete="off" />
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
        label={t("containers.rolloutNote")}
        placeholder="Update image tag"
        value={description}
        onChange={(e) => setDescription(e.target.value)}
      />
    </FormDialog>
  );
}
