import { Badge } from "@cloudflare/kumo/components/badge";
import { Button } from "@cloudflare/kumo/components/button";
import { Input, InputArea } from "@cloudflare/kumo/components/input";
import { Select } from "@cloudflare/kumo/components/select";
import { Switch } from "@cloudflare/kumo/components/switch";
import { PlusIcon, TrashIcon } from "@phosphor-icons/react";
import { useState } from "react";
import { useTranslation } from "react-i18next";

import { FormDialog } from "../../components/dialogs";
import { useAccountApi, useAccountQuery, useChange } from "../../lib/hooks";
import type { Queue, R2CorsRule, R2LifecycleRule } from "../../lib/types";

const HTTP_METHODS = ["GET", "PUT", "POST", "DELETE", "HEAD"] as const;
const NOTIFICATION_ACTIONS = [
  "PutObject",
  "CopyObject",
  "CompleteMultipartUpload",
  "DeleteObject",
  "LifecycleDeletion",
] as const;

const BROWSER_UPLOAD_CORS_PRESET: R2CorsRule[] = [
  {
    id: "browser-upload",
    allowed: {
      origins: ["https://app.example.com"],
      methods: ["GET", "PUT", "POST", "HEAD"],
      headers: ["content-type", "x-amz-*"],
    },
    exposeHeaders: ["ETag"],
    maxAgeSeconds: 3600,
  },
];

function splitList(raw: string): string[] {
  return raw
    .split(/[\n,]/)
    .map((s) => s.trim())
    .filter(Boolean);
}

