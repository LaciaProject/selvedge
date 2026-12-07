import { Badge } from "@cloudflare/kumo/components/badge";
import { Breadcrumbs } from "@cloudflare/kumo/components/breadcrumbs";
import { Button } from "@cloudflare/kumo/components/button";
import { ClipboardText } from "@cloudflare/kumo/components/clipboard-text";
import { Input } from "@cloudflare/kumo/components/input";
import { Select } from "@cloudflare/kumo/components/select";
import { Switch } from "@cloudflare/kumo/components/switch";
import { Table } from "@cloudflare/kumo/components/table";
import {
  DownloadSimpleIcon,
  FileIcon,
  FolderIcon,
  FolderPlusIcon,
  PlusIcon,
  TrashIcon,
  UploadSimpleIcon,
} from "@phosphor-icons/react";
import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { useNavigate, useParams, useSearch } from "@tanstack/react-router";
import { Fragment, useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { BulkBar, RowCheck } from "../../components/BulkBar";
import { Crumbs } from "../../components/Crumbs";
import { CursorPager, useCursors } from "../../components/CursorPager";
import { ConfirmDelete, FormDialog } from "../../components/dialogs";
import { Drawer } from "../../components/Drawer";
import { UrlTabs } from "../../components/TabbedPage";
import { Async, CopyChip, EmptyState, ErrorBanner, Facts, Loading, Mono, Page, SearchField, Section, Time } from "../../components/ui";
import { accountPath, api, apiPage, apiRaw, encodeKey } from "../../lib/api";
import { downloadBlob } from "../../lib/download";
import { useFormat } from "../../lib/format";
import { useAccountApi, useAccountQuery, useChange } from "../../lib/hooks";
import { notifyDone, notifyFailed } from "../../lib/toast";
import type {
  R2CorsRule,
  R2CustomDomain,
  R2DevUrl,
  R2LifecycleRule,
  R2ListInfo,
  R2NotificationQueue,
  R2Object,
  Zone,
} from "../../lib/types";
import { AddNotificationDialog, CorsEditor, LifecycleEditor } from "./SettingsEditors";

export function Bucket() {
  const { t } = useTranslation();
  const { bucket } = useParams({ strict: false }) as { bucket: string };
  const search = useSearch({ strict: false }) as { tab?: string; prefix?: string };
  const { account, call } = useAccountApi();
  const navigate = useNavigate();
  const [deleting, setDeleting] = useState(false);
  const remove = useChange(() => call(`/r2/buckets/${encodeURIComponent(bucket)}`, { method: "DELETE" }), {
    invalidate: [["r2"]],
    silentError: true,
  });
  return (
    <Page
      crumbs={<Crumbs items={[{ label: t("nav.r2"), href: `/accounts/${account}/r2` }]} current={bucket} />}
      title={bucket}
      actions={
        <Button variant="secondary-destructive" icon={TrashIcon} onClick={() => setDeleting(true)}>
          {t("common.delete")}
        </Button>
      }
    >
      <UrlTabs
        current={search.tab}
        tabs={[
          { value: "objects", label: t("r2.tabs.objects"), render: () => <Objects bucket={bucket} prefix={search.prefix ?? ""} /> },
          { value: "settings", label: t("r2.tabs.settings"), render: () => <BucketSettings bucket={bucket} /> },
        ]}
      />
      <ConfirmDelete
        open={deleting}
        onOpenChange={setDeleting}
        kind={t("kinds.bucket")}
        name={bucket}
        consequence={t("r2.deleteConsequence", { name: bucket })}
        onConfirm={async () => {
          await remove.mutateAsync();
          navigate({ to: "/accounts/$account/r2", params: { account } });
        }}
      />
    </Page>
  );
}

function Objects({ bucket, prefix }: { bucket: string; prefix: string }) {
  const { t } = useTranslation();
  const f = useFormat();
  const { account, call } = useAccountApi();
  const navigate = useNavigate();
  const pages = useCursors();
  const base = `/r2/buckets/${encodeURIComponent(bucket)}/objects`;
  const listing = useQuery({
    queryKey: [account, "r2-objects", bucket, prefix, pages.cursor],
    queryFn: () =>
      apiPage<R2Object[]>(accountPath(account, base), {
        query: { prefix, delimiter: "/", cursor: pages.cursor, per_page: 200 },
      }),
    placeholderData: keepPreviousData,
  });
  const dev = useAccountQuery<R2DevUrl>(["r2-dev", bucket], `/r2/buckets/${encodeURIComponent(bucket)}/domains/managed`);
  const custom = useAccountQuery<{ domains: R2CustomDomain[] }>(
    ["r2-custom", bucket],
    `/r2/buckets/${encodeURIComponent(bucket)}/domains/custom`,
  );

  const info = listing.data?.result_info as unknown as R2ListInfo | undefined;
  const [uploading, setUploading] = useState(false);
  const [dragging, setDragging] = useState(false);
  const [filter, setFilter] = useState("");
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [confirmBulkDelete, setConfirmBulkDelete] = useState(false);
  const [creatingFolder, setCreatingFolder] = useState(false);
  const [folderName, setFolderName] = useState("");
  const [inspecting, setInspecting] = useState<R2Object>();
  const [removing, setRemoving] = useState<string>();
  const file = useRef<HTMLInputElement>(null);

  const go = (p: string) => {
    pages.reset();
    setSelected(new Set());
    setFilter("");
    navigate({ to: ".", search: (s: Record<string, unknown>) => ({ ...s, tab: "objects", prefix: p || undefined }) });
  };

  const remove = useChange((key: string) => call(`${base}/${encodeKey(key)}`, { method: "DELETE" }), {
    done: (_, key) => t("r2.objectDeleted", { name: key }),
    invalidate: [["r2-objects", bucket]],
    silentError: true,
  });

  const bulkDelete = useChange(
    async (keys: string[]) => {
      for (const k of keys) {
        await call(`${base}/${encodeKey(k)}`, { method: "DELETE" });
      }
    },
    {
      done: (_, keys) => t("r2.bulkDeleted", { count: keys.length }),
      invalidate: [["r2-objects", bucket]],
      silentError: true,
    },
  );

  const upload = async (files: FileList | File[]) => {
    const list = Array.from(files);
    if (list.length === 0) return;
    setUploading(true);
    try {
      for (const item of list) {
        await call(`${base}/${encodeKey(prefix + item.name)}`, {
          method: "PUT",
          body: item,
          headers: { "content-type": item.type || "application/octet-stream" },
        });
      }
      notifyDone(t("r2.uploaded", { count: list.length }));
      listing.refetch();
    } catch (e) {
      notifyFailed(e, t);
    } finally {
      setUploading(false);
      if (file.current) file.current.value = "";
    }
  };

  const download = async (key: string) => {
    try {
      const res = await apiRaw(accountPath(account, `${base}/${encodeKey(key)}`));
      downloadBlob(await res.blob(), key.split("/").pop() || key);
    } catch (e) {
      notifyFailed(e, t);
    }
  };

  const publicHost = custom.data?.domains.find((d) => d.enabled)?.domain ?? (dev.data?.enabled ? dev.data.domain : undefined);
  const parts = prefix.split("/").filter(Boolean);
  const q = filter.trim().toLowerCase();
  const visibleFolders = (info?.delimited ?? []).filter((p) => !q || p.slice(prefix.length).toLowerCase().includes(q));
  const visibleObjects = (listing.data?.result ?? []).filter((o) => !q || o.key.slice(prefix.length).toLowerCase().includes(q));
  const allChecked = visibleObjects.length > 0 && visibleObjects.every((o) => selected.has(o.key));

  return (
    <div
      onDragOver={(e) => {
        e.preventDefault();
        if (!dragging) setDragging(true);
      }}
      onDragLeave={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setDragging(false);
      }}
      onDrop={(e) => {
        e.preventDefault();
        setDragging(false);
        if (e.dataTransfer.files?.length) upload(e.dataTransfer.files);
      }}
      className={dragging ? "rounded-xl ring-2 ring-kumo-brand ring-offset-2" : undefined}
    >
      <Section
        title={
          <Breadcrumbs size="sm">
            {parts.length === 0 ? (
              <Breadcrumbs.Current>{bucket}</Breadcrumbs.Current>
            ) : (
              <>
                <button type="button" className="text-kumo-link" onClick={() => go("")}>
                  {bucket}
                </button>
                {parts.map((p, i) => (
                  <Fragment key={i}>
                    <Breadcrumbs.Separator />
                    {i === parts.length - 1 ? (
                      <Breadcrumbs.Current>{p}</Breadcrumbs.Current>
                    ) : (
                      <button type="button" className="text-kumo-link" onClick={() => go(parts.slice(0, i + 1).join("/") + "/")}>
                        {p}
                      </button>
                    )}
                  </Fragment>
                ))}
              </>
            )}
          </Breadcrumbs>
        }
        toolbar={
          (listing.data?.result.length ?? 0) > 0 || (info?.delimited?.length ?? 0) > 0 ? (
            <>
              <SearchField value={filter} onChange={setFilter} placeholder={t("r2.filterObjects")} />
              <span className="text-xs text-kumo-subtle">{t("r2.dropHint")}</span>
            </>
          ) : undefined
        }
        actions={
          <>
            <input ref={file} type="file" multiple className="hidden" onChange={(e) => e.target.files?.length && upload(e.target.files)} />
            <Button size="sm" variant="secondary" icon={FolderPlusIcon} onClick={() => setCreatingFolder(true)}>
              {t("r2.newFolder")}
            </Button>
            <Button size="sm" variant="primary" icon={UploadSimpleIcon} loading={uploading} onClick={() => file.current?.click()}>
              {t("r2.upload")}
            </Button>
          </>
        }
        flush
      >
        <BulkBar count={selected.size} onClear={() => setSelected(new Set())}>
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

        {listing.isPending ? (
          <Loading />
        ) : listing.isError ? (
          <ErrorBanner error={listing.error} onRetry={() => listing.refetch()} />
        ) : listing.data.result.length === 0 && !info?.delimited?.length ? (
          <EmptyState
            title={t("r2.noObjects")}
            description={t("r2.noObjectsHelp")}
            action={
              <Button size="sm" icon={UploadSimpleIcon} onClick={() => file.current?.click()}>
                {t("r2.upload")}
              </Button>
            }
          />
        ) : visibleFolders.length === 0 && visibleObjects.length === 0 ? (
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
                        if (checked) setSelected(new Set(visibleObjects.map((o) => o.key)));
                        else setSelected(new Set());
                      }}
                    />
                  </Table.Head>
                  <Table.Head>{t("common.name")}</Table.Head>
                  <Table.Head>{t("r2.size")}</Table.Head>
                  <Table.Head>{t("r2.type")}</Table.Head>
                  <Table.Head>{t("r2.modified")}</Table.Head>
                  <Table.Head />
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {visibleFolders.map((p) => (
                  <Table.Row key={p}>
                    <Table.Cell className="w-9" />
                    <Table.Cell>
                      <button type="button" className="flex items-center gap-2 text-kumo-link hover:underline" onClick={() => go(p)}>
                        <FolderIcon size={16} />
                        {p.slice(prefix.length)}
                      </button>
                    </Table.Cell>
                    <Table.Cell />
                    <Table.Cell />
                    <Table.Cell />
                    <Table.Cell />
                  </Table.Row>
                ))}
                {visibleObjects.map((o) => (
                  <Table.Row key={o.key} className="group">
                    <Table.Cell className="w-9">
                      <RowCheck
                        checked={selected.has(o.key)}
                        label={o.key}
                        onChange={(checked) => {
                          setSelected((prev) => {
                            const next = new Set(prev);
                            if (checked) next.add(o.key);
                            else next.delete(o.key);
                            return next;
                          });
                        }}
                      />
                    </Table.Cell>
                    <Table.Cell>
                      <button
                        type="button"
                        className="flex items-center gap-2 text-left text-kumo-link hover:underline"
                        onClick={() => setInspecting(o)}
                      >
                        <FileIcon size={16} className="shrink-0 text-kumo-subtle" />
                        <Mono>{o.key.slice(prefix.length)}</Mono>
                      </button>
                    </Table.Cell>
                    <Table.Cell className="tabular-nums">{f.bytes(o.size)}</Table.Cell>
                    <Table.Cell className="text-kumo-subtle">{o.http_metadata?.contentType ?? "—"}</Table.Cell>
                    <Table.Cell>
                      <Time value={o.last_modified} />
                    </Table.Cell>
                    <Table.Cell className="w-px text-right whitespace-nowrap">
                      <Button variant="ghost" size="sm" shape="square" aria-label={t("r2.download", { name: o.key })} onClick={() => download(o.key)}>
                        <DownloadSimpleIcon size={16} />
                      </Button>
                      <Button variant="ghost" size="sm" shape="square" aria-label={t("r2.deleteObject", { name: o.key })} onClick={() => setRemoving(o.key)}>
                        <TrashIcon size={16} />
                      </Button>
                    </Table.Cell>
                  </Table.Row>
                ))}
              </Table.Body>
            </Table>
            <CursorPager
              page={pages.page}
              hasNext={!!info?.is_truncated && !!info.cursor}
              onNext={() => {
                setSelected(new Set());
                pages.next(info!.cursor!);
              }}
              onBack={() => {
                setSelected(new Set());
                pages.back();
              }}
            />
          </>
        )}

        {inspecting && (
          <ObjectPreviewDrawer
            bucket={bucket}
            object={inspecting}
            publicHost={publicHost}
            onClose={() => setInspecting(undefined)}
            onDownload={() => download(inspecting.key)}
            onDelete={() => {
              const k = inspecting.key;
              setInspecting(undefined);
              setRemoving(k);
            }}
          />
        )}

        <FormDialog
          open={creatingFolder}
          onOpenChange={(o) => {
            setCreatingFolder(o);
            if (!o) setFolderName("");
          }}
          title={t("r2.newFolder")}
          description={t("r2.newFolderHelp")}
          submitLabel={t("r2.openFolder")}
          disabled={!folderName.trim() || folderName.includes("..")}
          onSubmit={async () => {
            const clean = folderName.trim().replace(/^\/+|\/+$/g, "");
            if (clean) go(`${prefix}${clean}/`);
          }}
        >
          <Input
            label={t("r2.folderName")}
            placeholder="assets/images"
            value={folderName}
            onChange={(e) => setFolderName(e.target.value)}
            autoComplete="off"
          />
        </FormDialog>

        <FormDialog
          open={confirmBulkDelete}
          onOpenChange={setConfirmBulkDelete}
          title={t("r2.bulkDeleteTitle", { count: selected.size })}
          description={t("r2.bulkDeleteHelp", { count: selected.size })}
          submitLabel={t("bulk.deleteSelected")}
          destructive
          onSubmit={async () => {
            await bulkDelete.mutateAsync(Array.from(selected));
            setSelected(new Set());
          }}
        />

        <ConfirmDelete
          open={removing !== undefined}
          onOpenChange={(o) => !o && setRemoving(undefined)}
          kind={t("kinds.object")}
          name={removing ?? ""}
          onConfirm={async () => {
            await remove.mutateAsync(removing!);
          }}
        />
      </Section>
    </div>
  );
}

