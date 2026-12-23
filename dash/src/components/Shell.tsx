import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { DropdownMenu } from "@cloudflare/kumo/components/dropdown";
import { Select } from "@cloudflare/kumo/components/select";
import { Sidebar } from "@cloudflare/kumo/components/sidebar";
import {
  BellRingingIcon,
  BuildingsIcon,
  CodeIcon,
  CubeIcon,
  DatabaseIcon,
  DesktopIcon,
  FlowArrowIcon,
  FunnelIcon,
  GearIcon,
  GlobeIcon,
  HouseIcon,
  KeyIcon,
  LockKeyIcon,
  MagnifyingGlassIcon,
  MoonIcon,
  PackageIcon,
  PlusIcon,
  QueueIcon,
  ShapesIcon,
  ShieldCheckIcon,
  SignOutIcon,
  SunIcon,
  TranslateIcon,
  UserCircleIcon,
} from "@phosphor-icons/react";
import { useQuery } from "@tanstack/react-query";
import { Link, Outlet, useNavigate, useParams, useRouterState } from "@tanstack/react-router";
import { lazy, Suspense, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";

import { type Language, LANGUAGES, setLanguage } from "../i18n";
import { logout, meQuery } from "../lib/session";
import { type ThemeMode, useTheme } from "../lib/theme";
import { Logo } from "./Logo";
import { CopyChip } from "./ui";

const CommandSearch = lazy(() => import("./CommandSearch").then((m) => ({ default: m.CommandSearch })));

const COMPUTE_SECTIONS = [
  { path: "/workers", icon: CodeIcon, label: "nav.workers" },
  { path: "/durable-objects", icon: ShapesIcon, label: "nav.durableObjects" },
  { path: "/containers", icon: CubeIcon, label: "nav.containers" },
  { path: "/workflows", icon: FlowArrowIcon, label: "nav.workflows" },
  { path: "/ai-gateway", icon: FunnelIcon, label: "nav.aiGateway" },
] as const;

const STORAGE_SECTIONS = [
  { path: "/kv", icon: KeyIcon, label: "nav.kv" },
  { path: "/d1", icon: DatabaseIcon, label: "nav.d1" },
  { path: "/r2", icon: PackageIcon, label: "nav.r2" },
  { path: "/queues", icon: QueueIcon, label: "nav.queues" },
] as const;

const NETWORK_SECURITY_SECTIONS = [
  { path: "/domains", icon: GlobeIcon, label: "nav.domains" },
  { path: "/edge", icon: FunnelIcon, label: "nav.edge" },
  { path: "/access", icon: LockKeyIcon, label: "nav.access" },
] as const;

const MANAGE_SECTIONS = [
  { path: "/observability", icon: BellRingingIcon, label: "nav.observability" },
  { path: "/settings", icon: GearIcon, label: "nav.settings" },
] as const;

const ALL_ACCOUNTS_VALUE = "__all__";

export function Shell() {
  const { t } = useTranslation();
  const me = useQuery(meQuery).data;
  const params = useParams({ strict: false }) as { account?: string };
  const pathname = useRouterState({ select: (s) => s.location.pathname });
  const navigate = useNavigate();
  const [searchOpen, setSearchOpen] = useState(false);
  const account = params.account;
  const currentAccount = me?.accounts.find((a) => a.id === account);
  const base = account ? `/accounts/${account}` : undefined;
  const active = (path: string) =>
    base !== undefined && (path === "" ? pathname === base || pathname === `${base}/` : pathname.startsWith(base + path));

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setSearchOpen((o) => !o);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const accountItems = me
    ? {
        [ALL_ACCOUNTS_VALUE]: t("nav.allAccounts"),
        ...Object.fromEntries(me.accounts.map((a) => [a.id, a.name])),
      }
    : undefined;

  return (
    <Sidebar.Provider defaultOpen contained className="h-svh overflow-hidden">
      <Sidebar>
        <Sidebar.Header className="border-b border-kumo-hairline px-2.5">
          <Link
            to="/accounts"
            title={t("app.name")}
            className="flex w-full min-w-0 items-center gap-2.5 rounded-md px-1.5 py-1.5 font-semibold text-kumo-default no-underline transition-colors hover:bg-kumo-tint group-data-[state=collapsed]/sidebar:justify-center group-data-[state=collapsed]/sidebar:px-0"
          >
            <Logo className="size-6 shrink-0" />
            <span className="truncate text-[15px] tracking-tight group-data-[state=collapsed]/sidebar:hidden">
              {t("app.name")}
            </span>
          </Link>
        </Sidebar.Header>
        <Sidebar.Content>
          {!base && (
            <Sidebar.Group>
              <Sidebar.Menu>
                <Sidebar.MenuButton
                  icon={BuildingsIcon}
                  href="/accounts"
                  active={pathname === "/accounts" || pathname === "/"}
                  tooltip={t("nav.allAccounts")}
                >
                  {t("nav.allAccounts")}
                </Sidebar.MenuButton>
                <Sidebar.MenuButton
                  icon={UserCircleIcon}
                  href="/profile"
                  active={pathname === "/profile"}
                  tooltip={t("nav.profile")}
                >
                  {t("nav.profile")}
                </Sidebar.MenuButton>
              </Sidebar.Menu>
            </Sidebar.Group>
          )}
          {base && (
            <>
              <Sidebar.Group>
                <Sidebar.Menu>
                  <Sidebar.MenuButton icon={HouseIcon} href={base} active={active("")} tooltip={t("nav.overview")}>
                    {t("nav.overview")}
                  </Sidebar.MenuButton>
                </Sidebar.Menu>
              </Sidebar.Group>
              <Sidebar.Group>
                <Sidebar.GroupLabel>{t("nav.groups.compute")}</Sidebar.GroupLabel>
                <Sidebar.Menu>
                  {COMPUTE_SECTIONS.map((s) => (
                    <Sidebar.MenuButton
                      key={s.path}
                      icon={s.icon}
                      href={base + s.path}
                      active={active(s.path)}
                      tooltip={t(s.label)}
                    >
                      {t(s.label)}
                    </Sidebar.MenuButton>
                  ))}
                </Sidebar.Menu>
              </Sidebar.Group>
              <Sidebar.Group>
                <Sidebar.GroupLabel>{t("nav.groups.storage")}</Sidebar.GroupLabel>
                <Sidebar.Menu>
                  {STORAGE_SECTIONS.map((s) => (
                    <Sidebar.MenuButton
                      key={s.path}
                      icon={s.icon}
                      href={base + s.path}
                      active={active(s.path)}
                      tooltip={t(s.label)}
                    >
                      {t(s.label)}
                    </Sidebar.MenuButton>
                  ))}
                </Sidebar.Menu>
              </Sidebar.Group>
              <Sidebar.Group>
                <Sidebar.GroupLabel>{t("nav.groups.security")}</Sidebar.GroupLabel>
                <Sidebar.Menu>
                  {NETWORK_SECURITY_SECTIONS.map((s) => (
                    <Sidebar.MenuButton
                      key={s.path}
                      icon={s.icon}
                      href={base + s.path}
                      active={active(s.path)}
                      tooltip={t(s.label)}
                    >
                      {t(s.label)}
                    </Sidebar.MenuButton>
                  ))}
                </Sidebar.Menu>
              </Sidebar.Group>
              <Sidebar.Group>
                <Sidebar.GroupLabel>{t("nav.groups.manage")}</Sidebar.GroupLabel>
                <Sidebar.Menu>
                  {MANAGE_SECTIONS.map((s) => (
                    <Sidebar.MenuButton
                      key={s.path}
                      icon={s.icon}
                      href={base + s.path}
                      active={active(s.path)}
                      tooltip={t(s.label)}
                    >
                      {t(s.label)}
                    </Sidebar.MenuButton>
                  ))}
                </Sidebar.Menu>
              </Sidebar.Group>
            </>
          )}
          {me?.admin && (
            <Sidebar.Group>
              <Sidebar.GroupLabel>{t("nav.platform")}</Sidebar.GroupLabel>
              <Sidebar.Menu>
                <Sidebar.MenuButton
                  icon={ShieldCheckIcon}
                  href="/admin"
                  active={pathname.startsWith("/admin")}
                  tooltip={t("nav.admin")}
                >
                  {t("nav.admin")}
                </Sidebar.MenuButton>
              </Sidebar.Menu>
            </Sidebar.Group>
          )}
        </Sidebar.Content>
        {account && (
          <Sidebar.Footer className="border-t border-kumo-hairline p-2.5 group-data-[state=collapsed]/sidebar:hidden">
            <div className="flex flex-col gap-1">
              <span className="px-0.5 text-[11px] font-medium text-kumo-subtle">{t("overview.accountId")}</span>
              <CopyChip value={account} className="w-full justify-between" />
            </div>
          </Sidebar.Footer>
        )}
      </Sidebar>
      <div className="flex h-svh min-w-0 flex-1 flex-col overflow-hidden">
        <header className="z-10 flex h-14 shrink-0 items-center justify-between gap-2 border-b border-kumo-line bg-kumo-base px-3 sm:px-4">
          <div className="flex min-w-0 items-center gap-2">
            <Sidebar.Trigger aria-label={t("nav.toggle")} />
            {me && me.accounts.length > 0 && accountItems && (
              <>
                <span aria-hidden="true" className="hidden h-5 w-px bg-kumo-line sm:block" />
                <div className="w-36 sm:w-48">
                  <Select
                    aria-label={t("nav.account")}
                    value={account ?? (pathname === "/accounts" ? ALL_ACCOUNTS_VALUE : null)}
                    placeholder={t("nav.chooseAccount")}
                    onValueChange={(v) => {
                      if (!v) return;
                      if (v === ALL_ACCOUNTS_VALUE) {
                        navigate({ to: "/accounts" });
                      } else {
                        navigate({ to: "/accounts/$account", params: { account: String(v) } });
                      }
                    }}
                    className="w-full"
                    items={accountItems}
                  >
                    <Select.Option value={ALL_ACCOUNTS_VALUE}>{t("nav.allAccounts")}</Select.Option>
                    {me.accounts.map((a) => (
                      <Select.Option key={a.id} value={a.id}>
                        {a.name}
                      </Select.Option>
                    ))}
                  </Select>
                </div>
                {currentAccount?.suspended && (
                  <Badge variant="error" className="hidden md:inline-flex">
                    {t("quotas.suspended")}
                  </Badge>
                )}
              </>
            )}
            <button
              type="button"
              onClick={() => setSearchOpen(true)}
              aria-label={t("search.open")}
              className="flex h-8 items-center gap-2 rounded-md border border-kumo-line bg-kumo-canvas px-2.5 text-sm text-kumo-subtle transition-colors hover:border-kumo-brand/50 hover:text-kumo-default sm:w-52 lg:w-64"
            >
              <MagnifyingGlassIcon size={15} aria-hidden="true" className="shrink-0" />
              <span className="hidden flex-1 truncate text-left text-xs sm:inline">{t("search.button")}</span>
              <kbd className="hidden rounded border border-kumo-hairline bg-kumo-base px-1.5 py-0.5 font-mono text-[10px] leading-none text-kumo-subtle md:inline-block">
                {t("search.shortcut")}
              </kbd>
            </button>
          </div>
          <div className="flex shrink-0 items-center gap-1">
            {account && <QuickAddMenu account={account} />}
            <ThemeMenu />
            <LanguageMenu />
            <UserMenu />
          </div>
        </header>
        <main className="min-w-0 flex-1 overflow-y-auto">
          <Outlet />
        </main>
      </div>
      {searchOpen && (
        <Suspense fallback={null}>
          <CommandSearch open={searchOpen} onOpenChange={setSearchOpen} account={account} />
        </Suspense>
      )}
    </Sidebar.Provider>
  );
}

function QuickAddMenu({ account }: { account: string }) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const base = `/accounts/${account}`;
  const items = [
    { icon: CodeIcon, label: t("workers.create"), to: `${base}/workers` },
    { icon: KeyIcon, label: t("kv.create"), to: `${base}/kv` },
    { icon: DatabaseIcon, label: t("d1.create"), to: `${base}/d1` },
    { icon: PackageIcon, label: t("r2.create"), to: `${base}/r2` },
    { icon: QueueIcon, label: t("queues.create"), to: `${base}/queues` },
    { icon: LockKeyIcon, label: t("access.addApp"), to: `${base}/access` },
    { icon: GlobeIcon, label: t("nav.domains"), to: `${base}/domains` },
  ];
  return (
    <DropdownMenu>
      <DropdownMenu.Trigger
        render={
          <Button variant="secondary" size="sm" icon={PlusIcon} aria-label={t("nav.quickAdd")}>
            <span className="hidden md:inline">{t("common.add")}</span>
          </Button>
        }
      />
      <DropdownMenu.Content>
        {items.map((it) => (
          <DropdownMenu.Item key={it.to} icon={it.icon} onClick={() => navigate({ to: it.to })}>
            {it.label}
          </DropdownMenu.Item>
        ))}
      </DropdownMenu.Content>
    </DropdownMenu>
  );
}

