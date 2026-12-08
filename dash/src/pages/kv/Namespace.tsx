import { Badge } from "@cloudflare/kumo/components/badge";
import { Banner } from "@cloudflare/kumo/components/banner";
import { Button } from "@cloudflare/kumo/components/button";
import { Input, InputArea } from "@cloudflare/kumo/components/input";
import { Table } from "@cloudflare/kumo/components/table";
import {
  BracketsCurlyIcon,
  DownloadSimpleIcon,
  MagnifyingGlassIcon,
  PencilSimpleIcon,
  PlusIcon,
  TrashIcon,
  UploadSimpleIcon,
  WarningCircleIcon,
} from "@phosphor-icons/react";
import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { useNavigate, useParams } from "@tanstack/react-router";
import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { BulkBar, RowCheck } from "../../components/BulkBar";
import { Crumbs } from "../../components/Crumbs";
import { CursorPager, useCursors } from "../../components/CursorPager";
import { ConfirmDelete, FormDialog } from "../../components/dialogs";
import { Drawer } from "../../components/Drawer";
import { CopyChip, EmptyState, ErrorBanner, Loading, Mono, Page, Section, Time } from "../../components/ui";
import { accountPath, api, apiPage, apiRaw, encodeKey } from "../../lib/api";
import { downloadBlob, downloadJson } from "../../lib/download";
import { errorText } from "../../lib/errors";
import { useFormat } from "../../lib/format";
import { useAccountApi, useAccountQuery, useChange } from "../../lib/hooks";
import { notifyDone, notifyFailed } from "../../lib/toast";
import type { KvKey, KvNamespace } from "../../lib/types";

