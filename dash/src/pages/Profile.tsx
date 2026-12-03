import { Badge } from "@cloudflare/kumo/components/badge";
import { Link } from "@cloudflare/kumo/components/link";
import { Table } from "@cloudflare/kumo/components/table";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";

import { EmptyState, Facts, Mono, Page, Section, Time } from "../components/ui";
import { meQuery } from "../lib/session";

export function Profile() {
  const { t } = useTranslation();
  const me = useQuery(meQuery).data;

  const user = me?.user;
  const groups = me?.groups ?? [];

  return (
    <Page title={t("profile.title")} description={t("profile.description")}>
      <Section title={t("profile.identity")}>
        {user ? (
          <Facts
            items={[
              [t("common.name"), user.name ?? "—"],
              [t("settings.email"), user.email ?? "—"],
              [t("profile.userId"), <Mono key="id">{user.id}</Mono>],
              [
                t("admin.role"),
                <Badge key="role" variant={me?.admin ? "info" : "neutral"}>
                  {me?.admin ? t("nav.platformAdmin") : t("profile.memberRole")}
                </Badge>,
              ],
              [
                t("profile.groups"),
                <span key="groups" className="flex flex-wrap gap-1">
                  {groups.length > 0
                    ? groups.map((g) => (
                        <Badge key={g} variant="neutral">
                          {g}
                        </Badge>
                      ))
                    : "—"}
                </span>,
              ],
              [t("common.created"), <Time key="c" value={user.created_on} absolute />],
              [t("settings.lastLogin"), <Time key="l" value={user.last_login_on} />],
            ]}
          />
        ) : (
          <Facts
            items={[
              [t("profile.sessionType"), <Badge key="st" variant="neutral">{t("profile.tokenSession")}</Badge>],
              [t("common.name"), me?.token?.name ?? "—"],
              [
                t("admin.role"),
                <Badge key="role" variant={me?.admin ? "info" : "neutral"}>
                  {me?.admin ? t("nav.platformAdmin") : t("profile.accountTokenRole")}
                </Badge>,
              ],
            ]}
          />
        )}
      </Section>

      <Section title={t("profile.accounts")} description={t("profile.accountsHelp")} flush>
        {!me || me.accounts.length === 0 ? (
          <EmptyState title={t("home.noAccounts")} description={t("home.noAccountsHelp")} />
        ) : (
          <Table>
            <Table.Header>
              <Table.Row>
                <Table.Head>{t("common.name")}</Table.Head>
                <Table.Head>{t("overview.accountId")}</Table.Head>
                <Table.Head>{t("overview.subdomain")}</Table.Head>
              </Table.Row>
            </Table.Header>
            <Table.Body>
              {me.accounts.map((a) => (
                <Table.Row key={a.id}>
                  <Table.Cell>
                    <Link href={`/accounts/${a.id}`}>{a.name}</Link>
                  </Table.Cell>
                  <Table.Cell>
                    <Mono>{a.id}</Mono>
                  </Table.Cell>
                  <Table.Cell>
                    <Mono>{a.subdomain ?? "—"}</Mono>
                  </Table.Cell>
                </Table.Row>
              ))}
            </Table.Body>
          </Table>
        )}
      </Section>
    </Page>
  );
}