const MAX_IMAGE_PREVIEW = 5 << 20;
const MAX_TEXT_PREVIEW = 256 << 10;

function isImageType(ct: string, key: string): boolean {
  return ct.startsWith("image/") && !ct.includes("svg")
    ? true
    : /\.(png|jpe?g|gif|webp|avif|ico|bmp)$/i.test(key);
}

function isTextType(ct: string, key: string): boolean {
  if (ct.startsWith("text/") || ct.includes("json") || ct.includes("xml") || ct.includes("javascript") || ct.includes("svg")) {
    return true;
  }
  return /\.(txt|md|json|ya?ml|toml|csv|xml|html?|css|js|ts|tsx|jsx|sql|log|svg|sh|ndjson)$/i.test(key);
}

function ObjectPreviewDrawer({
  bucket,
  object,
  publicHost,
  onClose,
  onDownload,
  onDelete,
}: {
  bucket: string;
  object: R2Object;
  publicHost?: string;
  onClose: () => void;
  onDownload: () => void;
  onDelete: () => void;
}) {
  const { t } = useTranslation();
  const f = useFormat();
  const { account } = useAccountApi();
  const ct = object.http_metadata?.contentType ?? "";
  const canImage = isImageType(ct, object.key) && object.size <= MAX_IMAGE_PREVIEW;
  const canText = !canImage && isTextType(ct, object.key) && object.size <= MAX_TEXT_PREVIEW;

  const preview = useQuery({
    queryKey: [account, "r2-preview", bucket, object.key, object.etag],
    enabled: canImage || canText,
    queryFn: async () => {
      const res = await apiRaw(accountPath(account, `/r2/buckets/${encodeURIComponent(bucket)}/objects/${encodeKey(object.key)}`));
      if (canImage) {
        return { kind: "image" as const, blob: await res.blob() };
      }
      const raw = await res.text();
      let formatted = raw;
      if (ct.includes("json") || object.key.endsWith(".json")) {
        try {
          formatted = JSON.stringify(JSON.parse(raw), null, 2);
        } catch {
          // Keep raw text.
        }
      }
      return { kind: "text" as const, text: formatted };
    },
  });

  const imgUrl = useMemo(() => {
    if (preview.data?.kind === "image") {
      return URL.createObjectURL(preview.data.blob);
    }
    return undefined;
  }, [preview.data]);

  useEffect(() => {
    if (!imgUrl) return;
    return () => URL.revokeObjectURL(imgUrl);
  }, [imgUrl]);

  const publicUrl = publicHost ? `https://${publicHost}/${encodeKey(object.key)}` : undefined;
  const customEntries = Object.entries(object.custom_metadata ?? {});

  return (
    <Drawer
      open
      onOpenChange={(o) => !o && onClose()}
      title={<Mono>{object.key.split("/").pop() || object.key}</Mono>}
      description={<CopyChip value={object.key} />}
      actions={
        <Button type="button" size="sm" variant="secondary" icon={DownloadSimpleIcon} onClick={onDownload}>
          {t("r2.downloadShort")}
        </Button>
      }
      footer={
        <>
          <Button type="button" size="sm" variant="secondary-destructive" icon={TrashIcon} onClick={onDelete}>
            {t("common.delete")}
          </Button>
          <Button type="button" variant="secondary" onClick={onClose}>
            {t("common.close")}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-5">
        <Facts
          items={[
            [t("r2.size"), f.bytes(object.size)],
            [t("r2.type"), <Mono key="ct">{ct || "application/octet-stream"}</Mono>],
            ["ETag", <Mono key="etag">{object.etag}</Mono>],
            [t("r2.modified"), <Time key="m" value={object.last_modified} absolute />],
            ...(object.storage_class ? [[t("r2.storageClass"), object.storage_class] as [string, string]] : []),
          ]}
        />

        {publicUrl && (
          <div className="flex flex-col gap-1.5">
            <span className="text-xs font-medium text-kumo-subtle">{t("r2.publicObjectUrl")}</span>
            <ClipboardText text={publicUrl} size="base" />
          </div>
        )}

        {customEntries.length > 0 && (
          <div className="flex flex-col gap-2">
            <span className="text-sm font-medium">{t("r2.customMetadata")}</span>
            <div className="rounded-lg border border-kumo-hairline">
              <Table>
                <Table.Body>
                  {customEntries.map(([k, v]) => (
                    <Table.Row key={k}>
                      <Table.Cell className="font-mono text-xs text-kumo-subtle">{k}</Table.Cell>
                      <Table.Cell className="font-mono text-xs">{v}</Table.Cell>
                    </Table.Row>
                  ))}
                </Table.Body>
              </Table>
            </div>
          </div>
        )}

        <div className="flex flex-col gap-2">
          <span className="text-sm font-medium">{t("r2.preview")}</span>
          {!canImage && !canText ? (
            <p className="rounded-lg border border-kumo-hairline bg-kumo-canvas p-4 text-sm text-kumo-subtle">
              {t("r2.previewUnavailable")}
            </p>
          ) : preview.isPending ? (
            <Loading />
          ) : preview.isError ? (
            <ErrorBanner error={preview.error} />
          ) : preview.data?.kind === "image" && imgUrl ? (
            <div className="flex items-center justify-center rounded-lg border border-kumo-hairline bg-kumo-canvas p-4">
              <img src={imgUrl} alt={object.key} className="max-h-96 max-w-full rounded object-contain" />
            </div>
          ) : preview.data?.kind === "text" ? (
            <pre className="max-h-96 overflow-auto rounded-lg border border-kumo-hairline bg-kumo-canvas p-3 font-mono text-xs">
              {preview.data.text}
            </pre>
          ) : null}
        </div>
      </div>
    </Drawer>
  );
}

function BucketSettings({ bucket }: { bucket: string }) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const b = `/r2/buckets/${encodeURIComponent(bucket)}`;
  const dev = useAccountQuery<R2DevUrl>(["r2-dev", bucket], `${b}/domains/managed`);
  const custom = useAccountQuery<{ domains: R2CustomDomain[] }>(["r2-custom", bucket], `${b}/domains/custom`);
  const lifecycle = useAccountQuery<{ rules: R2LifecycleRule[] }>(["r2-lifecycle", bucket], `${b}/lifecycle`);
  const cors = useAccountQuery<{ rules: R2CorsRule[] }>(["r2-cors", bucket], `${b}/cors`);
  const notifications = useAccountQuery<{ queues: R2NotificationQueue[] }>(
    ["r2-notifications", bucket],
    `/event_notifications/r2/${encodeURIComponent(bucket)}/configuration`,
  );
  const [addingDomain, setAddingDomain] = useState(false);
  const [removingDomain, setRemovingDomain] = useState<string>();
  const [editingRules, setEditingRules] = useState(false);
  const [editingCors, setEditingCors] = useState(false);
  const [addingNotification, setAddingNotification] = useState(false);
  const [removingNotification, setRemovingNotification] = useState<{ queueId: string; ruleId: string; label: string }>();

  const clearCors = useChange(() => call(`${b}/cors`, { method: "DELETE" }), {
    done: t("r2.corsCleared"),
    invalidate: [["r2-cors", bucket]],
  });

  const toggleDev = useChange((enabled: boolean) => call(`${b}/domains/managed`, { method: "PUT", json: { enabled } }), {
    done: (_, on) => (on ? t("r2.publicOn") : t("r2.publicOff")),
    invalidate: [["r2-dev", bucket]],
  });
  const removeDomain = useChange(
    (domain: string) => call(`${b}/domains/custom/${encodeURIComponent(domain)}`, { method: "DELETE" }),
    { invalidate: [["r2-custom", bucket]], silentError: true },
  );
  const removeNotification = useChange(
    ({ queueId, ruleId }: { queueId: string; ruleId: string }) =>
      call(`/event_notifications/r2/${encodeURIComponent(bucket)}/configuration/queues/${encodeURIComponent(queueId)}`, {
        method: "DELETE",
        json: { ruleIds: [ruleId] },
      }),
    {
      done: t("r2.notificationDeleted"),
      invalidate: [["r2-notifications", bucket]],
      silentError: true,
    },
  );

  return (
    <div className="flex flex-col gap-6">
      <Section title={t("r2.publicAccess")} description={t("r2.publicAccessHelp")}>
        <Async query={dev}>
          {(d) => (
            <div className="flex flex-col gap-3">
              <Switch
                label={t("r2.publicUrl")}
                checked={d.enabled}
                transitioning={toggleDev.isPending}
                onClick={() => toggleDev.mutate(!d.enabled)}
              />
              {d.enabled && d.domain && <ClipboardText text={`https://${d.domain}`} size="base" />}
            </div>
          )}
        </Async>
      </Section>

      <Section
        title={t("r2.customDomains")}
        description={t("r2.customDomainsHelp")}
        actions={
          <Button size="sm" icon={PlusIcon} onClick={() => setAddingDomain(true)}>
            {t("r2.addDomain")}
          </Button>
        }
        flush
      >
        <Async query={custom} empty={(c) => c.domains.length === 0} emptyState={<EmptyState title={t("r2.noDomains")} />}>
          {(c) => (
            <Table>
              <Table.Body>
                {c.domains.map((d) => (
                  <Table.Row key={d.domain}>
                    <Table.Cell>
                      <Mono>{d.domain}</Mono>
                    </Table.Cell>
                    <Table.Cell className="text-kumo-subtle">{d.zoneName}</Table.Cell>
                    <Table.Cell className="w-px text-right whitespace-nowrap">
                      <Button variant="ghost" size="sm" shape="square" aria-label={t("r2.removeDomain", { name: d.domain })} onClick={() => setRemovingDomain(d.domain)}>
                        <TrashIcon size={16} />
                      </Button>
                    </Table.Cell>
                  </Table.Row>
                ))}
              </Table.Body>
            </Table>
          )}
        </Async>
      </Section>

      <Section
        title={t("r2.cors")}
        description={t("r2.corsHelp")}
        actions={
          <div className="flex items-center gap-2">
            {cors.data && cors.data.rules.length > 0 && (
              <Button
                size="sm"
                variant="secondary-destructive"
                loading={clearCors.isPending}
                onClick={() => clearCors.mutate()}
              >
                {t("r2.corsClear")}
              </Button>
            )}
            <Button size="sm" onClick={() => setEditingCors(true)} disabled={!cors.data}>
              {t("common.edit")}
            </Button>
          </div>
        }
      >
        <Async query={cors}>
          {(c) =>
            c.rules.length === 0 ? (
              <span className="text-kumo-subtle">{t("r2.noCors")}</span>
            ) : (
              <div className="flex flex-col gap-3">
                {c.rules.map((rule, idx) => (
                  <div
                    key={rule.id ?? idx}
                    className="flex flex-col gap-2 rounded-lg border border-kumo-line bg-kumo-canvas p-3"
                  >
                    <div className="flex flex-wrap items-center gap-1.5">
                      {rule.id && <Mono className="text-xs font-medium">{rule.id}</Mono>}
                      {rule.allowed.methods.map((m) => (
                        <Badge key={m} variant="info">
                          {m}
                        </Badge>
                      ))}
                      {rule.maxAgeSeconds !== undefined && (
                        <Badge variant="neutral">{t("r2.corsMaxAge", { seconds: rule.maxAgeSeconds })}</Badge>
                      )}
                    </div>
                    <div className="flex flex-wrap items-center gap-1.5 text-xs">
                      <span className="text-kumo-subtle">{t("r2.corsOrigins")}</span>
                      {rule.allowed.origins.map((o) => (
                        <Mono key={o}>{o}</Mono>
                      ))}
                    </div>
                  </div>
                ))}
              </div>
            )
          }
        </Async>
      </Section>

      <Section
        title={t("r2.lifecycle")}
        description={t("r2.lifecycleHelp")}
        actions={
          <Button size="sm" onClick={() => setEditingRules(true)} disabled={!lifecycle.data}>
            {t("common.edit")}
          </Button>
        }
      >
        <Async query={lifecycle}>
          {(l) =>
            l.rules.length === 0 ? (
              <span className="text-kumo-subtle">{t("r2.noRules")}</span>
            ) : (
              <div className="flex flex-col gap-2.5">
                {l.rules.map((rule, idx) => (
                  <div key={rule.id || idx} className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-kumo-line bg-kumo-canvas p-3 text-sm">
                    <div className="flex flex-wrap items-center gap-2">
                      <Mono className="font-medium">{rule.id}</Mono>
                      <Badge variant={rule.enabled !== false ? "success" : "neutral"}>
                        {rule.enabled !== false ? t("common.enabled") : t("common.disabled")}
                      </Badge>
                      {rule.conditions?.prefix && (
                        <Badge variant="neutral">
                          {t("r2.prefixFilter")}: {rule.conditions.prefix}
                        </Badge>
                      )}
                    </div>
                    <div className="flex flex-wrap items-center gap-2 text-xs text-kumo-subtle">
                      {rule.deleteObjectsTransition?.condition?.maxAge && (
                        <span>
                          {t("r2.lifecycleExpireSummary", {
                            days: Math.round(rule.deleteObjectsTransition.condition.maxAge / 86400),
                          })}
                        </span>
                      )}
                      {rule.abortMultipartUploadsTransition?.condition?.maxAge && (
                        <span>
                          {t("r2.lifecycleAbortSummary", {
                            days: Math.round(rule.abortMultipartUploadsTransition.condition.maxAge / 86400),
                          })}
                        </span>
                      )}
                    </div>
                  </div>
                ))}
              </div>
            )
          }
        </Async>
      </Section>

      <Section
        title={t("r2.notifications")}
        description={t("r2.notificationsHelp")}
        actions={
          <Button size="sm" icon={PlusIcon} onClick={() => setAddingNotification(true)}>
            {t("r2.addNotification")}
          </Button>
        }
        flush
      >
        <Async
          query={notifications}
          empty={(n) => n.queues.length === 0}
          emptyState={<EmptyState title={t("r2.noNotifications")} />}
        >
          {(n) => (
            <Table>
              <Table.Header>
                <Table.Row>
                  <Table.Head>{t("r2.queue")}</Table.Head>
                  <Table.Head>{t("r2.events")}</Table.Head>
                  <Table.Head>{t("r2.filter")}</Table.Head>
                  <Table.Head />
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {n.queues.flatMap((q) =>
                  q.rules.map((r) => (
                    <Table.Row key={r.ruleId}>
                      <Table.Cell className="font-medium">{q.queueName}</Table.Cell>
                      <Table.Cell>
                        <div className="flex flex-wrap gap-1">
                          {r.actions.map((act) => (
                            <Badge key={act} variant="neutral">
                              {act}
                            </Badge>
                          ))}
                        </div>
                      </Table.Cell>
                      <Table.Cell>
                        <Mono>{[r.prefix && `${r.prefix}*`, r.suffix && `*${r.suffix}`].filter(Boolean).join(" ") || "*"}</Mono>
                      </Table.Cell>
                      <Table.Cell className="w-px text-right whitespace-nowrap">
                        <Button
                          variant="ghost"
                          size="sm"
                          shape="square"
                          aria-label={t("r2.deleteNotification")}
                          onClick={() =>
                            setRemovingNotification({
                              queueId: q.queueId,
                              ruleId: r.ruleId,
                              label: `${q.queueName} (${r.actions.join(", ")})`,
                            })
                          }
                        >
                          <TrashIcon size={16} />
                        </Button>
                      </Table.Cell>
                    </Table.Row>
                  )),
                )}
              </Table.Body>
            </Table>
          )}
        </Async>
      </Section>

      <AddCustomDomain bucket={bucket} open={addingDomain} onOpenChange={setAddingDomain} />
      <AddNotificationDialog bucket={bucket} open={addingNotification} onOpenChange={setAddingNotification} />
      <ConfirmDelete
        open={removingDomain !== undefined}
        onOpenChange={(o) => !o && setRemovingDomain(undefined)}
        kind={t("kinds.domain")}
        name={removingDomain ?? ""}
        confirmLabel={t("common.remove")}
        consequence={t("r2.removeDomainConsequence")}
        onConfirm={async () => {
          await removeDomain.mutateAsync(removingDomain!);
        }}
      />
      <FormDialog
        open={removingNotification !== undefined}
        onOpenChange={(o) => !o && setRemovingNotification(undefined)}
        title={t("r2.deleteNotification")}
        description={removingNotification?.label}
        submitLabel={t("common.remove")}
        destructive
        onSubmit={async () => {
          await removeNotification.mutateAsync({
            queueId: removingNotification!.queueId,
            ruleId: removingNotification!.ruleId,
          });
        }}
      />
      {editingRules && lifecycle.data && (
        <LifecycleEditor bucket={bucket} rules={lifecycle.data.rules} onClose={() => setEditingRules(false)} />
      )}
      {editingCors && cors.data && (
        <CorsEditor bucket={bucket} rules={cors.data.rules} onClose={() => setEditingCors(false)} />
      )}
    </div>
  );
}

