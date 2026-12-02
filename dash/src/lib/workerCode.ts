export type WorkerModule = {
  name: string;
  contentType: string;
  /** Present for editable text modules; omitted for binary modules (e.g. Wasm). */
  text?: string;
  blob: Blob;
};

export type WorkerTemplateId = "hello" | "json" | "proxy";

export const WORKER_TEMPLATES: Record<WorkerTemplateId, string> = {
  hello: `export default {
  async fetch(request, env, ctx) {
    return new Response("Hello from Selvedge!", {
      headers: { "content-type": "text/plain; charset=utf-8" },
    });
  },
};
`,
  json: `export default {
  async fetch(request, env, ctx) {
    const url = new URL(request.url);
    return Response.json({
      ok: true,
      method: request.method,
      path: url.pathname,
      now: new Date().toISOString(),
    });
  },
};
`,
  proxy: `export default {
  async fetch(request, env, ctx) {
    const url = new URL(request.url);
    if (url.pathname === "/health") {
      return new Response("ok");
    }
    return new Response(\`Received \${request.method} \${url.pathname}\`, {
      headers: { "content-type": "text/plain; charset=utf-8" },
    });
  },
};
`,
};

export function isEditableModuleType(contentType: string): boolean {
  const ct = contentType.split(";")[0].trim().toLowerCase();
  return (
    ct === "application/javascript+module" ||
    ct === "application/javascript" ||
    ct === "text/javascript" ||
    ct === "application/json" ||
    ct === "text/plain" ||
    ct === "text/x-python"
  );
}

export async function parseMultipartModules(
  res: Response,
): Promise<{ mainModule: string; modules: WorkerModule[] }> {
  const mainModule = res.headers.get("cf-entrypoint") ?? "";
  const form = await res.formData();
  const modules: WorkerModule[] = [];
  for (const [fieldName, value] of form.entries()) {
    if (typeof value === "string") {
      const blob = new Blob([value], { type: "application/javascript+module" });
      modules.push({ name: fieldName, contentType: "application/javascript+module", text: value, blob });
    } else {
      const name = value.name || fieldName;
      const contentType = value.type || "application/octet-stream";
      const text = isEditableModuleType(contentType) ? await value.text() : undefined;
      modules.push({ name, contentType, text, blob: value });
    }
  }
  return { mainModule: mainModule || modules[0]?.name || "index.js", modules };
}

export function todayCompatDate(): string {
  return new Date().toISOString().slice(0, 10);
}

export function buildWorkerUploadFormData(opts: {
  mainModule: string;
  modules: WorkerModule[];
  compatibilityDate: string;
  compatibilityFlags?: string[];
  inheritBindings?: string[];
  keepAssets?: boolean;
}): FormData {
  const form = new FormData();
  const metadata: Record<string, unknown> = {
    main_module: opts.mainModule,
    compatibility_date: opts.compatibilityDate,
    compatibility_flags: opts.compatibilityFlags ?? [],
    bindings: (opts.inheritBindings ?? []).map((name) => ({ type: "inherit", name })),
    keep_bindings: ["secret_text"],
    keep_assets: opts.keepAssets ?? true,
  };
  form.append("metadata", new Blob([JSON.stringify(metadata)], { type: "application/json" }), "metadata");
  for (const m of opts.modules) {
    const part = m.text !== undefined ? new Blob([m.text], { type: m.contentType }) : m.blob;
    form.append(m.name, part, m.name);
  }
  return form;
}

export function validWorkerName(name: string): boolean {
  return /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(name);
}
