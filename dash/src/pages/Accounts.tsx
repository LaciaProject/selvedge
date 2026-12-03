import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { Grid } from "@cloudflare/kumo/components/grid";
import { Input } from "@cloudflare/kumo/components/input";
import { LayerCard } from "@cloudflare/kumo/components/layer-card";
import { Link } from "@cloudflare/kumo/components/link";
import { ArrowRightIcon, BuildingsIcon, PlusIcon } from "@phosphor-icons/react";
import { useQuery } from "@tanstack/react-query";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { FormDialog } from "../components/dialogs";
import { EmptyState, Mono, Page, SearchField } from "../components/ui";
import { api } from "../lib/api";
import { useChange } from "../lib/hooks";
import { authConfigQuery, meQuery, queryClient } from "../lib/session";

export function Accounts() {
  const { t } = useTranslation();
  const me = useQuery(meQuery).data;
  const config = useQuery(authConfigQuery).data;
  const [filter, setFilter] = useState("");
  const [creating, setCreating] = useState(false);

  const accounts = me?.accounts ?? [];
  const q = filter.trim().toLowerCase();
  const shown = q
    ? accounts.filter(
        (a) =>
          a.name.toLowerCase().includes(q) ||
          a.id.toLowerCase().includes(q) ||
          a.subdomain?.toLowerCase().includes(q),
      )
    : accounts;

  return (
    <Page
      title={t("accounts.title")}
      description={t("accounts.description")}
      actions={
        me?.admin ? (
          <Button icon={PlusIcon} onClick={() => setCreating(true)}>
            {t("admin.createAccount")}
          </Button>
        ) : undefined
      }
    >
      {accounts.length > 1 && <SearchField value={filter} onChange={setFilter} placeholder={t("accounts.filter")} />}
      {accounts.length === 0 ? (
        <EmptyState
          icon={<BuildingsIcon size={32} />}
          title={t("home.noAccounts")}
          description={t("home.noAccountsHelp")}
          action={
            me?.admin ? (
              <Button icon={PlusIcon} onClick={() => setCreating(true)}>
                {t("admin.createAccount")}
              </Button>
            ) : undefined
          }
        />
      ) : shown.length === 0 ? (
        <EmptyState title={t("common.noMatches")} />
      ) : (
        <Grid variant="1-3up" gap="base">
          {shown.map((a) => {
            const base = `/accounts/${a.id}`;
            return (
              <LayerCard key={a.id} className="transition-colors hover:border-kumo-brand/50">
                <LayerCard.Primary className="flex flex-col gap-3">
                  <div className="flex items-start justify-between gap-2">
                    <div className="flex min-w-0 flex-col gap-1">
                      <Link href={base} className="truncate text-base font-semibold">
                        {a.name}
                      </Link>
                      <Mono className="text-xs text-kumo-subtle">{a.id}</Mono>
                    </div>
                    <Link href={base} variant="plain" aria-label={t("accounts.open", { name: a.name })}>
                      <ArrowRightIcon size={18} className="text-kumo-subtle" />
                    </Link>
                  </div>
                  {a.subdomain && config?.workers_dev_zone && (
                    <Mono className="truncate text-xs text-kumo-subtle">
                      {`${a.subdomain}.${config.workers_dev_zone}`}
                    </Mono>
                  )}
                  <div className="flex flex-wrap gap-1.5 pt-1">
                    <Link href={`${base}/workers`} variant="plain">
                      <Badge variant="neutral">{t("nav.workers")}</Badge>
                    </Link>
                    <Link href={`${base}/kv`} variant="plain">
                      <Badge variant="neutral">{t("nav.kv")}</Badge>
                    </Link>
                    <Link href={`${base}/d1`} variant="plain">
                      <Badge variant="neutral">{t("nav.d1")}</Badge>
                    </Link>
                    <Link href={`${base}/r2`} variant="plain">
                      <Badge variant="neutral">{t("nav.r2")}</Badge>
                    </Link>
                    <Link href={`${base}/settings`} variant="plain">
                      <Badge variant="neutral">{t("nav.settings")}</Badge>
                    </Link>
                  </div>
                </LayerCard.Primary>
              </LayerCard>
            );
          })}
        </Grid>
      )}
      {me?.admin && <CreateAccountDialog open={creating} onOpenChange={setCreating} />}
    </Page>
  );
}

function CreateAccountDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (o: boolean) => void }) {
  const { t } = useTranslation();
  const [name, setName] = useState("");
  const create = useChange(() => api("/client/v4/accounts", { method: "POST", json: { name: name.trim() } }), {
    done: t("admin.accountCreated", { name: name.trim() }),
    silentError: true,
  });
  return (
    <FormDialog
      open={open}
      onOpenChange={(o) => {
        onOpenChange(o);
        if (!o) setName("");
      }}
      title={t("admin.createAccount")}
      submitLabel={t("common.create")}
      disabled={!name.trim()}
      onSubmit={async () => {
        await create.mutateAsync();
        await queryClient.invalidateQueries({ queryKey: ["me"] });
        await queryClient.invalidateQueries({ queryKey: ["admin", "accounts"] });
      }}
    >
      <Input label={t("common.name")} value={name} onChange={(e) => setName(e.target.value)} autoComplete="off" />
    </FormDialog>
  );
}
