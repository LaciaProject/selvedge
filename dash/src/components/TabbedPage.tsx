import { Tabs } from "@cloudflare/kumo/components/tabs";
import { useNavigate } from "@tanstack/react-router";
import type { ReactNode } from "react";

/** Cloudflare-style full-width underline tabs synced with URL `?tab=`. */
export function UrlTabs(props: {
  tabs: { value: string; label: string; render: () => ReactNode }[];
  current: string | undefined;
}) {
  const navigate = useNavigate();
  const value = props.tabs.some((t) => t.value === props.current) ? props.current! : props.tabs[0].value;
  const active = props.tabs.find((t) => t.value === value)!;
  return (
    <div className="flex flex-col gap-6">
      <div className="-mx-1 overflow-x-auto border-b border-kumo-line px-1">
        <Tabs
          variant="underline"
          value={value}
          tabs={props.tabs.map((t) => ({ value: t.value, label: t.label }))}
          onValueChange={(v) =>
            navigate({ to: ".", search: (s: Record<string, unknown>) => ({ ...s, tab: v }), replace: true })
          }
        />
      </div>
      {active.render()}
    </div>
  );
}