/** Dual-mode (Visual Form + JSON) editor for R2 bucket CORS rules. */
export function CorsEditor({
  bucket,
  rules,
  onClose,
}: {
  bucket: string;
  rules: R2CorsRule[];
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [mode, setMode] = useState<"form" | "json">("form");
  const [formRules, setFormRules] = useState<R2CorsRule[]>(() =>
    rules.length > 0
      ? rules.map((r) => ({
          id: r.id ?? "",
          allowed: {
            origins: [...(r.allowed?.origins ?? [])],
            methods: [...(r.allowed?.methods ?? [])],
            headers: r.allowed?.headers ? [...r.allowed.headers] : [],
          },
          exposeHeaders: r.exposeHeaders ? [...r.exposeHeaders] : [],
          maxAgeSeconds: r.maxAgeSeconds,
        }))
      : [],
  );
  const [jsonText, setJsonText] = useState(() => JSON.stringify(rules, null, 2));

  const switchMode = (next: "form" | "json") => {
    if (next === mode) return;
    if (next === "json") {
      setJsonText(JSON.stringify(cleanCorsRules(formRules), null, 2));
      setMode("json");
    } else {
      try {
        const parsed = JSON.parse(jsonText);
        if (Array.isArray(parsed)) {
          setFormRules(parsed as R2CorsRule[]);
          setMode("form");
        }
      } catch {
        // Keep in JSON mode if invalid.
      }
    }
  };

  let parsedJson: unknown;
  try {
    parsedJson = JSON.parse(jsonText);
  } catch {
    parsedJson = undefined;
  }

  const cleanedForm = cleanCorsRules(formRules);
  const formValid = cleanedForm.every((r) => r.allowed.origins.length > 0 && r.allowed.methods.length > 0);
  const canSave = mode === "json" ? Array.isArray(parsedJson) : formValid;
  const payloadRules = mode === "json" ? parsedJson : cleanedForm;

  const put = useChange(
    () => call(`/r2/buckets/${encodeURIComponent(bucket)}/cors`, { method: "PUT", json: { rules: payloadRules } }),
    {
      done: t("r2.corsSaved"),
      invalidate: [["r2-cors", bucket]],
      silentError: true,
    },
  );

  const updateRule = (idx: number, patch: Partial<R2CorsRule>) => {
    setFormRules((prev) => prev.map((r, i) => (i === idx ? { ...r, ...patch } : r)));
  };

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={t("r2.cors")}
      description={t("r2.corsEditHelp")}
      size="xl"
      submitLabel={t("common.save")}
      disabled={!canSave}
      onSubmit={async () => {
        await put.mutateAsync();
      }}
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="inline-flex items-center rounded-md border border-kumo-line bg-kumo-canvas p-0.5">
          {(["form", "json"] as const).map((m) => (
            <button
              key={m}
              type="button"
              onClick={() => switchMode(m)}
              className={
                mode === m
                  ? "rounded bg-kumo-base px-2.5 py-1 text-xs font-medium text-kumo-default shadow-xs"
                  : "rounded px-2.5 py-1 text-xs text-kumo-subtle hover:text-kumo-default"
              }
            >
              {t(`common.editorMode.${m}`)}
            </button>
          ))}
        </div>
        <div className="flex items-center gap-2">
          <Button
            size="sm"
            variant="secondary"
            type="button"
            onClick={() => {
              if (mode === "json") setJsonText(JSON.stringify(BROWSER_UPLOAD_CORS_PRESET, null, 2));
              else setFormRules(BROWSER_UPLOAD_CORS_PRESET);
            }}
          >
            {t("r2.corsInsertPreset")}
          </Button>
          {mode === "form" && (
            <Button
              size="sm"
              variant="secondary"
              type="button"
              icon={PlusIcon}
              onClick={() =>
                setFormRules((prev) => [
                  ...prev,
                  {
                    id: `rule-${prev.length + 1}`,
                    allowed: { origins: ["https://example.com"], methods: ["GET", "HEAD"], headers: [] },
                    exposeHeaders: [],
                    maxAgeSeconds: 3600,
                  },
                ])
              }
            >
              {t("r2.addRule")}
            </Button>
          )}
        </div>
      </div>

      {mode === "json" ? (
        <InputArea
          aria-label={t("r2.cors")}
          value={jsonText}
          onValueChange={setJsonText}
          rows={14}
          spellCheck={false}
          className="font-mono text-xs"
          error={Array.isArray(parsedJson) ? undefined : t("r2.rulesInvalid")}
        />
      ) : formRules.length === 0 ? (
        <p className="rounded-lg border border-dashed border-kumo-line p-6 text-center text-sm text-kumo-subtle">
          {t("r2.noCors")}
        </p>
      ) : (
        <div className="flex max-h-[55vh] flex-col gap-3 overflow-y-auto pr-1">
          {formRules.map((rule, idx) => (
            <div key={idx} className="flex flex-col gap-3 rounded-lg border border-kumo-line bg-kumo-canvas/40 p-4">
              <div className="flex items-center justify-between gap-2">
                <Badge variant="neutral">#{idx + 1}</Badge>
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  shape="square"
                  aria-label={t("common.remove")}
                  onClick={() => setFormRules((prev) => prev.filter((_, i) => i !== idx))}
                >
                  <TrashIcon size={15} />
                </Button>
              </div>
              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                <Input
                  label={t("r2.ruleId")}
                  value={rule.id ?? ""}
                  onChange={(e) => updateRule(idx, { id: e.target.value })}
                  placeholder="browser-upload"
                />
                <Input
                  label={t("r2.corsMaxAgeLabel")}
                  type="number"
                  min={0}
                  value={rule.maxAgeSeconds ?? ""}
                  onChange={(e) =>
                    updateRule(idx, {
                      maxAgeSeconds: e.target.value === "" ? undefined : Math.max(0, Number(e.target.value)),
                    })
                  }
                  placeholder="3600"
                />
              </div>
              <InputArea
                label={t("r2.corsOriginsLabel")}
                description={t("r2.corsListHelp")}
                value={(rule.allowed?.origins ?? []).join("\n")}
                onValueChange={(v) =>
                  updateRule(idx, { allowed: { ...rule.allowed, origins: splitList(v) } })
                }
                rows={2}
                className="font-mono text-xs"
              />
              <div className="flex flex-col gap-1.5">
                <span className="text-sm font-medium">{t("r2.corsMethodsLabel")}</span>
                <div className="flex flex-wrap gap-1.5">
                  {HTTP_METHODS.map((m) => {
                    const active = (rule.allowed?.methods ?? []).includes(m);
                    return (
                      <Button
                        key={m}
                        type="button"
                        size="sm"
                        variant={active ? "primary" : "secondary"}
                        onClick={() => {
                          const cur = rule.allowed?.methods ?? [];
                          const next = active ? cur.filter((x) => x !== m) : [...cur, m];
                          updateRule(idx, { allowed: { ...rule.allowed, methods: next } });
                        }}
                      >
                        {m}
                      </Button>
                    );
                  })}
                </div>
              </div>
              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                <Input
                  label={t("r2.corsHeadersLabel")}
                  value={(rule.allowed?.headers ?? []).join(", ")}
                  onChange={(e) =>
                    updateRule(idx, { allowed: { ...rule.allowed, headers: splitList(e.target.value) } })
                  }
                  placeholder="content-type, x-amz-*"
                />
                <Input
                  label={t("r2.corsExposeLabel")}
                  value={(rule.exposeHeaders ?? []).join(", ")}
                  onChange={(e) => updateRule(idx, { exposeHeaders: splitList(e.target.value) })}
                  placeholder="ETag"
                />
              </div>
            </div>
          ))}
        </div>
      )}
    </FormDialog>
  );
}

