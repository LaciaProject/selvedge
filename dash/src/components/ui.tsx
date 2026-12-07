import { Badge } from "@cloudflare/kumo/components/badge";
import { Banner } from "@cloudflare/kumo/components/banner";
import { Button } from "@cloudflare/kumo/components/button";
import { Empty } from "@cloudflare/kumo/components/empty";
import { Input } from "@cloudflare/kumo/components/input";
import { LayerCard } from "@cloudflare/kumo/components/layer-card";
import { Loader } from "@cloudflare/kumo/components/loader";
import { Text } from "@cloudflare/kumo/components/text";
import { cn } from "@cloudflare/kumo/utils";
import { CheckIcon, CopyIcon, MagnifyingGlassIcon, WarningCircleIcon, XIcon } from "@phosphor-icons/react";
import type { UseQueryResult } from "@tanstack/react-query";
import { type ReactNode, useState } from "react";
import { useTranslation } from "react-i18next";

import { describeError } from "../lib/errors";
import { useFormat } from "../lib/format";

/** Cloudflare-style page frame: breadcrumb trail, heading + meta badges, description, actions and wide canvas. */
export function Page(props: {
  title: ReactNode;
  meta?: ReactNode;
  description?: ReactNode;
  actions?: ReactNode;
  crumbs?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="mx-auto flex w-full max-w-[1360px] flex-col gap-6 px-4 py-5 sm:px-8 sm:py-6">
      <div className="flex flex-col gap-3">
        {props.crumbs}
        <div className="flex flex-wrap items-start justify-between gap-4">
          <div className="flex min-w-0 flex-col gap-1">
            <div className="flex flex-wrap items-center gap-2.5">
              <Text variant="heading" size="lg" as="h1">
                {props.title}
              </Text>
              {props.meta}
            </div>
            {props.description && (
              <div className="max-w-3xl">
                <Text variant="secondary" size="sm">
                  {props.description}
                </Text>
              </div>
            )}
          </div>
          {props.actions && <div className="flex flex-wrap items-center gap-2">{props.actions}</div>}
        </div>
      </div>
      {props.children}
    </div>
  );
}

/** Compact filter input with leading search icon and one-click clear button. */
export function SearchField({
  value,
  onChange,
  placeholder,
  className,
}: {
  value: string;
  onChange: (value: string) => void;
  placeholder: string;
  className?: string;
}) {
  const { t } = useTranslation();
  return (
    <div className={cn("relative flex w-full max-w-sm items-center", className)}>
      <MagnifyingGlassIcon
        size={15}
        aria-hidden="true"
        className="pointer-events-none absolute left-3 z-10 text-kumo-subtle"
      />
      <Input
        aria-label={placeholder}
        placeholder={placeholder}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        className="w-full pl-9 pr-8"
      />
      {value && (
        <button
          type="button"
          onClick={() => onChange("")}
          aria-label={t("common.clear")}
          className="absolute right-2 z-10 inline-flex size-6 items-center justify-center rounded text-kumo-subtle transition-colors hover:bg-kumo-tint hover:text-kumo-default"
        >
          <XIcon size={13} />
        </button>
      )}
    </div>
  );
}

/** Inline copy-to-clipboard monospace chip with instant checkmark feedback. */
export function CopyChip({
  value,
  label,
  className,
}: {
  value: string;
  label?: string;
  className?: string;
}) {
  const { t } = useTranslation();
  const [copied, setCopied] = useState(false);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(value);
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    } catch {
      // Clipboard unavailable in insecure context.
    }
  };
  return (
    <button
      type="button"
      onClick={copy}
      title={t("common.copy")}
      className={cn(
        "group inline-flex max-w-full items-center gap-1.5 rounded-md border border-kumo-hairline bg-kumo-canvas px-2 py-0.5 font-mono text-xs text-kumo-subtle transition-colors hover:border-kumo-brand/50 hover:text-kumo-default",
        className,
      )}
    >
      <span className="truncate">{label ?? value}</span>
      {copied ? (
        <CheckIcon size={12} weight="bold" className="shrink-0 text-kumo-brand" />
      ) : (
        <CopyIcon size={12} className="shrink-0 opacity-60 transition-opacity group-hover:opacity-100" />
      )}
    </button>
  );
}

