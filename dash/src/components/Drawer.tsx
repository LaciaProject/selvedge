import { Button } from "@cloudflare/kumo/components/button";
import { cn } from "@cloudflare/kumo/utils";
import { XIcon } from "@phosphor-icons/react";
import { type ReactNode, useEffect } from "react";
import { useTranslation } from "react-i18next";

export type DrawerSize = "md" | "lg" | "xl";

const SIZE_CLASSES: Record<DrawerSize, string> = {
  md: "max-w-lg",
  lg: "max-w-2xl",
  xl: "max-w-4xl",
};

/**
 * Right-hand slide-over panel for inspecting and editing rich resources
 * (KV values, R2 objects, D1 rows, etc.) without losing table context.
 */
export function Drawer(props: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: ReactNode;
  description?: ReactNode;
  actions?: ReactNode;
  footer?: ReactNode;
  size?: DrawerSize;
  busy?: boolean;
  children: ReactNode;
}) {
  const { t } = useTranslation();
  const { open, busy, onOpenChange } = props;

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !busy) {
        onOpenChange(false);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, busy, onOpenChange]);

  if (!open) return null;

  return (
    <div className="fixed inset-0 z-50 flex justify-end" role="dialog" aria-modal="true">
      <div
        className="fixed inset-0 bg-black/40 backdrop-blur-[1px]"
        onClick={() => {
          if (!props.busy) props.onOpenChange(false);
        }}
        aria-hidden="true"
      />
      <div
        className={cn(
          "relative z-10 flex h-full w-full flex-col border-l border-kumo-line bg-kumo-base shadow-2xl",
          SIZE_CLASSES[props.size ?? "lg"],
        )}
      >
        <div className="flex items-start justify-between gap-3 border-b border-kumo-line px-6 py-4">
          <div className="flex min-w-0 flex-col gap-1">
            <h2 className="truncate text-lg font-semibold text-kumo-default">{props.title}</h2>
            {props.description && <div className="truncate text-sm text-kumo-subtle">{props.description}</div>}
          </div>
          <div className="flex shrink-0 items-center gap-2">
            {props.actions}
            <Button
              type="button"
              variant="ghost"
              shape="square"
              size="sm"
              aria-label={t("common.close")}
              disabled={props.busy}
              onClick={() => props.onOpenChange(false)}
            >
              <XIcon size={18} />
            </Button>
          </div>
        </div>
        <div className="flex-1 overflow-y-auto px-6 py-5">{props.children}</div>
        {props.footer && (
          <div className="flex flex-wrap items-center justify-between gap-3 border-t border-kumo-line bg-kumo-canvas/60 px-6 py-3.5">
            {props.footer}
          </div>
        )}
      </div>
    </div>
  );
}