function cleanCorsRules(rules: R2CorsRule[]): R2CorsRule[] {
  return rules.map((r) => ({
    ...(r.id?.trim() ? { id: r.id.trim() } : {}),
    allowed: {
      origins: r.allowed?.origins ?? [],
      methods: r.allowed?.methods ?? [],
      ...(r.allowed?.headers && r.allowed.headers.length > 0 ? { headers: r.allowed.headers } : {}),
    },
    ...(r.exposeHeaders && r.exposeHeaders.length > 0 ? { exposeHeaders: r.exposeHeaders } : {}),
    ...(r.maxAgeSeconds !== undefined ? { maxAgeSeconds: r.maxAgeSeconds } : {}),
  }));
}

type LifecycleDraft = {
  id: string;
  enabled: boolean;
  prefix: string;
  deleteAfterDays: string;
  abortMultipartDays: string;
};

function toLifecycleDrafts(rules: unknown[]): LifecycleDraft[] {
  return rules
    .filter((r): r is R2LifecycleRule => Boolean(r && typeof r === "object"))
    .map((r, i) => ({
      id: r.id || `rule-${i + 1}`,
      enabled: r.enabled !== false,
      prefix: r.conditions?.prefix ?? "",
      deleteAfterDays:
        r.deleteObjectsTransition?.condition?.type === "Age" && r.deleteObjectsTransition.condition.maxAge
          ? String(Math.max(1, Math.round(r.deleteObjectsTransition.condition.maxAge / 86400)))
          : "",
      abortMultipartDays: r.abortMultipartUploadsTransition?.condition?.maxAge
        ? String(Math.max(1, Math.round(r.abortMultipartUploadsTransition.condition.maxAge / 86400)))
        : "",
    }));
}

function fromLifecycleDrafts(drafts: LifecycleDraft[]): R2LifecycleRule[] {
  return drafts.map((d) => {
    const rule: R2LifecycleRule = {
      id: d.id.trim(),
      enabled: d.enabled,
      conditions: d.prefix.trim() ? { prefix: d.prefix.trim() } : {},
    };
    const delDays = Number(d.deleteAfterDays);
    if (d.deleteAfterDays.trim() && Number.isFinite(delDays) && delDays > 0) {
      rule.deleteObjectsTransition = { condition: { type: "Age", maxAge: Math.round(delDays * 86400) } };
    }
    const abortDays = Number(d.abortMultipartDays);
    if (d.abortMultipartDays.trim() && Number.isFinite(abortDays) && abortDays > 0) {
      rule.abortMultipartUploadsTransition = { condition: { type: "Age", maxAge: Math.round(abortDays * 86400) } };
    }
    return rule;
  });
}

