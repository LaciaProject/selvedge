// Selvedge's built-in `env.AI` / `env.AI.gateway(id)` binding (RFC 0014).
// Runs as a lightweight system worker inside official workerd (zero C++ fork)
// and forwards requests over the account's binding socket (`x-selvedge-ai: 1`)
// directly to selvedge-gateway's internal listener.
import { RpcTarget, WorkerEntrypoint } from "cloudflare:workers";

function buildAigHeaders(opts) {
  const h = new Headers({ "content-type": "application/json" });
  const gw = opts?.gateway ?? opts;
  if (!gw || typeof gw !== "object") return h;
  if (gw.skipCache) h.set("cf-aig-skip-cache", "true");
  if (gw.cacheTtl != null) h.set("cf-aig-cache-ttl", String(gw.cacheTtl));
  if (gw.cacheKey) h.set("cf-aig-cache-key", String(gw.cacheKey));
  if (gw.collectLog != null) h.set("cf-aig-collect-log", String(Boolean(gw.collectLog)));
  if (gw.metadata && typeof gw.metadata === "object") {
    h.set("cf-aig-metadata", JSON.stringify(gw.metadata));
  }
  if (gw.noWholesale) h.set("cf-aig-no-wholesale", "true");
  return h;
}

class AiGatewayHandle extends RpcTarget {
  #sink;
  #gatewayId;

  constructor(sink, gatewayId) {
    super();
    this.#sink = sink;
    this.#gatewayId = gatewayId;
  }

  async getUrl(provider) {
    const q = provider ? `?provider=${encodeURIComponent(provider)}` : "";
    const resp = await this.#sink.fetch(
      `http://ai/_internal/url/${encodeURIComponent(this.#gatewayId)}${q}`,
      { method: "GET" },
    );
    if (!resp.ok) {
      throw new Error(`AI Gateway getUrl failed (${resp.status}): ${await resp.text()}`);
    }
    const data = await resp.json();
    return data.url;
  }

  async run(requests, options) {
    const body = Array.isArray(requests) ? requests : [requests];
    const headers = buildAigHeaders(options);
    return this.#sink.fetch(
      `http://ai/_internal/gw/${encodeURIComponent(this.#gatewayId)}`,
      { method: "POST", headers, body: JSON.stringify(body) },
    );
  }

  async getLog(logId) {
    const resp = await this.#sink.fetch(
      `http://ai/_internal/logs/${encodeURIComponent(this.#gatewayId)}/${encodeURIComponent(logId)}`,
      { method: "GET" },
    );
    if (!resp.ok) {
      throw new Error(`AI Gateway getLog failed (${resp.status}): ${await resp.text()}`);
    }
    return resp.json();
  }

  async patchLog(logId, patch) {
    const resp = await this.#sink.fetch(
      `http://ai/_internal/logs/${encodeURIComponent(this.#gatewayId)}/${encodeURIComponent(logId)}`,
      {
        method: "PATCH",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(patch ?? {}),
      },
    );
    if (!resp.ok) {
      throw new Error(`AI Gateway patchLog failed (${resp.status}): ${await resp.text()}`);
    }
    return resp.json();
  }
}

// Module-level last log ID within this Worker's isolated process: `workerd`
// instantiates a fresh `WorkerEntrypoint` per RPC call, so instance fields do
// not persist between `await env.AI.run(...)` and `await env.AI.aiGatewayLogId`.
let lastLogId = null;

export default class AiBinding extends WorkerEntrypoint {
  get aiGatewayLogId() {
    return lastLogId;
  }

  gateway(gatewayId) {
    if (!gatewayId || typeof gatewayId !== "string") {
      throw new Error("gateway(id) requires a non-empty gateway id");
    }
    return new AiGatewayHandle(this.env.SINK, gatewayId);
  }

  async run(model, input, options) {
    const gatewayId = options?.gateway?.id ?? "default";
    const headers = buildAigHeaders(options);
    const payload =
      input && typeof input === "object"
        ? { ...input, model }
        : { model, messages: [{ role: "user", content: String(input ?? "") }] };
    const endpoint =
      Array.isArray(payload.input) || typeof payload.input === "string"
        ? "compat/embeddings"
        : "compat/chat/completions";
    const resp = await this.env.SINK.fetch(
      `http://ai/_internal/gw/${encodeURIComponent(gatewayId)}/${endpoint}`,
      { method: "POST", headers, body: JSON.stringify(payload) },
    );
    const logId = resp.headers.get("cf-aig-log-id");
    if (logId) lastLogId = logId;
    if (!resp.ok) {
      throw new Error(`AI run failed (${resp.status}): ${await resp.text()}`);
    }
    if (payload.stream) {
      return resp.body;
    }
    return resp.json();
  }
}