const THEMES: { mode: ThemeMode; icon: typeof SunIcon; label: string }[] = [
  { mode: "light", icon: SunIcon, label: "theme.light" },
  { mode: "dark", icon: MoonIcon, label: "theme.dark" },
  { mode: "system", icon: DesktopIcon, label: "theme.system" },
];

function ThemeMenu() {
  const { t } = useTranslation();
  const { mode, resolved, setMode } = useTheme();
  const Icon = mode === "system" ? DesktopIcon : resolved === "dark" ? MoonIcon : SunIcon;
  return (
    <DropdownMenu>
      <DropdownMenu.Trigger
        render={<Button variant="ghost" size="sm" shape="square" icon={Icon} aria-label={t("theme.label")} />}
      />
      <DropdownMenu.Content>
        {THEMES.map((th) => (
          <DropdownMenu.Item key={th.mode} icon={th.icon} selected={mode === th.mode} onClick={() => setMode(th.mode)}>
            {t(th.label)}
          </DropdownMenu.Item>
        ))}
      </DropdownMenu.Content>
    </DropdownMenu>
  );
}

function LanguageMenu() {
  const { t, i18n } = useTranslation();
  return (
    <DropdownMenu>
      <DropdownMenu.Trigger
        render={
          <Button variant="ghost" size="sm" icon={TranslateIcon} aria-label={t("nav.language")}>
            <span className="hidden sm:inline">{t(`languages.${i18n.language}`)}</span>
          </Button>
        }
      />
      <DropdownMenu.Content>
        {LANGUAGES.map((l: Language) => (
          <DropdownMenu.Item key={l} selected={i18n.language === l} onClick={() => setLanguage(l)}>
            {t(`languages.${l}`)}
          </DropdownMenu.Item>
        ))}
      </DropdownMenu.Content>
    </DropdownMenu>
  );
}