export function Namespace() {
  const { t } = useTranslation();
  const { namespace } = useParams({ strict: false }) as { namespace: string };
  const { account, call } = useAccountApi();
  const navigate = useNavigate();
  const base = `/storage/kv/namespaces/${namespace}`;
  const info = useAccountQuery<KvNamespace>(["kv", namespace], base);
  const [prefix, setPrefix] = useState("");
  const [search, setSearch] = useState("");
  const pages = useCursors();
  const keys = useQuery({
    queryKey: [account, "kv-keys", namespace, search, pages.cursor],
    queryFn: () =>
      apiPage<KvKey[]>(accountPath(account, `${base}/keys`), { query: { prefix: search, cursor: pages.cursor, limit: 100 } }),
    placeholderData: keepPreviousData,
  });

  const [open, setOpen] = useState<string | null>(null); // a key, or "" for a new one
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [deleting, setDeleting] = useState(false);
  const [confirmBulkDelete, setConfirmBulkDelete] = useState(false);
  const [importing, setImporting] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [renaming, setRenaming] = useState(false);
  const [renameTitle, setRenameTitle] = useState("");

  const removeNs = useChange(() => call(base, { method: "DELETE" }), { invalidate: [["kv"]], silentError: true });
  const renameNs = useChange((nextTitle: string) => call(base, { method: "PUT", json: { title: nextTitle } }), {
    done: (_, nextTitle) => t("kv.renamed", { name: nextTitle }),
    invalidate: [["kv"], ["kv", namespace]],
    silentError: true,
  });
  const bulkDelete = useChange(
    (keyNames: string[]) => call(`${base}/bulk/delete`, { method: "POST", json: keyNames }),
    {
      done: (_, keyNames) => t("kv.bulkDeleted", { count: keyNames.length }),
      invalidate: [["kv-keys", namespace]],
      silentError: true,
    },
  );

  const exportKeys = async (keyNames: string[]) => {
    if (keyNames.length === 0) return;
    setExporting(true);
    try {
      const exported: { key: string; value: unknown; metadata?: unknown }[] = [];
      for (let i = 0; i < keyNames.length; i += 100) {
        const chunk = keyNames.slice(i, i + 100);
        const res = await call<{ values: Record<string, { value: unknown; metadata?: unknown } | null> }>(`${base}/bulk/get`, {
          method: "POST",
          json: { keys: chunk, withMetadata: true },
        });
        for (const k of chunk) {
          const entry = res.values[k];
          if (entry && typeof entry === "object" && "value" in entry) {
            exported.push({
              key: k,
              value: entry.value,
              ...(entry.metadata !== null && entry.metadata !== undefined ? { metadata: entry.metadata } : {}),
            });
          }
        }
      }
      downloadJson(exported, `${(info.data?.title ?? namespace).replace(/[^a-zA-Z0-9-_]/g, "_")}-kv.json`);
      notifyDone(t("kv.exported", { count: exported.length }));
    } catch (e) {
      notifyFailed(e, t);
    } finally {
      setExporting(false);
    }
  };

  const title = info.data?.title ?? namespace;
  const pageKeys = keys.data?.result ?? [];
  const allChecked = pageKeys.length > 0 && pageKeys.every((k) => selected.has(k.name));

  return (
    <Page
      crumbs={<Crumbs items={[{ label: t("nav.kv"), href: `/accounts/${account}/kv` }]} current={title} />}
      title={title}
      description={<CopyChip value={namespace} />}
      actions={
        <>
          <Button variant="primary" icon={PlusIcon} onClick={() => setOpen("")}>
            {t("kv.addKey")}
          </Button>
          <Button variant="secondary" icon={UploadSimpleIcon} onClick={() => setImporting(true)}>
            {t("kv.bulkImport")}
          </Button>
          <Button
            variant="secondary"
            icon={DownloadSimpleIcon}
            loading={exporting}
            disabled={pageKeys.length === 0}
            onClick={() => exportKeys(pageKeys.map((k) => k.name))}
          >
            {t("kv.bulkExport")}
          </Button>
          <Button
            variant="secondary"
            icon={PencilSimpleIcon}
            onClick={() => {
              setRenameTitle(title);
              setRenaming(true);
            }}
          >
            {t("kv.rename")}
          </Button>
          <Button variant="secondary-destructive" icon={TrashIcon} onClick={() => setDeleting(true)}>
            {t("common.delete")}
          </Button>
        </>
      }
    >
      <form
        className="flex gap-2"
        onSubmit={(e) => {
          e.preventDefault();
          pages.reset();
          setSelected(new Set());
          setSearch(prefix);
        }}
      >
        <Input
          aria-label={t("kv.prefix")}
          placeholder={t("kv.prefix")}
          value={prefix}
          onChange={(e) => setPrefix(e.target.value)}
          className="flex-1"
        />
        <Button type="submit" icon={MagnifyingGlassIcon}>
          {t("common.search")}
        </Button>
      </form>
      <Section title={t("kv.keys")} count={pageKeys.length} flush>
        <BulkBar count={selected.size} onClear={() => setSelected(new Set())}>
          <Button
            type="button"
            size="sm"
            variant="secondary"
            icon={DownloadSimpleIcon}
            loading={exporting}
            onClick={() => exportKeys(Array.from(selected))}
          >
            {t("kv.exportSelected")}
          </Button>
          <Button
            type="button"
            size="sm"
            variant="secondary-destructive"
            icon={TrashIcon}
            onClick={() => setConfirmBulkDelete(true)}
          >
            {t("bulk.deleteSelected")}
          </Button>
        </BulkBar>

        {keys.isPending ? (
          <Loading />
        ) : keys.isError ? (
          <ErrorBanner error={keys.error} onRetry={() => keys.refetch()} />
        ) : pageKeys.length === 0 ? (
          <EmptyState title={search ? t("kv.noMatch") : t("kv.noKeys")} />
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
                        if (checked) setSelected(new Set(pageKeys.map((k) => k.name)));
                        else setSelected(new Set());
                      }}
                    />
                  </Table.Head>
                  <Table.Head>{t("kv.key")}</Table.Head>
                  <Table.Head>{t("kv.metadata")}</Table.Head>
                  <Table.Head>{t("kv.expires")}</Table.Head>
                  <Table.Head />
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {pageKeys.map((k) => (
                  <Table.Row key={k.name} className="group">
                    <Table.Cell className="w-9">
                      <RowCheck
                        checked={selected.has(k.name)}
                        label={k.name}
                        onChange={(checked) => {
                          setSelected((prev) => {
                            const next = new Set(prev);
                            if (checked) next.add(k.name);
                            else next.delete(k.name);
                            return next;
                          });
                        }}
                      />
                    </Table.Cell>
                    <Table.Cell>
                      <button type="button" className="text-left text-kumo-link hover:underline" onClick={() => setOpen(k.name)}>
                        <Mono>{k.name}</Mono>
                      </button>
                    </Table.Cell>
                    <Table.Cell className="max-w-xs">
                      {k.metadata !== undefined && k.metadata !== null ? (
                        <span className="inline-flex max-w-full items-center gap-1.5">
                          <Badge variant="neutral">JSON</Badge>
                          <Mono className="truncate text-xs text-kumo-subtle">{JSON.stringify(k.metadata)}</Mono>
                        </span>
                      ) : (
                        <span className="text-kumo-subtle">—</span>
                      )}
                    </Table.Cell>
                    <Table.Cell>{k.expiration ? <Time value={k.expiration * 1000} /> : <span className="text-kumo-subtle">{t("kv.never")}</span>}</Table.Cell>
                    <Table.Cell className="w-px text-right whitespace-nowrap">
                      <Button
                        size="sm"
                        variant="ghost"
                        shape="square"
                        aria-label={t("common.edit")}
                        onClick={() => setOpen(k.name)}
                      >
                        <PencilSimpleIcon size={15} />
                      </Button>
                    </Table.Cell>
                  </Table.Row>
                ))}
              </Table.Body>
            </Table>
            <CursorPager
              page={pages.page}
              hasNext={!!keys.data.result_info?.cursor}
              onNext={() => {
                setSelected(new Set());
                pages.next(keys.data.result_info!.cursor!);
              }}
              onBack={() => {
                setSelected(new Set());
                pages.back();
              }}
            />
          </>
        )}
      </Section>

      {open !== null && <KeyEditorDrawer namespace={namespace} keyName={open} onClose={() => setOpen(null)} />}

      <BulkImportDialog open={importing} onOpenChange={setImporting} namespace={namespace} />

      <FormDialog
        open={renaming}
        onOpenChange={setRenaming}
        title={t("kv.renameTitle")}
        submitLabel={t("common.save")}
        disabled={!renameTitle.trim() || renameTitle.trim() === title}
        onSubmit={async () => {
          await renameNs.mutateAsync(renameTitle.trim());
        }}
      >
        <Input
          label={t("common.name")}
          value={renameTitle}
          onChange={(e) => setRenameTitle(e.target.value)}
          autoComplete="off"
        />
      </FormDialog>

      <FormDialog
        open={confirmBulkDelete}
        onOpenChange={setConfirmBulkDelete}
        title={t("kv.bulkDeleteTitle", { count: selected.size })}
        description={t("kv.bulkDeleteHelp", { count: selected.size })}
        submitLabel={t("bulk.deleteSelected")}
        destructive
        onSubmit={async () => {
          await bulkDelete.mutateAsync(Array.from(selected));
          setSelected(new Set());
        }}
      />

      <ConfirmDelete
        open={deleting}
        onOpenChange={setDeleting}
        kind={t("kinds.kvNamespace")}
        name={title}
        onConfirm={async () => {
          await removeNs.mutateAsync();
          navigate({ to: "/accounts/$account/kv", params: { account } });
        }}
      />
    </Page>
  );
}

