import { describe, expect, it } from "vitest";

import { buildWorkerUploadFormData, isEditableModuleType, validWorkerName, WORKER_TEMPLATES } from "./workerCode";

describe("workerCode helpers", () => {
  it("validates Worker script names", () => {
    expect(validWorkerName("my-worker")).toBe(true);
    expect(validWorkerName("a")).toBe(true);
    expect(validWorkerName("app-123")).toBe(true);
    expect(validWorkerName("")).toBe(false);
    expect(validWorkerName("-bad")).toBe(false);
    expect(validWorkerName("bad-")).toBe(false);
    expect(validWorkerName("BadName")).toBe(false);
    expect(validWorkerName("a".repeat(64))).toBe(false);
  });

  it("identifies editable module content types", () => {
    expect(isEditableModuleType("application/javascript+module")).toBe(true);
    expect(isEditableModuleType("application/json; charset=utf-8")).toBe(true);
    expect(isEditableModuleType("text/plain")).toBe(true);
    expect(isEditableModuleType("application/wasm")).toBe(false);
    expect(isEditableModuleType("application/octet-stream")).toBe(false);
  });

  it("builds a Cloudflare multipart upload preserving inherited bindings", async () => {
    const form = buildWorkerUploadFormData({
      mainModule: "index.js",
      modules: [
        {
          name: "index.js",
          contentType: "application/javascript+module",
          text: WORKER_TEMPLATES.hello,
          blob: new Blob([WORKER_TEMPLATES.hello], { type: "application/javascript+module" }),
        },
      ],
      compatibilityDate: "2026-11-29",
      compatibilityFlags: ["nodejs_compat"],
      inheritBindings: ["KV", "SECRET"],
      keepAssets: true,
    });
    const metaFile = form.get("metadata") as File;
    expect(metaFile).toBeTruthy();
    const meta = JSON.parse(await metaFile.text());
    expect(meta.main_module).toBe("index.js");
    expect(meta.compatibility_date).toBe("2026-11-29");
    expect(meta.compatibility_flags).toEqual(["nodejs_compat"]);
    expect(meta.bindings).toEqual([
      { type: "inherit", name: "KV" },
      { type: "inherit", name: "SECRET" },
    ]);
    expect(meta.keep_bindings).toEqual(["secret_text"]);
    expect(meta.keep_assets).toBe(true);
    const mod = form.get("index.js") as File;
    expect(await mod.text()).toContain("Hello from Selvedge!");
  });
});
