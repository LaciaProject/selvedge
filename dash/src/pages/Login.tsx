import { Banner } from "@cloudflare/kumo/components/banner";
import { Button } from "@cloudflare/kumo/components/button";
import { LayerCard } from "@cloudflare/kumo/components/layer-card";
import { SensitiveInput } from "@cloudflare/kumo/components/sensitive-input";
import { Text } from "@cloudflare/kumo/components/text";
import { DesktopIcon, MoonIcon, SignInIcon, SunIcon, WarningCircleIcon } from "@phosphor-icons/react";
import { useQuery } from "@tanstack/react-query";
import { useNavigate, useSearch } from "@tanstack/react-router";
import { type FormEvent, useState } from "react";
import { useTranslation } from "react-i18next";

import { Logo } from "../components/Logo";
import { ErrorBanner, Loading } from "../components/ui";
import { LANGUAGES, setLanguage } from "../i18n";
import { ApiError } from "../lib/api";
import { authConfigQuery, loginWithToken } from "../lib/session";
import { type ThemeMode, useTheme } from "../lib/theme";

/** Login failures the server reports by redirecting here with ?error=. */
const KNOWN_ERRORS = [
  "access_denied",
  "provider_error",
  "provider_unavailable",
  "login_expired",
  "login_failed",
  "server_error",
  "oidc_disabled",
];

const THEME_CYCLE: ThemeMode[] = ["system", "light", "dark"];

/** Only paths on this site. */
function safeReturn(to: string | undefined) {
  return to && to.startsWith("/") && !to.startsWith("//") && !to.startsWith("/login") ? to : "/";
}

export function Login() {
  const { t, i18n } = useTranslation();
  const { mode, resolved, setMode } = useTheme();
  const search = useSearch({ from: "/login" });
  const navigate = useNavigate();
  const config = useQuery(authConfigQuery);
  const [token, setToken] = useState("");
  const [busy, setBusy] = useState(false);
  const [tokenError, setTokenError] = useState<string>();
  const returnTo = safeReturn(search.return_to);

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setTokenError(undefined);
    try {
      await loginWithToken(token.trim());
      navigate({ to: returnTo });
    } catch (err) {
      setTokenError(err instanceof ApiError && err.status === 401 ? t("login.badToken") : t("errors.failed"));
    } finally {
      setBusy(false);
    }
  };

  const nextTheme = () => {
    const idx = THEME_CYCLE.indexOf(mode);
    setMode(THEME_CYCLE[(idx + 1) % THEME_CYCLE.length]);
  };
  const ThemeIcon = mode === "system" ? DesktopIcon : resolved === "dark" ? MoonIcon : SunIcon;

  const error = search.error && (KNOWN_ERRORS.includes(search.error) ? t(`login.errors.${search.error}`) : t("login.errors.login_failed"));

  return (
    <div className="cf-auth-backdrop flex min-h-full flex-col justify-between p-4 sm:p-6">
      <div className="flex items-center justify-between">
        <div className="flex items-center gap-2 font-semibold text-kumo-default">
          <Logo className="size-6" />
          <span className="tracking-tight">{t("app.name")}</span>
        </div>
        <div className="flex items-center gap-2 text-xs text-kumo-subtle">
          <button
            type="button"
            onClick={nextTheme}
            className="inline-flex items-center gap-1.5 rounded-md border border-kumo-hairline bg-kumo-base px-2.5 py-1.5 transition-colors hover:border-kumo-brand/50 hover:text-kumo-default"
            aria-label={t("theme.label")}
          >
            <ThemeIcon size={14} />
            <span>{t(`theme.${mode}`)}</span>
          </button>
          <span className="inline-flex items-center rounded-md border border-kumo-hairline bg-kumo-base p-0.5">
            {LANGUAGES.map((l) => (
              <button
                key={l}
                type="button"
                className={`rounded px-2 py-1 transition-colors ${
                  l === i18n.language
                    ? "bg-kumo-tint font-medium text-kumo-default"
                    : "hover:text-kumo-default"
                }`}
                onClick={() => setLanguage(l)}
              >
                {t(`languages.${l}`)}
              </button>
            ))}
          </span>
        </div>
      </div>

      <div className="mx-auto my-8 flex w-full max-w-md flex-col gap-6">
        <div className="flex flex-col items-center gap-2 text-center">
          <div className="mb-1 inline-flex size-12 items-center justify-center rounded-xl border border-kumo-line bg-kumo-base shadow-xs">
            <Logo className="size-8" />
          </div>
          <Text variant="heading" size="lg" as="h1">
            {t("login.title")}
          </Text>
          <Text variant="secondary" size="sm">
            {t("login.subtitle")}
          </Text>
        </div>

        <LayerCard className="shadow-sm">
          <LayerCard.Primary className="flex flex-col gap-5 p-6 sm:p-7">
            {error && <Banner variant="error" icon={<WarningCircleIcon weight="fill" />} description={error} />}
            {config.isPending && <Loading />}
            {config.isError && <ErrorBanner error={config.error} onRetry={() => config.refetch()} />}
            {config.data?.oidc && (
              <Button
                variant="primary"
                size="lg"
                icon={SignInIcon}
                className="w-full justify-center"
                onClick={() => window.location.assign(`/auth/login?return_to=${encodeURIComponent(returnTo)}`)}
              >
                {t("login.withProvider", { name: config.data.oidc.name })}
              </Button>
            )}
            {config.data?.oidc && config.data.token_login && (
              <div className="flex items-center gap-3 text-xs tracking-wider text-kumo-subtle uppercase">
                <div className="h-px flex-1 bg-kumo-line" />
                {t("login.or")}
                <div className="h-px flex-1 bg-kumo-line" />
              </div>
            )}
            {config.data?.token_login && (
              <form onSubmit={submit} className="flex flex-col gap-3.5">
                <SensitiveInput
                  label={t("login.token")}
                  value={token}
                  onValueChange={setToken}
                  autoComplete="off"
                  error={tokenError}
                />
                <Button
                  type="submit"
                  variant={config.data.oidc ? "secondary" : "primary"}
                  className="w-full justify-center"
                  loading={busy}
                  disabled={!token.trim()}
                >
                  {t("login.withToken")}
                </Button>
              </form>
            )}
          </LayerCard.Primary>
        </LayerCard>
      </div>

      <div aria-hidden="true" className="h-6" />
    </div>
  );
}