/** Dual-mode (Visual Form + JSON) editor for R2 lifecycle rules. */
export function LifecycleEditor({
  bucket,
  rules,
  onClose,
}: {
  bucket: string;
  rules: unknown[];
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const [mode, setMode] = useState<"form" | "json">("form");
  const [drafts, setDrafts] = useState<LifecycleDraft[]>(() => toLifecycleDrafts(rules));
  const [jsonText, setJsonText] = useState(() => JSON.stringify(rules, null, 2));

  const switchMode = (next: "form" | "json") => {
    if (next === mode) return;
    if (next === "json") {
      setJsonText(JSON.stringify(fromLifecycleDrafts(drafts), null, 2));
      setMode("json");
    } else {
      try {
        const parsed = JSON.parse(jsonText);
        if (Array.isArray(parsed)) {
          setDrafts(toLifecycleDrafts(parsed));
          setMode("form");
        }
      } catch {
        // Keep JSON mode when invalid.
      }
    }
  };

  let parsedJson: unknown;
  try {
    parsedJson = JSON.parse(jsonText);
  } catch {
    parsedJson = undefined;
  }

  const formValid = drafts.every(
    (d) =>
      d.id.trim().length > 0 &&
      (Number(d.deleteAfterDays) > 0 || Number(d.abortMultipartDays) > 0),
  );
  const canSave = mode === "json" ? Array.isArray(parsedJson) : formValid;
  const payload = mode === "json" ? parsedJson : fromLifecycleDrafts(drafts);

  const put = useChange(
    () => call(`/r2/buckets/${encodeURIComponent(bucket)}/lifecycle`, { method: "PUT", json: { rules: payload } }),
    {
      done: t("r2.rulesSaved"),
      invalidate: [["r2-lifecycle", bucket]],
      silentError: true,
    },
  );

  const updateDraft = (idx: number, patch: Partial<LifecycleDraft>) => {
    setDrafts((prev) => prev.map((d, i) => (i === idx ? { ...d, ...patch } : d)));
  };

  return (
    <FormDialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={t("r2.lifecycle")}
      description={t("r2.lifecycleEditHelp")}
      size="xl"
      submitLabel={t("common.save")}
      disabled={!canSave}
      onSubmit={async () => {
        await put.mutateAsync();
      }}
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="inline-flex items-center rounded-md border border-kumo-line bg-kumo-canvas p-0.5">
          {(["form", "json"] as const).map((m) => (
            <button
              key={m}
              type="button"
              onClick={() => switchMode(m)}
              className={
                mode === m
                  ? "rounded bg-kumo-base px-2.5 py-1 text-xs font-medium text-kumo-default shadow-xs"
                  : "rounded px-2.5 py-1 text-xs text-kumo-subtle hover:text-kumo-default"
              }
            >
              {t(`common.editorMode.${m}`)}
            </button>
          ))}
        </div>
        {mode === "form" && (
          <Button
            type="button"
            size="sm"
            variant="secondary"
            icon={PlusIcon}
            onClick={() =>
              setDrafts((prev) => [
                ...prev,
                {
                  id: `expire-${prev.length + 1}`,
                  enabled: true,
                  prefix: "",
                  deleteAfterDays: "30",
                  abortMultipartDays: "7",
                },
              ])
            }
          >
            {t("r2.addRule")}
          </Button>
        )}
      </div>

      {mode === "json" ? (
        <InputArea
          aria-label={t("r2.lifecycle")}
          value={jsonText}
          onValueChange={setJsonText}
          rows={14}
          spellCheck={false}
          className="font-mono text-xs"
          error={Array.isArray(parsedJson) ? undefined : t("r2.rulesInvalid")}
        />
      ) : drafts.length === 0 ? (
        <p className="rounded-lg border border-dashed border-kumo-line p-6 text-center text-sm text-kumo-subtle">
          {t("r2.noRules")}
        </p>
      ) : (
        <div className="flex max-h-[55vh] flex-col gap-3 overflow-y-auto pr-1">
          {drafts.map((d, idx) => (
            <div key={idx} className="flex flex-col gap-3 rounded-lg border border-kumo-line bg-kumo-canvas/40 p-4">
              <div className="flex items-center justify-between gap-2">
                <Switch
                  label={t("r2.ruleEnabled")}
                  checked={d.enabled}
                  onClick={() => updateDraft(idx, { enabled: !d.enabled })}
                />
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  shape="square"
                  aria-label={t("common.remove")}
                  onClick={() => setDrafts((prev) => prev.filter((_, i) => i !== idx))}
                >
                  <TrashIcon size={15} />
                </Button>
              </div>
              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                <Input
                  label={t("r2.ruleId")}
                  value={d.id}
                  onChange={(e) => updateDraft(idx, { id: e.target.value })}
                />
                <Input
                  label={t("r2.prefixFilter")}
                  value={d.prefix}
                  onChange={(e) => updateDraft(idx, { prefix: e.target.value })}
                  placeholder="logs/"
                />
                <Input
                  label={t("r2.deleteAfterDays")}
                  type="number"
                  min={1}
                  value={d.deleteAfterDays}
                  onChange={(e) => updateDraft(idx, { deleteAfterDays: e.target.value })}
                  placeholder="30"
                />
                <Input
                  label={t("r2.abortMultipartDays")}
                  type="number"
                  min={1}
                  value={d.abortMultipartDays}
                  onChange={(e) => updateDraft(idx, { abortMultipartDays: e.target.value })}
                  placeholder="7"
                />
              </div>
            </div>
          ))}
        </div>
      )}
    </FormDialog>
  );
}

/** Add an R2 Event Notification rule pointing at an account Queue. */
export function AddNotificationDialog({
  bucket,
  open,
  onOpenChange,
}: {
  bucket: string;
  open: boolean;
  onOpenChange: (o: boolean) => void;
}) {
  const { t } = useTranslation();
  const { call } = useAccountApi();
  const queues = useAccountQuery<Queue[]>(["queues"], "/queues", { enabled: open });

  const [queueId, setQueueId] = useState("");
  const [actions, setActions] = useState<string[]>(["PutObject"]);
  const [prefix, setPrefix] = useState("");
  const [suffix, setSuffix] = useState("");
  const [description, setDescription] = useState("");

  const chosenQueue = queueId || queues.data?.[0]?.queue_id || "";

  const add = useChange(
    () =>
      call(`/event_notifications/r2/${encodeURIComponent(bucket)}/configuration/queues/${encodeURIComponent(chosenQueue)}`, {
        method: "PUT",
        json: {
          rules: [
            {
              prefix: prefix.trim(),
              suffix: suffix.trim(),
              actions,
              description: description.trim() || undefined,
            },
          ],
        },
      }),
    {
      done: t("r2.notificationAdded"),
      invalidate: [["r2-notifications", bucket]],
      silentError: true,
    },
  );

  return (
    <FormDialog
      open={open}
      onOpenChange={(o) => {
        onOpenChange(o);
        if (!o) {
          setQueueId("");
          setActions(["PutObject"]);
          setPrefix("");
          setSuffix("");
          setDescription("");
        }
      }}
      title={t("r2.addNotification")}
      description={t("r2.addNotificationHelp")}
      submitLabel={t("common.add")}
      disabled={!chosenQueue || actions.length === 0}
      onSubmit={async () => {
        await add.mutateAsync();
      }}
    >
      {queues.data && queues.data.length === 0 ? (
        <p className="text-sm text-kumo-subtle">{t("r2.noQueuesForNotification")}</p>
      ) : (
        <Select
          label={t("r2.queue")}
          value={chosenQueue || null}
          onValueChange={(v) => v && setQueueId(String(v))}
          items={Object.fromEntries((queues.data ?? []).map((q) => [q.queue_id, q.queue_name]))}
          loading={queues.isPending}
        >
          {(queues.data ?? []).map((q) => (
            <Select.Option key={q.queue_id} value={q.queue_id}>
              {q.queue_name}
            </Select.Option>
          ))}
        </Select>
      )}
      <div className="flex flex-col gap-1.5">
        <span className="text-sm font-medium">{t("r2.events")}</span>
        <div className="flex flex-wrap gap-1.5">
          {NOTIFICATION_ACTIONS.map((act) => {
            const active = actions.includes(act);
            return (
              <Button
                key={act}
                type="button"
                size="sm"
                variant={active ? "primary" : "secondary"}
                onClick={() => setActions((prev) => (active ? prev.filter((x) => x !== act) : [...prev, act]))}
              >
                {act}
              </Button>
            );
          })}
        </div>
      </div>
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <Input label={t("r2.prefixFilter")} placeholder="uploads/" value={prefix} onChange={(e) => setPrefix(e.target.value)} />
        <Input label={t("r2.suffixFilter")} placeholder=".png" value={suffix} onChange={(e) => setSuffix(e.target.value)} />
      </div>
      <Input label={t("r2.ruleDescription")} value={description} onChange={(e) => setDescription(e.target.value)} />
    </FormDialog>
  );
}