function UserMenu() {
  const { t } = useTranslation();
  const me = useQuery(meQuery).data;
  const navigate = useNavigate();
  const who = me?.user ? (me.user.name ?? me.user.email ?? me.user.id) : me?.token ? t("nav.tokenSession", { name: me.token.name }) : "";
  const initial = who.trim().slice(0, 1).toUpperCase();
  return (
    <DropdownMenu>
      <DropdownMenu.Trigger
        render={
          <Button variant="ghost" size="sm" className="gap-1.5 pl-1.5">
            {initial ? (
              <span
                aria-hidden="true"
                className="inline-flex size-6 shrink-0 items-center justify-center rounded-full bg-kumo-brand/15 text-xs font-semibold text-kumo-brand"
              >
                {initial}
              </span>
            ) : (
              <UserCircleIcon size={18} aria-hidden="true" />
            )}
            <span className="max-w-32 truncate sm:max-w-44">{who}</span>
          </Button>
        }
      />
      <DropdownMenu.Content>
        {me?.user?.email && <div className="px-3 py-2 text-sm text-kumo-subtle">{me.user.email}</div>}
        {me?.admin && <div className="px-3 pb-2 text-xs font-medium text-kumo-brand">{t("nav.platformAdmin")}</div>}
        <DropdownMenu.Item icon={BuildingsIcon} onClick={() => navigate({ to: "/accounts" })}>
          {t("nav.allAccounts")}
        </DropdownMenu.Item>
        <DropdownMenu.Item icon={UserCircleIcon} onClick={() => navigate({ to: "/profile" })}>
          {t("nav.profile")}
        </DropdownMenu.Item>
        <DropdownMenu.Item icon={SignOutIcon} onClick={() => logout()}>
          {t("nav.logout")}
        </DropdownMenu.Item>
      </DropdownMenu.Content>
    </DropdownMenu>
  );
}
