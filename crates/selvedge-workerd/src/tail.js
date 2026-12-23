// Selvedge's tail worker: workerd hands it every script's trace events
// (`tails` on each worker, with the script's name and observability config in props).
//
// Two channels:
// 1. Live `wrangler tail` sessions (legacy/real-time): forwarded immediately.
// 2. Persisted / OTLP Workers Logs (RFC 0013): when `logsEnabled` is true,
//    applies deterministic head sampling (from W3C `traceparent` when present)
//    plus error-biased bypass (`alwaysSampleErrors`), and forwards sampled
//    events to the runner agent's bounded batch queue.
//
// When `logsEnabled` is false and nobody is live-tailing, the agent answers 204
// and this worker stays quiet for QUIET_MS so untailed scripts cost zero I/O.
const QUIET_MS = 2000;
const quietUntil = new Map();

function sampleRatioFromTraceparent(tp) {
  if (typeof tp !== "string") return Math.random();
  const parts = tp.split("-");
  if (parts.length < 4 || parts[1].length < 8) return Math.random();
  const head = parseInt(parts[1].slice(0, 8), 16);
  if (!Number.isFinite(head)) return Math.random();
  return head / 0xffffffff;
}

function eventHasError(e) {
  if (e.outcome && e.outcome !== "ok") return true;
  if (Array.isArray(e.exceptions) && e.exceptions.length > 0) return true;
  const status = e.event?.response?.status;
  if (typeof status === "number" && status >= 500) return true;
  return false;
}

export default {
  async tail(events, env, ctx) {
    const props = ctx.props ?? {};
    const script = props.script;
    if (!script) return;
    const logsEnabled = Boolean(props.logsEnabled);
    const sampleRate = typeof props.sampleRate === "number" ? props.sampleRate : 1.0;
    const alwaysSampleErrors = props.alwaysSampleErrors !== false;
    const now = Date.now();
    const quiet = (quietUntil.get(script) ?? 0) > now;

    if (!logsEnabled && quiet) return;

    const out = JSON.parse(JSON.stringify(events)).map((e) => {
      e.scriptName = script;
      const req = e.event?.request;
      // The client address the gateway saw. A local socket's peer PID and UID
      // never belong in an event.
      if (req) {
        const { clientPid, clientUid, ...cf } = req.cf ?? {};
        req.cf = { ...cf, clientIp: req.headers?.["cf-connecting-ip"] ?? "" };
      }
      return e;
    });

    let persistEvents = [];
    if (logsEnabled) {
      for (const e of out) {
        const hasErr = eventHasError(e);
        if (alwaysSampleErrors && hasErr) {
          persistEvents.push(e);
          continue;
        }
        if (sampleRate >= 1.0) {
          persistEvents.push(e);
          continue;
        }
        if (sampleRate > 0.0) {
          const tp = e.event?.request?.headers?.["traceparent"];
          if (sampleRatioFromTraceparent(tp) < sampleRate) {
            persistEvents.push(e);
          }
        }
      }
    }

    // If nobody is live-tailing (quiet) AND no events matched persistent sampling, skip I/O.
    if (quiet && persistEvents.length === 0) return;

    const r = await env.SINK.fetch("http://tail/", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        script,
        versionId: props.versionId ?? null,
        persistLogs: logsEnabled && persistEvents.length > 0,
        invocationLogs: props.invocationLogs !== false,
        events: quiet ? persistEvents : out,
      }),
    });
    if (r.status === 204) quietUntil.set(script, now + QUIET_MS);
    else if (r.headers.get("x-selvedge-tail-live") === "0") quietUntil.set(script, now + QUIET_MS);
    else quietUntil.delete(script);
  },
};
