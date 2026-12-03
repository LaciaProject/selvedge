import { Badge } from "@cloudflare/kumo/components/badge";
import { Text } from "@cloudflare/kumo/components/text";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";

import { accountPath, api } from "../lib/api";
import { useAccount } from "../lib/hooks";
import type { WorkersTlsStatus } from "../lib/types";

export function useWorkersTls(enabled = true) {
  const account = useAccount();
  return useQuery({
    queryKey: [account, "workers-tls"],
    queryFn: () => api<WorkersTlsStatus>(accountPath(account, "/selvedge/workers-tls")),
    enabled,
    retry: false,
    refetchInterval: (q) => (q.state.data?.status === "pending" ? 10_000 : false),
  });
}

/**
 * Displays per-account automatic TLS readiness for `*.<subdomain>.<workersDevZone>`.
 * Renders nothing when the cluster does not have automatic TLS enabled or when no
 * Worker in the account exposes `workers.dev` yet.
 */
export function WorkersTlsBadge({ compact = false }: { compact?: boolean }) {
  const { t } = useTranslation();
  const { data } = useWorkersTls();

  if (!data || !data.enabled || data.status === "disabled" || data.status === "idle") {
    return null;
  }

  const variant =
    data.status === "ready" ? "success" : data.status === "failed" ? "error" : "warning";
  const label =
    data.status === "ready"
      ? t("tls.ready")
      : data.status === "failed"
        ? t("tls.failed")
        : t("tls.pending");
  const detail =
    data.message ??
    (data.status === "pending"
      ? t("tls.pendingHelp")
      : data.status === "failed"
        ? t("tls.failedHelp")
        : undefined);

  if (compact) {
    return (
      <span title={detail ?? data.host ?? undefined} className="inline-flex items-center">
        <Badge variant={variant} appearance="dot">
          {label}
        </Badge>
      </span>
    );
  }

  return (
    <div className="flex flex-col gap-1">
      <div className="flex flex-wrap items-center gap-2">
        <Badge variant={variant} appearance="dot">
          {label}
        </Badge>
        {data.host && (
          <Text variant="secondary" size="xs">
            {data.host}
          </Text>
        )}
      </div>
      {detail && data.status !== "ready" && (
        <Text variant="secondary" size="xs">
          {detail}
        </Text>
      )}
    </div>
  );
}
