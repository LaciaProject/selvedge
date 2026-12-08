import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { Input } from "@cloudflare/kumo/components/input";
import { Link } from "@cloudflare/kumo/components/link";
import { Select } from "@cloudflare/kumo/components/select";
import { Table } from "@cloudflare/kumo/components/table";
import { GlobeIcon, PencilSimpleIcon, PlusIcon, TrashIcon } from "@phosphor-icons/react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useSearch } from "@tanstack/react-router";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { ConfirmDelete, FormDialog } from "../components/dialogs";
import { UrlTabs } from "../components/TabbedPage";
import { Async, CopyChip, EmptyState, Mono, Page, SearchField, Section } from "../components/ui";
import { api } from "../lib/api";
import { useAccount, useAccountApi, useAccountQuery, useChange } from "../lib/hooks";
import type { Domain, Route, Script, Zone } from "../lib/types";

export function Domains() {
  const { t } = useTranslation();
  const search = useSearch({ strict: false }) as { tab?: string };
  return (
    <Page title={t("domains.title")} description={t("domains.description")}>
      <UrlTabs
        current={search.tab}
        tabs={[
          { value: "domains", label: t("domains.tabs.customDomains"), render: () => <CustomDomainsTab /> },
          { value: "routes", label: t("domains.tabs.routes"), render: () => <RoutesTab /> },
          { value: "zones", label: t("domains.tabs.zones"), render: () => <ZonesTab /> },
        ]}
      />
    </Page>
  );
}

function useAccountZones() {
  const account = useAccount();
  return useQuery({
    queryKey: [account, "zones"],
    queryFn: () => api<Zone[]>("/client/v4/zones", { query: { "account.id": account } }),
  });
}

function CustomDomainsTab() {
  const { t } = useTranslation();
  const { account, call } = useAccountApi();
  const domains = useAccountQuery<Domain[]>(["domains"], "/workers/domains");
  const scripts = useAccountQuery<Script[]>(["scripts"], "/workers/scripts");
  const [adding, setAdding] = useState(false);
  const [removing, setRemoving] = useState<Domain>();
  const [filter, setFilter] = useState("");

  const detach = useChange((id: string) => call(`/workers/domains/${id}`, { method: "DELETE" }), {
    done: t("domains.detached"),
    invalidate: [["domains"]],
    silentError: true,
  });

  const q = filter.trim().toLowerCase();
  const filtered = (domains.data ?? []).filter(
    (d) => !q || d.hostname.toLowerCase().includes(q) || d.service.toLowerCase().includes(q),
  );

  return (
    <div className="flex flex-col gap-4">
      <Section
        title={t("domains.tabs.customDomains")}
        description={t("workers.domainsHelp")}
        count={domains.data?.length}
        toolbar={
          (domains.data?.length ?? 0) > 0 ? (
            <SearchField value={filter} onChange={setFilter} placeholder={t("domains.filter")} />
          ) : undefined
        }
        actions={
          <Button size="sm" icon={PlusIcon} onClick={() => setAdding(true)} disabled={(scripts.data?.length ?? 0) === 0}>
            {t("workers.addDomain")}
          </Button>
        }
        flush
      >
        <Async
          query={domains}
          empty={(list) => list.length === 0}
          emptyState={<EmptyState icon={<GlobeIcon size={32} />} title={t("workers.noDomains")} />}
        >
          {() =>
            filtered.length === 0 ? (
              <EmptyState title={t("common.noMatches")} />
            ) : (
              <Table>
                <Table.Header>
                  <Table.Row>
                    <Table.Head>{t("workers.hostname")}</Table.Head>
                    <Table.Head>{t("domains.worker")}</Table.Head>
                    <Table.Head>{t("admin.zone")}</Table.Head>
                    <Table.Head />
                  </Table.Row>
                </Table.Header>
                <Table.Body>
                  {filtered.map((d) => (
                    <Table.Row key={d.id}>
                      <Table.Cell>
                        <CopyChip value={`https://${d.hostname}`} label={d.hostname} />
                      </Table.Cell>
                      <Table.Cell>
                        <Link href={`/accounts/${account}/workers/${encodeURIComponent(d.service)}`}>{d.service}</Link>
                      </Table.Cell>
                      <Table.Cell>
                        <Badge variant="neutral">{d.zone_name}</Badge>
                      </Table.Cell>
                      <Table.Cell className="w-px text-right whitespace-nowrap">
                        <Button
                          variant="ghost"
                          size="sm"
                          shape="square"
                          aria-label={t("workers.removeDomain", { hostname: d.hostname })}
                          onClick={() => setRemoving(d)}
                        >
                          <TrashIcon size={16} />
                        </Button>
                      </Table.Cell>
                    </Table.Row>
                  ))}
                </Table.Body>
              </Table>
            )
          }
        </Async>
      </Section>
      <AttachDomainDialog open={adding} onOpenChange={setAdding} scripts={scripts.data ?? []} />
      <ConfirmDelete
        open={removing !== undefined}
        onOpenChange={(o) => !o && setRemoving(undefined)}
        kind={t("kinds.domain")}
        name={removing?.hostname ?? ""}
        onConfirm={async () => {
          await detach.mutateAsync(removing!.id);
        }}
      />
    </div>
  );
}

