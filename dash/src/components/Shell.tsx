import { Button } from "@cloudflare/kumo/components/button";
import { DropdownMenu } from "@cloudflare/kumo/components/dropdown";
import { Select } from "@cloudflare/kumo/components/select";
import { Sidebar } from "@cloudflare/kumo/components/sidebar";
import {
  BuildingsIcon,
  CodeIcon,
  CubeIcon,
  DatabaseIcon,
  DesktopIcon,
  FlowArrowIcon,
  GearIcon,
  GlobeIcon,
  HouseIcon,
  KeyIcon,
  MagnifyingGlassIcon,
  MoonIcon,
  PackageIcon,
  QueueIcon,
  ShapesIcon,
  ShieldCheckIcon,
  SignOutIcon,
  SunIcon,
  TranslateIcon,
  UserCircleIcon,
} from "@phosphor-icons/react";
import { useQuery } from "@tanstack/react-query";
import { Outlet, useNavigate, useParams, useRouterState } from "@tanstack/react-router";
import { lazy, Suspense, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";

import { type Language, LANGUAGES, setLanguage } from "../i18n";
import { logout, meQuery } from "../lib/session";
import { type ThemeMode, useTheme } from "../lib/theme";
import { Logo } from "./Logo";

const CommandSearch = lazy(() => import("./CommandSearch").then((m) => ({ default: m.CommandSearch })));

const COMPUTE_SECTIONS = [
  { path: "/workers", icon: CodeIcon, label: "nav.workers" },
  { path: "/durable-objects", icon: ShapesIcon, label: "nav.durableObjects" },
  { path: "/containers", icon: CubeIcon, label: "nav.containers" },
  { path: "/workflows", icon: FlowArrowIcon, label: "nav.workflows" },
] as const;

const STORAGE_SECTIONS = [
  { path: "/kv", icon: KeyIcon, label: "nav.kv" },
  { path: "/d1", icon: DatabaseIcon, label: "nav.d1" },
  { path: "/r2", icon: PackageIcon, label: "nav.r2" },
  { path: "/queues", icon: QueueIcon, label: "nav.queues" },
] as const;

const MANAGE_SECTIONS = [
  { path: "/domains", icon: GlobeIcon, label: "nav.domains" },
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
    <Sidebar.Provider defaultOpen className="h-svh">
      <Sidebar>
        <Sidebar.Header>
          <a href="/accounts" className="flex items-center gap-2 px-2 py-1 font-semibold">
            <Logo className="size-6 shrink-0" />
            <span>{t("app.name")}</span>
          </a>
        </Sidebar.Header>
        <Sidebar.Content>
          {me && me.accounts.length > 0 && accountItems && (
            <div className="px-2 pb-2">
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
          )}
          {!base && (
            <Sidebar.Group>
              <Sidebar.Menu>
                <Sidebar.MenuButton icon={BuildingsIcon} href="/accounts" active={pathname === "/accounts" || pathname === "/"}>
                  {t("nav.allAccounts")}
                </Sidebar.MenuButton>
                <Sidebar.MenuButton icon={UserCircleIcon} href="/profile" active={pathname === "/profile"}>
                  {t("nav.profile")}
                </Sidebar.MenuButton>
              </Sidebar.Menu>
            </Sidebar.Group>
          )}
          {base && (
            <>
              <Sidebar.Group>
                <Sidebar.Menu>
                  <Sidebar.MenuButton icon={HouseIcon} href={base} active={active("")}>
                    {t("nav.overview")}
                  </Sidebar.MenuButton>
                </Sidebar.Menu>
              </Sidebar.Group>
              <Sidebar.Group>
                <Sidebar.GroupLabel>{t("nav.groups.compute")}</Sidebar.GroupLabel>
                <Sidebar.Menu>
                  {COMPUTE_SECTIONS.map((s) => (
                    <Sidebar.MenuButton key={s.path} icon={s.icon} href={base + s.path} active={active(s.path)}>
                      {t(s.label)}
                    </Sidebar.MenuButton>
                  ))}
                </Sidebar.Menu>
              </Sidebar.Group>
              <Sidebar.Group>
                <Sidebar.GroupLabel>{t("nav.groups.storage")}</Sidebar.GroupLabel>
                <Sidebar.Menu>
                  {STORAGE_SECTIONS.map((s) => (
                    <Sidebar.MenuButton key={s.path} icon={s.icon} href={base + s.path} active={active(s.path)}>
                      {t(s.label)}
                    </Sidebar.MenuButton>
                  ))}
                </Sidebar.Menu>
              </Sidebar.Group>
              <Sidebar.Group>
                <Sidebar.GroupLabel>{t("nav.groups.manage")}</Sidebar.GroupLabel>
                <Sidebar.Menu>
                  {MANAGE_SECTIONS.map((s) => (
                    <Sidebar.MenuButton key={s.path} icon={s.icon} href={base + s.path} active={active(s.path)}>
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
                <Sidebar.MenuButton icon={ShieldCheckIcon} href="/admin" active={pathname.startsWith("/admin")}>
                  {t("nav.admin")}
                </Sidebar.MenuButton>
              </Sidebar.Menu>
            </Sidebar.Group>
          )}
        </Sidebar.Content>
        <Sidebar.Footer>
          <p className="px-2 text-xs whitespace-normal text-kumo-subtle">{t("app.independent")}</p>
        </Sidebar.Footer>
      </Sidebar>
      <div className="flex h-svh min-w-0 flex-1 flex-col overflow-y-auto">
        <header className="sticky top-0 z-10 flex items-center justify-between gap-2 border-b border-kumo-hairline bg-kumo-base px-4 py-2">
          <div className="flex items-center gap-2">
            <Sidebar.Trigger aria-label={t("nav.toggle")} />
            <Button
              variant="secondary"
              size="sm"
              icon={MagnifyingGlassIcon}
              onClick={() => setSearchOpen(true)}
              aria-label={t("search.open")}
            >
              <span className="hidden sm:inline">{t("search.button")}</span>
            </Button>
          </div>
          <div className="flex items-center gap-1">
            <ThemeMenu />
            <LanguageMenu />
            <UserMenu />
          </div>
        </header>
        <main className="min-w-0 flex-1">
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
            {t(`languages.${i18n.language}`)}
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
  return (
    <DropdownMenu>
      <DropdownMenu.Trigger
        render={
          <Button variant="ghost" size="sm" icon={UserCircleIcon}>
            <span className="max-w-48 truncate">{who}</span>
          </Button>
        }
      />
      <DropdownMenu.Content>
        {me?.user?.email && <div className="px-3 py-2 text-sm text-kumo-subtle">{me.user.email}</div>}
        {me?.admin && <div className="px-3 pb-2 text-sm text-kumo-subtle">{t("nav.platformAdmin")}</div>}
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
