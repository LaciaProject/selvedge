import { Button } from "@cloudflare/kumo/components/button";
import { Input } from "@cloudflare/kumo/components/input";
import { Link } from "@cloudflare/kumo/components/link";
import { Select } from "@cloudflare/kumo/components/select";
import { Table } from "@cloudflare/kumo/components/table";
import { FlowArrowIcon, PencilSimpleIcon, PlusIcon, TrashIcon } from "@phosphor-icons/react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { ConfirmDelete, FormDialog } from "../../components/dialogs";
import { Async, EmptyState, Mono, Page, SearchField, Section, Time } from "../../components/ui";
import { useAccount, useAccountApi, useAccountQuery, useChange } from "../../lib/hooks";
import type { Script, Workflow } from "../../lib/types";

export function Workflows() {
  const { t } = useTranslation();
  const account = useAccount();
  const { call } = useAccountApi();
  const workflows = useAccountQuery<Workflow[]>(["workflows"], "/workflows");
  const [filter, setFilter] = useState("");
  const [editing, setEditing] = useState<"create" | Workflow>();
  const [removing, setRemoving] = useState<Workflow>();

  const remove = useChange((name: string) => call(`/workflows/${encodeURIComponent(name)}`, { method: "DELETE" }), {
    done: (_, name) => t("workflows.deleted", { name }),
    invalidate: [["workflows"]],
    silentError: true,
  });

  const q = filter.trim().toLowerCase();

  return (
    <Page
      title={t("nav.workflows")}
      description={t("workflows.description")}
      actions={
        <Button variant="primary" icon={PlusIcon} onClick={() => setEditing("create")}>
          {t("workflows.create")}
        </Button>
      }
    >
      <Section
        title={t("workflows.list")}
        count={workflows.data?.length}
        toolbar={
          (workflows.data?.length ?? 0) > 0 ? (
            <SearchField value={filter} onChange={setFilter} placeholder={t("common.search")} />
          ) : undefined
        }
        flush
      >
        <Async
          query={workflows}
          empty={(w) => w.length === 0}
          emptyState={
            <EmptyState
              icon={<FlowArrowIcon size={32} />}
              title={t("workflows.empty")}
              description={t("workflows.emptyHelp")}
              action={
                <Button icon={PlusIcon} onClick={() => setEditing("create")}>
                  {t("workflows.create")}
                </Button>
              }
            />
          }
        >
          {(list) => {
            const shown = q
              ? list.filter(
                  (w) =>
                    w.name.toLowerCase().includes(q) ||
                    w.script_name.toLowerCase().includes(q) ||
                    w.class_name.toLowerCase().includes(q),
                )
              : list;
            if (shown.length === 0) return <EmptyState title={t("common.noMatches")} />;
            return (
              <Table>
                <Table.Header>
                  <Table.Row>
                    <Table.Head>{t("common.name")}</Table.Head>
                    <Table.Head>{t("workflows.worker")}</Table.Head>
                    <Table.Head>{t("workflows.class")}</Table.Head>
                    <Table.Head>{t("common.created")}</Table.Head>
                    <Table.Head />
                  </Table.Row>
                </Table.Header>
                <Table.Body>
                  {shown.map((w) => (
                    <Table.Row key={w.name} className="group">
                      <Table.Cell className="font-medium">
                        <Link href={`/accounts/${account}/workflows/${encodeURIComponent(w.name)}`}>{w.name}</Link>
                      </Table.Cell>
                      <Table.Cell>
                        <Link href={`/accounts/${account}/workers/${encodeURIComponent(w.script_name)}`}>{w.script_name}</Link>
                      </Table.Cell>
                      <Table.Cell>
                        <Mono>{w.class_name}</Mono>
                      </Table.Cell>
                      <Table.Cell className="text-kumo-subtle">
                        <Time value={w.created_on} />
                      </Table.Cell>
                      <Table.Cell className="w-px text-right whitespace-nowrap">
                        <div className="inline-flex items-center gap-1 opacity-75 transition-opacity group-hover:opacity-100">
                          <Button
                            size="sm"
                            variant="ghost"
                            shape="square"
                            aria-label={t("workflows.edit")}
                            onClick={() => setEditing(w)}
                          >
                            <PencilSimpleIcon size={15} />
                          </Button>
                          <Button
                            size="sm"
                            variant="ghost"
                            shape="square"
                            aria-label={t("common.delete")}
                            onClick={() => setRemoving(w)}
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
      </Section>

      {editing && (
        <WorkflowEditorDialog
          existing={editing === "create" ? undefined : editing}
          onClose={() => setEditing(undefined)}
        />
      )}

      <ConfirmDelete
        open={removing !== undefined}
        onOpenChange={(o) => !o && setRemoving(undefined)}
        kind={t("kinds.workflow")}
        name={removing?.name ?? ""}
        onConfirm={async () => {
          await remove.mutateAsync(removing!.name);
        }}
      />
    </Page>
  );
}

export function WorkflowEditorDialog({ existing, onClose }: { existing?: Workflow; onClose: () => void }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const scripts = useAccountQuery<Script[]>(["scripts"], "/workers/scripts");

  const [name, setName] = useState(existing?.name ?? "");
  const [scriptName, setScriptName] = useState(existing?.script_name ?? "");
  const [className, setClassName] = useState(existing?.class_name ?? "");

  const chosenScript = scriptName || scripts.data?.[0]?.id || "";
  const validName = /^[a-z0-9][a-z0-9-_]{0,63}$/.test(name.trim());
  const validClass = /^[A-Za-z_$][A-Za-z0-9_$]*$/.test(className.trim());

  const save = useChange(
    () =>
      call(`/workflows/${encodeURIComponent(name.trim())}`, {
        method: "PUT",
        json: { script_name: chosenScript, class_name: className.trim() },
      }),
    {
      done: () => t("workflows.saved", { name: name.trim() }),
      invalidate: [["workflows"], ["workflow", name.trim()]],
      silentError: true,
    },
  );

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={existing ? t("workflows.edit") : t("workflows.create")}
      description={t("workflows.createHelp")}
      submitLabel={t("common.save")}
      disabled={!validName || !chosenScript || !validClass}
      onSubmit={async () => {
        await save.mutateAsync();
      }}
    >
      <Input
        label={t("common.name")}
        placeholder="order-processing"
        value={name}
        disabled={Boolean(existing)}
        onChange={(e) => setName(e.target.value)}
        autoComplete="off"
      />
      <Select
        label={t("workflows.worker")}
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
      <Input
        label={t("workflows.class")}
        placeholder="OrderWorkflow"
        value={className}
        onChange={(e) => setClassName(e.target.value)}
        autoComplete="off"
      />
    </FormDialog>
  );
}