/** A titled Cloudflare-style surface card with optional count pill, actions and integrated toolbar. */
export function Section(props: {
  title: ReactNode;
  description?: ReactNode;
  count?: number;
  actions?: ReactNode;
  toolbar?: ReactNode;
  children: ReactNode;
  flush?: boolean;
  className?: string;
}) {
  return (
    <LayerCard className={props.className}>
      <LayerCard.Secondary className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex min-w-0 flex-col gap-0.5">
          <div className="flex flex-wrap items-center gap-2">
            <span className="font-medium text-kumo-default">{props.title}</span>
            {props.count !== undefined && (
              <Badge variant="neutral" className="tabular-nums">
                {props.count}
              </Badge>
            )}
          </div>
          {props.description && (
            <Text variant="secondary" size="sm">
              {props.description}
            </Text>
          )}
        </div>
        {props.actions && <div className="flex flex-wrap items-center gap-2">{props.actions}</div>}
      </LayerCard.Secondary>
      {props.toolbar && (
        <div className="flex flex-wrap items-center justify-between gap-2 border-b border-kumo-hairline bg-kumo-base px-4 py-2.5">
          {props.toolbar}
        </div>
      )}
      <LayerCard.Primary className={cn(props.flush && "overflow-x-auto p-0")}>{props.children}</LayerCard.Primary>
    </LayerCard>
  );
}

/** Compact Cloudflare KPI tile used on Overview, Access, and Analytics dashboards. */
export function KpiCard({
  label,
  value,
  hint,
  icon,
  active,
  onClick,
}: {
  label: ReactNode;
  value: ReactNode;
  hint?: ReactNode;
  icon?: ReactNode;
  active?: boolean;
  onClick?: () => void;
}) {
  const inner = (
    <div
      className={cn(
        "flex h-full flex-col justify-between gap-2 rounded-lg border bg-kumo-base p-4 text-left transition-all",
        active
          ? "border-kumo-brand ring-1 ring-kumo-brand/25"
          : "border-kumo-line",
        onClick && "cursor-pointer hover:border-kumo-brand/60 hover:bg-kumo-elevated",
      )}
    >
      <div className="flex items-center justify-between gap-2">
        <span className="truncate text-xs font-medium text-kumo-subtle">{label}</span>
        {icon && <span className="shrink-0 text-kumo-subtle">{icon}</span>}
      </div>
      <div className="flex flex-col gap-0.5">
        <span className="text-2xl font-semibold tracking-tight tabular-nums text-kumo-default">{value}</span>
        {hint && <span className="truncate text-xs text-kumo-subtle tabular-nums">{hint}</span>}
      </div>
    </div>
  );
  if (onClick) {
    return (
      <button type="button" onClick={onClick} className="block w-full text-left">
        {inner}
      </button>
    );
  }
  return inner;
}

export function Loading({ className }: { className?: string }) {
  const { t } = useTranslation();
  return (
    <div className={cn("flex items-center justify-center gap-2 p-8 text-kumo-subtle", className)} role="status">
      <Loader size="sm" />
      <span>{t("common.loading")}</span>
    </div>
  );
}

export function ErrorBanner({ error, onRetry }: { error: unknown; onRetry?: () => void }) {
  const { t } = useTranslation();
  const { title, detail } = describeError(error, t);
  return (
    <Banner
      variant="error"
      icon={<WarningCircleIcon weight="fill" />}
      title={title}
      description={detail}
      action={
        onRetry && (
          <Button size="sm" variant="secondary" onClick={onRetry}>
            {t("common.retry")}
          </Button>
        )
      }
    />
  );
}

/** Loading, error, empty or the data. */
export function Async<T>(props: {
  query: UseQueryResult<T>;
  empty?: (data: T) => boolean;
  emptyState?: ReactNode;
  children: (data: T) => ReactNode;
}) {
  const q = props.query;
  if (q.isPending) return <Loading />;
  if (q.isError) return <ErrorBanner error={q.error} onRetry={() => q.refetch()} />;
  if (props.empty?.(q.data)) return <>{props.emptyState}</>;
  return <>{props.children(q.data)}</>;
}

export function EmptyState(props: { icon?: ReactNode; title: string; description?: string; action?: ReactNode }) {
  return (
    <Empty size="sm" icon={props.icon} title={props.title} description={props.description} contents={props.action} />
  );
}

/** A time: relative, with the exact time on hover. */
export function Time({ value, absolute }: { value?: string | number | null; absolute?: boolean }) {
  const f = useFormat();
  if (value === undefined || value === null || value === "") return <span className="text-kumo-subtle">—</span>;
  const d = new Date(value);
  if (Number.isNaN(d.getTime())) return <span>{String(value)}</span>;
  return (
    <time dateTime={d.toISOString()} title={`${f.date(d)} (${f.utc(d)})`}>
      {absolute ? f.date(d) : f.relative(d)}
    </time>
  );
}

export function Mono({ children, className }: { children: ReactNode; className?: string }) {
  return <span className={cn("font-mono text-sm break-all", className)}>{children}</span>;
}

/** Label/value pairs. */
export function Facts({ items }: { items: [ReactNode, ReactNode][] }) {
  return (
    <dl className="grid grid-cols-1 gap-x-8 gap-y-3 sm:grid-cols-[minmax(140px,max-content)_1fr]">
      {items.map(([label, value], i) => (
        <div key={i} className="contents">
          <dt className="text-sm text-kumo-subtle">{label}</dt>
          <dd className="min-w-0 break-words text-sm">{value}</dd>
        </div>
      ))}
    </dl>
  );
}
