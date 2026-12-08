import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { type ReactNode, useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";

/** Accessible table checkbox with indeterminate support for bulk actions. */
export function RowCheck(props: {
  checked: boolean;
  indeterminate?: boolean;
  onChange: (checked: boolean) => void;
  label: string;
}) {
  const ref = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (ref.current) ref.current.indeterminate = Boolean(props.indeterminate && !props.checked);
  }, [props.indeterminate, props.checked]);

  return (
    <input
      ref={ref}
      type="checkbox"
      aria-label={props.label}
      checked={props.checked}
      onChange={(e) => props.onChange(e.target.checked)}
      className="size-4 cursor-pointer rounded border border-kumo-line accent-kumo-brand"
    />
  );
}

/** Contextual bulk action bar rendered above tables when 1+ rows are selected. */
export function BulkBar(props: { count: number; onClear: () => void; children: ReactNode }) {
  const { t } = useTranslation();
  if (props.count === 0) return null;
  return (
    <div className="flex flex-wrap items-center justify-between gap-3 border-b border-kumo-brand/30 bg-kumo-brand/5 px-4 py-2">
      <div className="flex items-center gap-2">
        <Badge variant="info" className="tabular-nums">
          {t("bulk.selected", { count: props.count })}
        </Badge>
        <Button type="button" size="sm" variant="ghost" onClick={props.onClear}>
          {t("bulk.clear")}
        </Button>
      </div>
      <div className="flex flex-wrap items-center gap-2">{props.children}</div>
    </div>
  );
}
