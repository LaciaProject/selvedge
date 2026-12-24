import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { Input } from "@cloudflare/kumo/components/input";
import { ArrowsClockwiseIcon, PlusIcon, XIcon } from "@phosphor-icons/react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

export const API_PROTOCOLS = [
  { id: "openai-chat", label: "OpenAI Chat Completions", short: "OpenAI Chat" },
  { id: "openai-responses", label: "OpenAI Responses", short: "OpenAI Responses" },
  { id: "anthropic-messages", label: "Anthropic Messages", short: "Anthropic" },
  { id: "gemini", label: "Google Gemini", short: "Gemini" },
] as const;

export type AiApiProtocol = (typeof API_PROTOCOLS)[number]["id"];

export function defaultProtocolForProvider(provider: string): AiApiProtocol {
  if (provider === "anthropic") return "anthropic-messages";
  if (provider === "google-ai-studio") return "gemini";
  return "openai-chat";
}

export function protocolShortLabel(proto?: string | null): string {
  const found = API_PROTOCOLS.find((p) => p.id === proto);
  return found ? found.short : "OpenAI Chat";
}

export function AiModelListEditor({
  models,
  onChange,
  onDiscover,
  discovering,
  canDiscover,
}: {
  models: string[];
  onChange: (next: string[]) => void;
  onDiscover: () => Promise<void>;
  discovering: boolean;
  canDiscover: boolean;
}) {
  const { t } = useTranslation();
  const [adding, setAdding] = useState(false);
  const [draft, setDraft] = useState("");

  const addDraft = () => {
    const val = draft.trim();
    if (!val) return;
    if (!models.includes(val)) {
      onChange([...models, val]);
    }
    setDraft("");
    setAdding(false);
  };

  return (
    <div className="flex flex-col gap-2.5 border-t border-kumo-hairline pt-3">
      <div className="flex items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <span className="text-sm font-medium text-kumo-default">{t("ai.modelsSection")}</span>
          {models.length > 0 && (
            <Badge variant="neutral" className="tabular-nums">
              {models.length}
            </Badge>
          )}
        </div>
        <Button
          type="button"
          size="sm"
          variant="secondary"
          icon={ArrowsClockwiseIcon}
          loading={discovering}
          disabled={!canDiscover || discovering}
          onClick={() => void onDiscover()}
        >
          {t("ai.fetchModels")}
        </Button>
      </div>

      {models.length > 0 && (
        <div className="flex max-h-36 flex-wrap gap-1.5 overflow-y-auto rounded-lg border border-kumo-hairline bg-kumo-canvas p-2.5">
          {models.map((m) => (
            <span
              key={m}
              className="inline-flex items-center gap-1 rounded-md border border-kumo-line bg-kumo-base px-2 py-0.5 font-mono text-xs text-kumo-default"
            >
              <span>{m}</span>
              <button
                type="button"
                aria-label={t("common.remove")}
                onClick={() => onChange(models.filter((x) => x !== m))}
                className="text-kumo-subtle transition-colors hover:text-kumo-danger"
              >
                <XIcon size={12} />
              </button>
            </span>
          ))}
        </div>
      )}

      {adding ? (
        <div className="flex items-center gap-2">
          <Input
            aria-label={t("ai.modelIdPlaceholder")}
            placeholder={t("ai.modelIdPlaceholder")}
            value={draft}
            onChange={(e) => setDraft(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                addDraft();
              } else if (e.key === "Escape") {
                setAdding(false);
                setDraft("");
              }
            }}
            className="flex-1"
            autoFocus
          />
          <Button type="button" size="sm" disabled={!draft.trim()} onClick={addDraft}>
            {t("common.add")}
          </Button>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            onClick={() => {
              setAdding(false);
              setDraft("");
            }}
          >
            {t("common.cancel")}
          </Button>
        </div>
      ) : (
        <div className="flex items-center justify-between gap-2">
          <Button type="button" size="sm" variant="secondary" icon={PlusIcon} onClick={() => setAdding(true)}>
            {t("ai.addModel")}
          </Button>
          {models.length > 1 && (
            <button
              type="button"
              onClick={() => onChange([])}
              className="text-xs text-kumo-subtle hover:text-kumo-danger"
            >
              {t("common.clear")}
            </button>
          )}
        </div>
      )}
    </div>
  );
}