function AttachDomainDialog({
  open,
  onOpenChange,
  scripts,
}: {
  open: boolean;
  onOpenChange: (o: boolean) => void;
  scripts: Script[];
}) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [hostname, setHostname] = useState("");
  const [service, setService] = useState("");
  const chosen = service || scripts[0]?.id || "";
  const attach = useChange(
    () => call("/workers/domains", { method: "PUT", json: { hostname: hostname.trim(), service: chosen, environment: "production" } }),
    { done: t("domains.attached"), invalidate: [["domains"]], silentError: true },
  );
  return (
    <FormDialog
      open={open}
      onOpenChange={(o) => {
        onOpenChange(o);
        if (!o) {
          setHostname("");
          setService("");
        }
      }}
      title={t("workers.addDomain")}
      description={t("workers.addDomainHelp")}
      submitLabel={t("common.add")}
      disabled={!hostname.trim().includes(".") || !chosen}
      onSubmit={async () => {
        await attach.mutateAsync();
      }}
    >
      <Input
        label={t("workers.hostname")}
        placeholder="api.example.com"
        value={hostname}
        onChange={(e) => setHostname(e.target.value)}
        autoComplete="off"
      />
      <Select
        label={t("domains.worker")}
        value={chosen || null}
        onValueChange={(v) => v && setService(String(v))}
        items={Object.fromEntries(scripts.map((s) => [s.id, s.id]))}
      >
        {scripts.map((s) => (
          <Select.Option key={s.id} value={s.id}>
            {s.id}
          </Select.Option>
        ))}
      </Select>
    </FormDialog>
  );
}

type ZoneRoute = Route & { zoneId: string; zoneName: string };