/** Right-hand drawer to inspect, edit, prettify, upload binary, or delete a KV entry. */
function KeyEditorDrawer({ namespace, keyName, onClose }: { namespace: string; keyName: string; onClose: () => void }) {
  const { t } = useTranslation();
  const f = useFormat();
  const { account, call } = useAccountApi();
  const base = `/storage/kv/namespaces/${namespace}`;
  const isNew = keyName === "";
  const fileRef = useRef<HTMLInputElement>(null);

  const value = useQuery({
    queryKey: [account, "kv-value", namespace, keyName],
    queryFn: async () => {
      const res = await apiRaw(accountPath(account, `${base}/values/${encodeKey(keyName)}`));
      const bytes = new Uint8Array(await res.arrayBuffer());
      const text = new TextDecoder("utf-8", { fatal: false }).decode(bytes);
      return { text, bytes, binary: text.includes("\ufffd"), size: bytes.length };
    },
    enabled: !isNew,
  });

  const metadata = useQuery({
    queryKey: [account, "kv-metadata", namespace, keyName],
    queryFn: () => api<unknown>(accountPath(account, `${base}/metadata/${encodeKey(keyName)}`)),
    enabled: !isNew,
  });

  const [meta, setMeta] = useState<string>();
  const metaText = meta ?? (metadata.data === undefined || metadata.data === null ? "" : JSON.stringify(metadata.data, null, 2));
  let metaValid = true;
  try {
    if (metaText.trim()) JSON.parse(metaText);
  } catch {
    metaValid = false;
  }

  const [name, setName] = useState(keyName);
  const [draft, setDraft] = useState<string>();
  const [fileUpload, setFileUpload] = useState<File>();
  const [ttl, setTtl] = useState("");
  const [deleting, setDeleting] = useState(false);
  const [saveError, setSaveError] = useState<string>();

  const currentValueText = draft ?? value.data?.text ?? "";

  const put = useChange(
    () => {
      let body: BodyInit;
      const headers: Record<string, string> = {};
      if (metaText.trim()) {
        const form = new FormData();
        form.set("value", fileUpload ?? new Blob([currentValueText]));
        form.set("metadata", JSON.stringify(JSON.parse(metaText)));
        body = form;
      } else if (fileUpload) {
        body = fileUpload;
        headers["content-type"] = fileUpload.type || "application/octet-stream";
      } else {
        body = currentValueText;
        headers["content-type"] = "text/plain";
      }
      return call(`${base}/values/${encodeKey(name.trim())}`, {
        method: "PUT",
        body,
        headers,
        query: { expiration_ttl: ttl.trim() || undefined },
      });
    },
    {
      done: t("kv.saved", { name: name.trim() }),
      invalidate: [["kv-keys", namespace], ["kv-value", namespace], ["kv-metadata", namespace]],
      silentError: true,
    },
  );

  const remove = useChange(() => call(`${base}/values/${encodeKey(keyName)}`, { method: "DELETE" }), {
    done: t("kv.keyDeleted", { name: keyName }),
    invalidate: [["kv-keys", namespace]],
    silentError: true,
  });

  const ttlValid = ttl.trim() === "" || (/^\d+$/.test(ttl.trim()) && Number(ttl) >= 60);
  const canSave = Boolean(name.trim() && ttlValid && metaValid && (fileUpload || value.data?.binary !== true));

  const formatJsonValue = () => {
    try {
      setDraft(JSON.stringify(JSON.parse(currentValueText), null, 2));
    } catch {
      // Not valid JSON; ignore.
    }
  };

  const canFormatJson = (() => {
    if (!currentValueText.trim()) return false;
    try {
      JSON.parse(currentValueText);
      return true;
    } catch {
      return false;
    }
  })();

  const handleSave = async () => {
    setSaveError(undefined);
    try {
      await put.mutateAsync();
      onClose();
    } catch (e) {
      setSaveError(errorText(e, t));
    }
  };

  return (
    <>
      <Drawer
        open={!deleting}
        onOpenChange={(o) => !o && onClose()}
        busy={put.isPending}
        title={isNew ? t("kv.addKey") : <Mono>{keyName}</Mono>}
        description={
          !isNew && value.data ? (
            <span className="inline-flex items-center gap-2">
              <span>{f.bytes(value.data.size)}</span>
              {value.data.binary && <Badge variant="neutral">{t("kv.binaryBadge")}</Badge>}
            </span>
          ) : undefined
        }
        actions={
          !isNew && value.data ? (
            <Button
              type="button"
              size="sm"
              variant="secondary"
              icon={DownloadSimpleIcon}
              onClick={() => downloadBlob(new Blob([value.data!.bytes]), keyName.split("/").pop() || "kv-value.bin")}
            >
              {t("kv.downloadValue")}
            </Button>
          ) : undefined
        }
        footer={
          <>
            <div>
              {!isNew && (
                <Button
                  type="button"
                  variant="secondary-destructive"
                  size="sm"
                  icon={TrashIcon}
                  disabled={put.isPending}
                  onClick={() => setDeleting(true)}
                >
                  {t("kv.deleteKey")}
                </Button>
              )}
            </div>
            <div className="flex items-center gap-2">
              <Button type="button" variant="secondary" disabled={put.isPending} onClick={onClose}>
                {t("common.cancel")}
              </Button>
              <Button type="button" variant="primary" loading={put.isPending} disabled={!canSave} onClick={handleSave}>
                {t("common.save")}
              </Button>
            </div>
          </>
        }
      >
        <div className="flex flex-col gap-4">
          {saveError && <Banner variant="error" icon={<WarningCircleIcon weight="fill" />} description={saveError} />}
          {isNew && <Input label={t("kv.key")} value={name} onChange={(e) => setName(e.target.value)} autoComplete="off" />}
          {!isNew && value.isPending && <Loading />}
          {!isNew && value.isError && <ErrorBanner error={value.error} />}

          <div className="flex flex-col gap-2">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="text-sm font-medium">{t("kv.value")}</span>
              <div className="flex items-center gap-1.5">
                {canFormatJson && !fileUpload && (
                  <Button type="button" size="sm" variant="ghost" icon={BracketsCurlyIcon} onClick={formatJsonValue}>
                    {t("common.formatJson")}
                  </Button>
                )}
                <input
                  ref={fileRef}
                  type="file"
                  className="hidden"
                  onChange={(e) => {
                    const picked = e.target.files?.[0];
                    if (picked) setFileUpload(picked);
                  }}
                />
                <Button type="button" size="sm" variant="secondary" icon={UploadSimpleIcon} onClick={() => fileRef.current?.click()}>
                  {t("kv.uploadFile")}
                </Button>
              </div>
            </div>

            {fileUpload ? (
              <div className="flex items-center justify-between rounded-lg border border-kumo-line bg-kumo-canvas p-3 text-sm">
                <span>
                  <Mono>{fileUpload.name}</Mono> ({f.bytes(fileUpload.size)})
                </span>
                <Button type="button" size="sm" variant="ghost" onClick={() => setFileUpload(undefined)}>
                  {t("common.clear")}
                </Button>
              </div>
            ) : value.data?.binary ? (
              <p className="rounded-lg border border-kumo-hairline bg-kumo-canvas p-3 text-sm text-kumo-subtle">
                {t("kv.binary", { size: value.data.size })}
              </p>
            ) : (
              (isNew || value.data) && (
                <InputArea
                  aria-label={t("kv.value")}
                  value={currentValueText}
                  onValueChange={setDraft}
                  rows={12}
                  spellCheck={false}
                  className="font-mono text-xs"
                />
              )
            )}
          </div>

          <InputArea
            label={t("kv.metadata")}
            description={t("kv.metadataHelp")}
            value={metaText}
            onValueChange={setMeta}
            rows={4}
            spellCheck={false}
            className="font-mono text-xs"
            error={metaValid ? undefined : t("queues.invalidJson")}
          />

          <Input
            label={t("kv.ttl")}
            description={t("kv.ttlHelp")}
            value={ttl}
            onChange={(e) => setTtl(e.target.value)}
            inputMode="numeric"
            error={ttlValid ? undefined : t("kv.ttlInvalid")}
          />
        </div>
      </Drawer>

      <ConfirmDelete
        open={deleting}
        onOpenChange={(o) => setDeleting(o)}
        kind={t("kinds.kvKey")}
        name={keyName}
        onConfirm={async () => {
          await remove.mutateAsync();
          onClose();
        }}
      />
    </>
  );
}

