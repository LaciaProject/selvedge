// Selvedge's built-in `globalOutbound` domain allowlist router.
// Runs inside unmodified official `workerd` whenever `SELVEDGE_AI_GATEWAY_HOST`
// or `SELVEDGE_OUTBOUND_ALLOW_DOMAINS` is configured.
//
// - Requests whose hostname matches the operator-configured allowlist are
//   relayed through the runner's controlled outbound proxy (which re-validates
//   the host and disables redirects to prevent SSRF).
// - All other requests pass straight through `env.INTERNET` (`allow = ["public"]`,
//   `deny = ["private", "local"]`) with zero extra network hops.

function matchesDomain(host, patterns) {
  if (!host || !Array.isArray(patterns)) return false;
  const h = host.toLowerCase().replace(/\.$/, "");
  if (!h) return false;
  for (const p of patterns) {
    if (p.startsWith("*.")) {
      const suffix = p.slice(1); // e.g. ".corp.internal"
      if (h.endsWith(suffix) && h.length > suffix.length) return true;
    } else if (h === p) {
      return true;
    }
  }
  return false;
}

export default {
  async fetch(request, env) {
    let url;
    try {
      url = new URL(request.url);
    } catch {
      return env.INTERNET.fetch(request);
    }
    if (
      (url.protocol === "http:" || url.protocol === "https:") &&
      matchesDomain(url.hostname, env.ALLOW_DOMAINS)
    ) {
      const headers = new Headers(request.headers);
      headers.set("x-selvedge-outbound-url", request.url);
      const hasBody = request.method !== "GET" && request.method !== "HEAD";
      return env.PROXY.fetch(
        new Request("http://outbound/", {
          method: request.method,
          headers,
          body: hasBody ? request.body : undefined,
          redirect: "manual",
        }),
      );
    }
    return env.INTERNET.fetch(request);
  },
};