function RoutesTab() {
  const { t } = useTranslation();
  const account = useAccount();
  const qc = useQueryClient();
  const zones = useAccountZones();
  const scripts = useAccountQuery<Script[]>(["scripts"], "/workers/scripts");
  const [adding, setAdding] = useState(false);
  const [editing, setEditing] = useState<ZoneRoute>();
  const [removing, setRemoving] = useState<ZoneRoute>();

  const routes = useQuery({
    queryKey: [account, "zone-routes", (zones.data ?? []).map((z) => z.id)],
    enabled: zones.isSuccess,
    queryFn: async () => {
      const list = zones.data ?? [];
      const perZone = await Promise.all(
        list.map(async (z) => {
          const rs = await api<Route[]>(`/client/v4/zones/${encodeURIComponent(z.id)}/workers/routes`);
          return rs.map((r) => ({ ...r, zoneId: z.id, zoneName: z.name }));
        }),
      );
      return perZone.flat();
    },
  });

  const remove = useChange(
    (r: ZoneRoute) => api(`/client/v4/zones/${encodeURIComponent(r.zoneId)}/workers/routes/${encodeURIComponent(r.id)}`, { method: "DELETE" }),
    { done: t("domains.routeRemoved"), silentError: true },
  );

  return (
    <div className="flex flex-col gap-4">
      <Section
        title={t("domains.tabs.routes")}
        description={t("workers.routesHelp")}
        actions={
          <Button
            size="sm"
            icon={PlusIcon}
            onClick={() => setAdding(true)}
            disabled={(zones.data?.length ?? 0) === 0 || (scripts.data?.length ?? 0) === 0}
          >
            {t("workers.addRoute")}
          </Button>
        }
        flush
      >
        <Async
          query={routes}
          empty={(list) => list.length === 0}
          emptyState={<EmptyState title={t("workers.noRoutes")} description={t("domains.noZonesHint")} />}
        >
          {(list) => (
            <Table>
              <Table.Header>
                <Table.Row>
                  <Table.Head>{t("workers.routePattern")}</Table.Head>
                  <Table.Head>{t("domains.worker")}</Table.Head>
                  <Table.Head>{t("admin.zone")}</Table.Head>
                  <Table.Head />
                </Table.Row>
              </Table.Header>
              <Table.Body>
                {list.map((r) => (
                  <Table.Row key={`${r.zoneId}:${r.id}`}>
                    <Table.Cell>
                      <Mono>{r.pattern}</Mono>
                    </Table.Cell>
                    <Table.Cell>
                      {r.script ? (
                        <Link href={`/accounts/${account}/workers/${encodeURIComponent(r.script)}`}>{r.script}</Link>
                      ) : (
                        <span className="text-kumo-subtle">—</span>
                      )}
                    </Table.Cell>
                    <Table.Cell>
                      <Badge variant="neutral">{r.zoneName}</Badge>
                    </Table.Cell>
                    <Table.Cell className="w-px text-right whitespace-nowrap">
                      <div className="inline-flex items-center gap-1">
                        <Button
                          variant="ghost"
                          size="sm"
                          shape="square"
                          aria-label={t("workers.editRoute")}
                          onClick={() => setEditing(r)}
                        >
                          <PencilSimpleIcon size={16} />
                        </Button>
                        <Button
                          variant="ghost"
                          size="sm"
                          shape="square"
                          aria-label={t("workers.removeRoute", { pattern: r.pattern })}
                          onClick={() => setRemoving(r)}
                        >
                          <TrashIcon size={16} />
                        </Button>
                      </div>
                    </Table.Cell>
                  </Table.Row>
                ))}
              </Table.Body>
            </Table>
          )}
        </Async>
      </Section>
      <AddRouteDialog
        open={adding}
        onOpenChange={setAdding}
        zones={zones.data ?? []}
        scripts={scripts.data ?? []}
        onAdded={() => qc.invalidateQueries({ queryKey: [account, "zone-routes"] })}
      />
      {editing && (
        <EditRouteDialog
          route={editing}
          scripts={scripts.data ?? []}
          onClose={() => setEditing(undefined)}
          onSaved={() => qc.invalidateQueries({ queryKey: [account, "zone-routes"] })}
        />
      )}
      <ConfirmDelete
        open={removing !== undefined}
        onOpenChange={(o) => !o && setRemoving(undefined)}
        kind={t("kinds.route")}
        name={removing?.pattern ?? ""}
        onConfirm={async () => {
          await remove.mutateAsync(removing!);
          await qc.invalidateQueries({ queryKey: [account, "zone-routes"] });
        }}
      />
    </div>
  );
}

function AddRouteDialog({
  open,
  onOpenChange,
  zones,
  scripts,
  onAdded,
}: {
  open: boolean;
  onOpenChange: (o: boolean) => void;
  zones: Zone[];
  scripts: Script[];
  onAdded: () => Promise<void>;
}) {
  const { t } = useTranslation();
  const [zoneId, setZoneId] = useState("");
  const [pattern, setPattern] = useState("");
  const [script, setScript] = useState("");
  const chosenZone = zoneId || zones[0]?.id || "";
  const chosenScript = script || scripts[0]?.id || "";
  const add = useChange(
    () =>
      api(`/client/v4/zones/${encodeURIComponent(chosenZone)}/workers/routes`, {
        method: "POST",
        json: { pattern: pattern.trim(), script: chosenScript },
      }),
    { done: t("domains.routeAdded"), silentError: true },
  );
  return (
    <FormDialog
      open={open}
      onOpenChange={(o) => {
        onOpenChange(o);
        if (!o) {
          setPattern("");
          setZoneId("");
          setScript("");
        }
      }}
      title={t("workers.addRoute")}
      description={t("workers.addRouteHelp")}
      submitLabel={t("common.add")}
      disabled={!chosenZone || !chosenScript || !pattern.trim().includes("/")}
      onSubmit={async () => {
        await add.mutateAsync();
        await onAdded();
      }}
    >
      <Select
        label={t("admin.zone")}
        value={chosenZone || null}
        onValueChange={(v) => v && setZoneId(String(v))}
        items={Object.fromEntries(zones.map((z) => [z.id, z.name]))}
      >
        {zones.map((z) => (
          <Select.Option key={z.id} value={z.id}>
            {z.name}
          </Select.Option>
        ))}
      </Select>
      <Input
        label={t("workers.routePattern")}
        placeholder="*.example.com/api/*"
        value={pattern}
        onChange={(e) => setPattern(e.target.value)}
        autoComplete="off"
      />
      <Select
        label={t("domains.worker")}
        value={chosenScript || null}
        onValueChange={(v) => v && setScript(String(v))}
        items={Object.fromEntries(scripts.map((s) => [s.id, s.id]))}
      >
        {scripts.map((s) => (
          <Select.Option key={s.id} value={s.id}>
            {s.id}
          </Select.Option>
        ))}
      </Select>
    </FormDialog>
  );
}