const BULK_SAMPLE = JSON.stringify(
  [
    { key: "config:theme", value: "dark", metadata: { env: "prod" } },
    { key: "feature:beta", value: "true", expiration_ttl: 3600 },
  ],
  null,
  2,
);

function BulkImportDialog({
  open,
  onOpenChange,
  namespace,
}: {
  open: boolean;
  onOpenChange: (o: boolean) => void;
  namespace: string;
}) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const fileRef = useRef<HTMLInputElement>(null);
  const [text, setText] = useState(BULK_SAMPLE);

  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    parsed = undefined;
  }

  const valid =
    Array.isArray(parsed) &&
    parsed.length > 0 &&
    parsed.every(
      (item) =>
        item &&
        typeof item === "object" &&
        typeof (item as { key?: unknown }).key === "string" &&
        (item as { key: string }).key.length > 0 &&
        typeof (item as { value?: unknown }).value === "string",
    );

  const importBulk = useChange(
    () => call(`/storage/kv/namespaces/${namespace}/bulk`, { method: "PUT", json: parsed }),
    {
      done: () => t("kv.bulkImported", { count: Array.isArray(parsed) ? parsed.length : 0 }),
      invalidate: [["kv-keys", namespace]],
      silentError: true,
    },
  );

  return (
    <FormDialog
      open={open}
      onOpenChange={(o) => {
        onOpenChange(o);
        if (!o) setText(BULK_SAMPLE);
      }}
      title={t("kv.bulkImport")}
      description={t("kv.bulkImportHelp")}
      size="xl"
      submitLabel={t("kv.bulkImportButton")}
      disabled={!valid}
      onSubmit={async () => {
        await importBulk.mutateAsync();
      }}
    >
      <div className="flex justify-end">
        <input
          ref={fileRef}
          type="file"
          accept=".json,application/json"
          className="hidden"
          onChange={async (e) => {
            const f = e.target.files?.[0];
            if (f) setText(await f.text());
            if (fileRef.current) fileRef.current.value = "";
          }}
        />
        <Button type="button" size="sm" variant="secondary" icon={UploadSimpleIcon} onClick={() => fileRef.current?.click()}>
          {t("kv.loadJsonFile")}
        </Button>
      </div>
      <InputArea
        aria-label={t("kv.bulkImport")}
        value={text}
        onValueChange={setText}
        rows={12}
        spellCheck={false}
        className="font-mono text-xs"
        error={valid ? undefined : t("kv.bulkImportInvalid")}
      />
    </FormDialog>
  );
}
