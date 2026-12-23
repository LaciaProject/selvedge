import { Dialog } from "@cloudflare/kumo/components/dialog";
import { Input } from "@cloudflare/kumo/components/input";
import {
  BellRingingIcon,
  BuildingsIcon,
  CodeIcon,
  CubeIcon,
  DatabaseIcon,
  FlowArrowIcon,
  FunnelIcon,
  GearIcon,
  GlobeIcon,
  HouseIcon,
  KeyIcon,
  LockKeyIcon,
  MagnifyingGlassIcon,
  PackageIcon,
  QueueIcon,
  ShapesIcon,
  ShieldCheckIcon,
  UserCircleIcon,
} from "@phosphor-icons/react";
import { useQuery } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { type ComponentType, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";

import { accountPath, api } from "../lib/api";
import { meQuery } from "../lib/session";
import type { AccessApp, Bucket, D1Database, Domain, KvNamespace, Queue, Script, Workflow } from "../lib/types";

type Item = {
  id: string;
  group: string;
  label: string;
  detail?: string;
  to: string;
  icon: ComponentType<{ size?: number; className?: string }>;
};

export function CommandSearch({
  open,
  onOpenChange,
  account,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  account?: string;
}) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const me = useQuery(meQuery).data;
  const [query, setQuery] = useState("");
  const [index, setIndex] = useState(0);

  const scripts = useQuery({
    queryKey: [account, "scripts"],
    queryFn: () => api<Script[]>(accountPath(account!, "/workers/scripts")),
    enabled: open && !!account,
  });
  const kv = useQuery({
    queryKey: [account, "kv"],
    queryFn: () => api<KvNamespace[]>(accountPath(account!, "/storage/kv/namespaces?per_page=100")),
    enabled: open && !!account,
  });
  const d1 = useQuery({
    queryKey: [account, "d1"],
    queryFn: () => api<D1Database[]>(accountPath(account!, "/d1/database")),
    enabled: open && !!account,
  });
  const r2 = useQuery({
    queryKey: [account, "r2"],
    queryFn: () => api<{ buckets: Bucket[] }>(accountPath(account!, "/r2/buckets")),
    enabled: open && !!account,
  });
  const queues = useQuery({
    queryKey: [account, "queues"],
    queryFn: () => api<Queue[]>(accountPath(account!, "/queues")),
    enabled: open && !!account,
  });
  const workflows = useQuery({
    queryKey: [account, "workflows"],
    queryFn: () => api<Workflow[]>(accountPath(account!, "/workflows")),
    enabled: open && !!account,
  });
  const accessApps = useQuery({
    queryKey: [account, "access-apps"],
    queryFn: () => api<AccessApp[]>(accountPath(account!, "/access/apps")),
    enabled: open && !!account,
  });
  const domains = useQuery({
    queryKey: [account, "domains"],
    queryFn: () => api<Domain[]>(accountPath(account!, "/workers/domains")),
    enabled: open && !!account,
  });

  const items = useMemo(() => {
    const out: Item[] = [];
    const navGroup = t("search.groups.navigation");
    if (account) {
      const base = `/accounts/${account}`;
      out.push(
        { id: "nav-overview", group: navGroup, label: t("nav.overview"), to: base, icon: HouseIcon },
        { id: "nav-workers", group: navGroup, label: t("nav.workers"), to: `${base}/workers`, icon: CodeIcon },
        { id: "nav-do", group: navGroup, label: t("nav.durableObjects"), to: `${base}/durable-objects`, icon: ShapesIcon },
        { id: "nav-containers", group: navGroup, label: t("nav.containers"), to: `${base}/containers`, icon: CubeIcon },
        { id: "nav-workflows", group: navGroup, label: t("nav.workflows"), to: `${base}/workflows`, icon: FlowArrowIcon },
        { id: "nav-ai-gateway", group: navGroup, label: t("nav.aiGateway"), to: `${base}/ai-gateway`, icon: FunnelIcon },
        { id: "nav-kv", group: navGroup, label: t("nav.kv"), to: `${base}/kv`, icon: KeyIcon },
        { id: "nav-d1", group: navGroup, label: t("nav.d1"), to: `${base}/d1`, icon: DatabaseIcon },
        { id: "nav-r2", group: navGroup, label: t("nav.r2"), to: `${base}/r2`, icon: PackageIcon },
        { id: "nav-queues", group: navGroup, label: t("nav.queues"), to: `${base}/queues`, icon: QueueIcon },
        { id: "nav-domains", group: navGroup, label: t("nav.domains"), to: `${base}/domains`, icon: GlobeIcon },
        { id: "nav-edge", group: navGroup, label: t("nav.edge"), to: `${base}/edge`, icon: FunnelIcon },
        { id: "nav-access", group: navGroup, label: t("nav.access"), to: `${base}/access`, icon: LockKeyIcon },
        { id: "nav-observability", group: navGroup, label: t("nav.observability"), to: `${base}/observability`, icon: BellRingingIcon },
        { id: "nav-settings", group: navGroup, label: t("nav.settings"), to: `${base}/settings`, icon: GearIcon },
      );
    }
    out.push(
      { id: "nav-accounts", group: navGroup, label: t("nav.allAccounts"), to: "/accounts", icon: BuildingsIcon },
      { id: "nav-profile", group: navGroup, label: t("nav.profile"), to: "/profile", icon: UserCircleIcon },
    );
    if (me?.admin) {
      out.push({ id: "nav-admin", group: navGroup, label: t("nav.admin"), to: "/admin", icon: ShieldCheckIcon });
    }

    const acctGroup = t("search.groups.accounts");
    for (const a of me?.accounts ?? []) {
      out.push({ id: `acct-${a.id}`, group: acctGroup, label: a.name, detail: a.id, to: `/accounts/${a.id}`, icon: BuildingsIcon });
    }

    if (account) {
      const base = `/accounts/${account}`;
      for (const s of scripts.data ?? []) {
        out.push({
          id: `w-${s.id}`,
          group: t("nav.workers"),
          label: s.id,
          to: `${base}/workers/${encodeURIComponent(s.id)}`,
          icon: CodeIcon,
        });
      }
      for (const n of kv.data ?? []) {
        out.push({ id: `kv-${n.id}`, group: t("nav.kv"), label: n.title, detail: n.id, to: `${base}/kv/${n.id}`, icon: KeyIcon });
      }
      for (const db of d1.data ?? []) {
        out.push({ id: `d1-${db.uuid}`, group: t("nav.d1"), label: db.name, detail: db.uuid, to: `${base}/d1/${db.uuid}`, icon: DatabaseIcon });
      }
      for (const b of r2.data?.buckets ?? []) {
        out.push({
          id: `r2-${b.name}`,
          group: t("nav.r2"),
          label: b.name,
          to: `${base}/r2/${encodeURIComponent(b.name)}`,
          icon: PackageIcon,
        });
      }
      for (const q of queues.data ?? []) {
        out.push({
          id: `q-${q.queue_id}`,
          group: t("nav.queues"),
          label: q.queue_name,
          to: `${base}/queues/${q.queue_id}`,
          icon: QueueIcon,
        });
      }
      for (const wf of workflows.data ?? []) {
        out.push({
          id: `wf-${wf.name}`,
          group: t("nav.workflows"),
          label: wf.name,
          to: `${base}/workflows/${encodeURIComponent(wf.name)}`,
          icon: FlowArrowIcon,
        });
      }
      for (const app of accessApps.data ?? []) {
        out.push({
          id: `acc-${app.id}`,
          group: t("nav.access"),
          label: app.name,
          detail: app.domain,
          to: `${base}/access`,
          icon: LockKeyIcon,
        });
      }
      for (const d of domains.data ?? []) {
        out.push({
          id: `dom-${d.id}`,
          group: t("nav.domains"),
          label: d.hostname,
          detail: d.service,
          to: `${base}/domains`,
          icon: GlobeIcon,
        });
      }
    }
    return out;
  }, [account, me, scripts.data, kv.data, d1.data, r2.data, queues.data, workflows.data, accessApps.data, domains.data, t]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return items.slice(0, 24);
    return items
      .filter((it) => it.label.toLowerCase().includes(q) || it.group.toLowerCase().includes(q) || it.detail?.toLowerCase().includes(q))
      .slice(0, 32);
  }, [items, query]);

  const grouped = useMemo(() => {
    const groups: { name: string; entries: { item: Item; flatIndex: number }[] }[] = [];
    const byName = new Map<string, { item: Item; flatIndex: number }[]>();
    filtered.forEach((item, flatIndex) => {
      let bucket = byName.get(item.group);
      if (!bucket) {
        bucket = [];
        byName.set(item.group, bucket);
        groups.push({ name: item.group, entries: bucket });
      }
      bucket.push({ item, flatIndex });
    });
    return groups;
  }, [filtered]);

  const activeIndex = filtered.length === 0 ? 0 : Math.min(index, filtered.length - 1);

  const handleOpenChange = (next: boolean) => {
    if (!next) {
      setQuery("");
      setIndex(0);
    }
    onOpenChange(next);
  };

  const choose = (item: Item) => {
    handleOpenChange(false);
    navigate({ to: item.to });
  };

  return (
    <Dialog.Root open={open} onOpenChange={handleOpenChange}>
      <Dialog size="lg" className="overflow-hidden p-0">
        <div className="flex items-center gap-2 border-b border-kumo-line px-4 py-3">
          <MagnifyingGlassIcon size={18} className="shrink-0 text-kumo-subtle" />
          <Input
            aria-label={t("search.placeholder")}
            placeholder={t("search.placeholder")}
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              setIndex(0);
            }}
            onKeyDown={(e) => {
              if (e.key === "ArrowDown") {
                e.preventDefault();
                setIndex((i) => Math.min(i + 1, Math.max(0, filtered.length - 1)));
              } else if (e.key === "ArrowUp") {
                e.preventDefault();
                setIndex((i) => Math.max(i - 1, 0));
              } else if (e.key === "Enter" && filtered[activeIndex]) {
                e.preventDefault();
                choose(filtered[activeIndex]);
              }
            }}
            autoFocus
            className="w-full"
          />
        </div>
        <div className="max-h-96 overflow-y-auto p-2" role="listbox" aria-label={t("search.results")}>
          {grouped.length === 0 ? (
            <div className="px-4 py-8 text-center text-sm text-kumo-subtle">{t("search.empty")}</div>
          ) : (
            <div className="flex flex-col gap-2">
              {grouped.map((grp) => (
                <div key={grp.name} className="flex flex-col gap-0.5">
                  <div className="px-3 py-1 text-[11px] font-semibold tracking-wider text-kumo-subtle uppercase">
                    {grp.name}
                  </div>
                  {grp.entries.map(({ item, flatIndex }) => {
                    const Icon = item.icon;
                    const selected = flatIndex === activeIndex;
                    return (
                      <button
                        key={item.id}
                        type="button"
                        role="option"
                        aria-selected={selected}
                        onMouseEnter={() => setIndex(flatIndex)}
                        onClick={() => choose(item)}
                        className={`flex w-full items-center justify-between gap-3 rounded-md px-3 py-2 text-left text-sm transition-colors ${
                          selected ? "bg-kumo-tint text-kumo-default" : "text-kumo-default hover:bg-kumo-tint/60"
                        }`}
                      >
                        <span className="flex min-w-0 items-center gap-2.5">
                          <Icon size={16} className={selected ? "shrink-0 text-kumo-brand" : "shrink-0 text-kumo-subtle"} />
                          <span className="truncate font-medium">{item.label}</span>
                          {item.detail && <span className="truncate font-mono text-xs text-kumo-subtle">{item.detail}</span>}
                        </span>
                      </button>
                    );
                  })}
                </div>
              ))}
            </div>
          )}
        </div>
        <div className="flex items-center justify-between gap-4 border-t border-kumo-line bg-kumo-canvas px-4 py-2 text-xs text-kumo-subtle">
          <span>{t("search.hintNavigate")}</span>
          <span>{t("search.hintSelect")}</span>
        </div>
      </Dialog>
    </Dialog.Root>
  );
}