function AddCustomDomain({ bucket, open, onOpenChange }: { bucket: string; open: boolean; onOpenChange: (o: boolean) => void }) {
  const { t } = useTranslation();
  const { account, call } = useAccountApi();
  const zones = useQuery({
    queryKey: [account, "zones"],
    queryFn: () => api<Zone[]>("/client/v4/zones", { query: { "account.id": account } }),
    enabled: open,
  });
  const [zone, setZone] = useState("");
  const [domain, setDomain] = useState("");
  const add = useChange(
    () =>
      call(`/r2/buckets/${encodeURIComponent(bucket)}/domains/custom`, {
        method: "POST",
        json: { domain: domain.trim(), zoneId: zone, enabled: true },
      }),
    { done: t("r2.domainAdded", { name: domain.trim() }), invalidate: [["r2-custom", bucket]], silentError: true },
  );
  return (
    <FormDialog
      open={open}
      onOpenChange={(o) => {
        onOpenChange(o);
        if (!o) setDomain("");
      }}
      title={t("r2.addDomain")}
      description={t("r2.addDomainHelp")}
      submitLabel={t("common.add")}
      disabled={!zone || !domain.trim()}
      onSubmit={async () => {
        await add.mutateAsync();
      }}
    >
      {zones.data && zones.data.length === 0 ? (
        <p className="text-kumo-subtle">{t("r2.noZones")}</p>
      ) : (
        <Select
          label={t("r2.zone")}
          hideLabel={false}
          value={zone}
          onValueChange={(v) => setZone(String(v))}
          items={Object.fromEntries((zones.data ?? []).map((z) => [z.id, z.name]))}
          loading={zones.isPending}
        >
          {(zones.data ?? []).map((z) => (
            <Select.Option key={z.id} value={z.id}>
              {z.name}
            </Select.Option>
          ))}
        </Select>
      )}
      <Input label={t("r2.domain")} placeholder="files.example.com" value={domain} onChange={(e) => setDomain(e.target.value)} />
    </FormDialog>
  );
}
