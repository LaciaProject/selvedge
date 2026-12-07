import { Button } from "@cloudflare/kumo/components/button";
import { Input } from "@cloudflare/kumo/components/input";
import { Link } from "@cloudflare/kumo/components/link";
import { Table } from "@cloudflare/kumo/components/table";
import { KeyIcon, PencilSimpleIcon, PlusIcon, TrashIcon } from "@phosphor-icons/react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { ConfirmDelete, FormDialog } from "../../components/dialogs";
import { Async, CopyChip, EmptyState, Page, SearchField, Section } from "../../components/ui";
import { useAccount, useAccountApi, useAccountQuery, useChange } from "../../lib/hooks";
import type { KvNamespace } from "../../lib/types";

export function Namespaces() {
  const { t } = useTranslation();
  const account = useAccount();
  const { call } = useAccountApi();
  const namespaces = useAccountQuery<KvNamespace[]>(["kv"], "/storage/kv/namespaces?per_page=100");
  const [creating, setCreating] = useState(false);
  const [title, setTitle] = useState("");
  const [renaming, setRenaming] = useState<KvNamespace>();
  const [renameTitle, setRenameTitle] = useState("");
  const [removing, setRemoving] = useState<KvNamespace>();
  const [filter, setFilter] = useState("");

  const create = useChange((nextTitle: string) => call("/storage/kv/namespaces", { method: "POST", json: { title: nextTitle } }), {
    done: (_, nextTitle) => t("kv.created", { name: nextTitle }),
    invalidate: [["kv"]],
    silentError: true,
  });

  const rename = useChange(
    ({ id, nextTitle }: { id: string; nextTitle: string }) =>
      call(`/storage/kv/namespaces/${id}`, { method: "PUT", json: { title: nextTitle } }),
    {
      done: (_, { nextTitle }) => t("kv.renamed", { name: nextTitle }),
      invalidate: [["kv"]],
      silentError: true,
    },
  );

  const remove = useChange((id: string) => call(`/storage/kv/namespaces/${id}`, { method: "DELETE" }), {
    invalidate: [["kv"]],
    silentError: true,
  });

  const q = filter.trim().toLowerCase();
  return (
    <Page
      title={t("nav.kv")}
      description={t("kv.description")}
      actions={
        <Button variant="primary" icon={PlusIcon} onClick={() => setCreating(true)}>
          {t("kv.create")}
        </Button>
      }
    >
      <Section
        title={t("kv.namespaces")}
        count={namespaces.data?.length}
        toolbar={
          (namespaces.data?.length ?? 0) > 0 ? (
            <SearchField value={filter} onChange={setFilter} placeholder={t("common.search")} />
          ) : undefined
        }
        flush
      >
        <Async
          query={namespaces}
          empty={(n) => n.length === 0}
          emptyState={
            <EmptyState
              icon={<KeyIcon size={32} />}
              title={t("kv.empty")}
              description={t("kv.emptyHelp")}
              action={
                <Button icon={PlusIcon} onClick={() => setCreating(true)}>
                  {t("kv.create")}
                </Button>
              }
            />
          }
        >
          {(list) => {
            const shown = q
              ? list.filter((ns) => ns.title.toLowerCase().includes(q) || ns.id.toLowerCase().includes(q))
              : list;
            if (shown.length === 0) return <EmptyState title={t("common.noMatches")} />;
            return (
              <Table>
                <Table.Header>
                  <Table.Row>
                    <Table.Head>{t("common.name")}</Table.Head>
                    <Table.Head>{t("common.id")}</Table.Head>
                    <Table.Head />
                  </Table.Row>
                </Table.Header>
                <Table.Body>
                  {shown.map((ns) => (
                    <Table.Row key={ns.id} className="group">
                      <Table.Cell className="font-medium">
                        <Link href={`/accounts/${account}/kv/${ns.id}`}>{ns.title}</Link>
                      </Table.Cell>
                      <Table.Cell>
                        <CopyChip value={ns.id} />
                      </Table.Cell>
                      <Table.Cell className="w-px text-right whitespace-nowrap">
                        <div className="inline-flex items-center gap-1 opacity-75 transition-opacity group-hover:opacity-100">
                          <Button
                            size="sm"
                            variant="ghost"
                            shape="square"
                            aria-label={t("kv.rename")}
                            onClick={() => {
                              setRenaming(ns);
                              setRenameTitle(ns.title);
                            }}
                          >
                            <PencilSimpleIcon size={15} />
                          </Button>
                          <Button
                            size="sm"
                            variant="ghost"
                            shape="square"
                            aria-label={t("common.delete")}
                            onClick={() => setRemoving(ns)}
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

      <FormDialog
        open={creating}
        onOpenChange={(o) => {
          setCreating(o);
          if (!o) setTitle("");
        }}
        title={t("kv.create")}
        submitLabel={t("common.create")}
        disabled={!title.trim()}
        onSubmit={async () => {
          await create.mutateAsync(title.trim());
        }}
      >
        <Input label={t("common.name")} value={title} onChange={(e) => setTitle(e.target.value)} autoComplete="off" />
      </FormDialog>

      <FormDialog
        open={renaming !== undefined}
        onOpenChange={(o) => {
          if (!o) setRenaming(undefined);
        }}
        title={t("kv.renameTitle")}
        submitLabel={t("common.save")}
        disabled={!renameTitle.trim() || renameTitle.trim() === renaming?.title}
        onSubmit={async () => {
          await rename.mutateAsync({ id: renaming!.id, nextTitle: renameTitle.trim() });
        }}
      >
        <Input
          label={t("common.name")}
          value={renameTitle}
          onChange={(e) => setRenameTitle(e.target.value)}
          autoComplete="off"
        />
      </FormDialog>

      <ConfirmDelete
        open={removing !== undefined}
        onOpenChange={(o) => !o && setRemoving(undefined)}
        kind={t("kinds.kvNamespace")}
        name={removing?.title ?? ""}
        onConfirm={async () => {
          await remove.mutateAsync(removing!.id);
        }}
      />
    </Page>
  );
}