function EditRouteDialog({
  route,
  scripts,
  onClose,
  onSaved,
}: {
  route: ZoneRoute;
  scripts: Script[];
  onClose: () => void;
  onSaved: () => Promise<void>;
}) {
  const { t } = useTranslation();
  const [pattern, setPattern] = useState(route.pattern);
  const [script, setScript] = useState(route.script ?? "");
  const chosenScript = script || scripts[0]?.id || "";
  const save = useChange(
    () =>
      api(`/client/v4/zones/${encodeURIComponent(route.zoneId)}/workers/routes/${encodeURIComponent(route.id)}`, {
        method: "PUT",
        json: { pattern: pattern.trim(), script: chosenScript },
      }),
    { done: t("domains.routeUpdated"), silentError: true },
  );
  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={t("workers.editRoute")}
      description={route.zoneName}
      submitLabel={t("common.save")}
      disabled={!chosenScript || !pattern.trim().includes("/")}
      onSubmit={async () => {
        await save.mutateAsync();
        await onSaved();
      }}
    >
      <Input
        label={t("workers.routePattern")}
        placeholder="*.example.com/api/*"
        value={pattern}
        onChange={(e) => setPattern(e.target.value)}
        autoComplete="off"
      />
      <Select
        label={t("domains.worker")}
        value={chosenScript || null}
        onValueChange={(v) => v && setScript(String(v))}
        items={Object.fromEntries(scripts.map((s) => [s.id, s.id]))}
      >
        {scripts.map((s) => (
          <Select.Option key={s.id} value={s.id}>
            {s.id}
          </Select.Option>
        ))}
      </Select>
    </FormDialog>
  );
}

function ZonesTab() {
  const { t } = useTranslation();
  const account = useAccount();
  const zones = useAccountZones();
  return (
    <Section title={t("domains.tabs.zones")} description={t("domains.zonesHelp")} flush>
      <Async
        query={zones}
        empty={(list) => list.length === 0}
        emptyState={<EmptyState icon={<GlobeIcon size={32} />} title={t("admin.noZones")} description={t("domains.noZonesHint")} />}
      >
        {(list) => (
          <Table>
            <Table.Header>
              <Table.Row>
                <Table.Head>{t("admin.zone")}</Table.Head>
                <Table.Head>{t("common.status")}</Table.Head>
                <Table.Head>{t("common.id")}</Table.Head>
                <Table.Head />
              </Table.Row>
            </Table.Header>
            <Table.Body>
              {list.map((z) => (
                <Table.Row key={z.id}>
                  <Table.Cell className="font-medium">
                    <Mono>{z.name}</Mono>
                  </Table.Cell>
                  <Table.Cell>
                    <Badge variant="info">{z.status ?? "active"}</Badge>
                  </Table.Cell>
                  <Table.Cell>
                    <CopyChip value={z.id} />
                  </Table.Cell>
                  <Table.Cell className="w-px text-right whitespace-nowrap">
                    <div className="inline-flex items-center gap-3 text-xs">
                      <Link href={`/accounts/${account}/edge?tab=rules`}>{t("nav.edge")}</Link>
                      <Link href={`/accounts/${account}/edge?tab=cache`}>{t("edge.tabs.cache")}</Link>
                    </div>
                  </Table.Cell>
                </Table.Row>
              ))}
            </Table.Body>
          </Table>
        )}
      </Async>
    </Section>
  );
}
