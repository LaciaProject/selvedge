#!/usr/bin/env bash
# High-availability tests on a kind cluster with Selvedge installed (ha profile,
# test/k8s/values.yaml): a rolling restart of every runner, a dashboard session
# through a rolling restart of the API, then the loss of a whole zone (the
# kind node of a runner that hosts the test account).
# Expects kubectl pointing at the cluster and the release `slv` in namespace `selvedge`.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
NS=selvedge
K="kubectl -n $NS"
WORK=$(mktemp -d)
trap 'kill $(jobs -p) 2>/dev/null || true; rm -rf "$WORK"' EXIT

check() {
  if [ "$2" = "$3" ]; then echo "ok   $1"; else echo "FAIL $1: expected [$2], got [$3]"; exit 1; fi
}
json() { python3 -c "import sys, json; print(json.load(sys.stdin)$1)"; }
node_of() { $K get "$1" -o jsonpath='{.spec.nodeName}'; }

api_forward() {
  $K port-forward svc/slv-api 18787:8787 > /dev/null 2>&1 & API_PF=$!
  for _ in $(seq 1 60); do curl -sf localhost:18787/healthz > /dev/null && break; sleep 1; done
}
api_forward
GW_PORT=18080
$K port-forward svc/slv-gateway $GW_PORT:80 > /dev/null 2>&1 & GW_PF=$!

ADMIN=$($K get secret slv-secrets -o jsonpath='{.data.admin-token}' | base64 -d)
API=http://localhost:18787/client/v4
admin() { curl -sf -H "Authorization: Bearer $ADMIN" -H 'content-type: application/json' "$@"; }
ACCOUNT=$(admin -X POST "$API/accounts" -d '{"name":"k8s"}' | json '["result"]["id"]')
TOKEN=$(admin -X POST "$API/accounts/$ACCOUNT/selvedge/tokens" -d '{"name":"k8s"}' | json '["result"]["value"]')
SUBDOMAIN=$(curl -sf -H "Authorization: Bearer $TOKEN" "$API/accounts/$ACCOUNT/workers/subdomain" | json '["result"]["subdomain"]')
NAMESPACE=$(curl -sf -H "Authorization: Bearer $TOKEN" -H 'content-type: application/json' -X POST \
  "$API/accounts/$ACCOUNT/storage/kv/namespaces" -d '{"title":"k8s"}' | json '["result"]["id"]')

# A KV app deployed with wrangler, and a Durable Object counter.
APP="$WORK/kv-app"
cp -r "$ROOT/test/e2e/fixtures/kv-app" "$APP"
sed "s/__NAMESPACE__/$NAMESPACE/; s/__GREETING__/k8s/" "$APP/wrangler.template.jsonc" > "$APP/wrangler.jsonc"
(cd "$APP" && CLOUDFLARE_API_BASE_URL=$API CLOUDFLARE_API_TOKEN=$TOKEN CLOUDFLARE_ACCOUNT_ID=$ACCOUNT \
  WRANGLER_SEND_METRICS=false CI=true "$ROOT/test/e2e/node_modules/.bin/wrangler" deploy > "$WORK/deploy.log" 2>&1) \
  || { cat "$WORK/deploy.log"; exit 1; }
curl -sf -X PUT "$API/accounts/$ACCOUNT/workers/scripts/counter" -H "Authorization: Bearer $TOKEN" \
  -F 'metadata={"main_module":"index.js","compatibility_date":"2026-10-01","bindings":[{"type":"durable_object_namespace","name":"COUNTER","class_name":"Counter"}]};type=application/json' \
  -F "index.js=@$ROOT/test/e2e/fixtures/counter.js;filename=index.js;type=application/javascript+module" > /dev/null
sleep 4

KV_HOST="kv-app.$SUBDOMAIN.workers.local"
DO_HOST="counter.$SUBDOMAIN.workers.local"
kv() { curl -s -m 10 -o /dev/null -w '%{http_code}' -H "Host: $KV_HOST" "localhost:$GW_PORT/"; }
do_get() { curl -s -m 30 -H "Host: $DO_HOST" "localhost:$GW_PORT/?name=$1"; }
retry() {
  local out deadline=$(( $(date +%s) + 60 ))
  while :; do
    out=$(do_get "$1")
    if [[ $out =~ ^[0-9]+$ ]] || [ "$(date +%s)" -ge "$deadline" ]; then echo "$out"; return; fi
    sleep 0.5
  done
}
OBJECTS="a b c d e f g h i j k l"

check "stateless worker serves" "200" "$(kv)"
check "Durable Object counts" "1" "$(do_get first)"
for n in $OBJECTS; do do_get $n > /dev/null; done

# Stateless load in the background for the length of a disruption.
load_start() {
  rm -f "$WORK/stop" "$WORK/codes"
  ( f=0 t=0
    while [ ! -f "$WORK/stop" ]; do
      # A request that times out (in flight on a lost node) is a failure, not
      # the end of the test.
      t=$((t+1)); code=$(kv || true); [ "$code" = 200 ] || { f=$((f+1)); echo "$(date +%T) $code" >> "$WORK/codes"; }; sleep 0.05
    done
    echo "$f $t" > "$WORK/load.out" ) & LOAD=$!
}
load_stop() {
  touch "$WORK/stop"; wait $LOAD; read -r FAILS TOTAL < "$WORK/load.out"
  [ -f "$WORK/codes" ] && { echo "     failed requests:"; sed 's/^/       /' "$WORK/codes"; } || true
}

# 1. Rolling restart of every runner: graceful drains, no failed requests.
load_start
$K rollout restart deploy/slv-runner
$K rollout status deploy/slv-runner --timeout=300s
sleep 5
load_stop
check "no failed requests during a rolling restart ($TOTAL sent)" "0" "$FAILS"
for n in $OBJECTS; do check "object $n kept its state through the restart" "2" "$(retry $n)"; done

# 2. The web dashboard (RFC 0003): sessions live in PostgreSQL, so one
# outlasts a rolling restart of the API pods that serve the dashboard.
DASH=localhost:18785
dash_forward() {
  $K port-forward svc/slv-dash 18785:8785 > /dev/null 2>&1 & DASH_PF=$!
  for _ in $(seq 1 30); do curl -sf -o /dev/null "$DASH/login" && break; sleep 0.5; done
}
dash() { curl -s -b "$WORK/cookies" -c "$WORK/cookies" -H 'x-selvedge-dash: 1' -H "origin: http://$DASH" "$@"; }
dash_forward
check "the dashboard serves its pages" "200" "$(curl -s -o /dev/null -w '%{http_code}' "$DASH/login")"
check "a token logs in to the dashboard" "200" \
  "$(dash -o /dev/null -w '%{http_code}' -H 'content-type: application/json' -d "{\"token\":\"$TOKEN\"}" "$DASH/auth/token")"
$K rollout restart deploy/slv-api
$K rollout status deploy/slv-api --timeout=300s
kill $DASH_PF; dash_forward
kill $API_PF 2>/dev/null || true; api_forward
check "the session outlasts a rolling restart of the API" "200" "$(dash -o /dev/null -w '%{http_code}' "$DASH/auth/me")"
check "and reaches the account" "k8s" "$(dash "$DASH/client/v4/accounts/$ACCOUNT" | json '["result"]["name"]')"
kill $DASH_PF

# 2b. Automatic per-account workers.dev Ingress & TLS (RFC 0004).
ING_NAME="slv-acct-$ACCOUNT"
wait_ingress() {
  local name=$1 field=$2 want=$3 got=""
  for _ in $(seq 1 40); do
    got=$($K get ingress "$name" -o "jsonpath=$field" 2>/dev/null || true)
    [ "$got" = "$want" ] && { echo "$got"; return; }
    sleep 0.5
  done
  echo "$got"
}
wait_tls_status() {
  local acct=$1 tok=$2 want=$3 got=""
  for _ in $(seq 1 40); do
    got=$(curl -sf -H "Authorization: Bearer $tok" "$API/accounts/$acct/selvedge/workers-tls" | json '["result"]["status"]' 2>/dev/null || true)
    [ "$got" = "$want" ] && { echo "$got"; return; }
    sleep 0.5
  done
  echo "$got"
}
check "workers.dev Ingress is created with wildcard host" "*.$SUBDOMAIN.workers.local" \
  "$(wait_ingress "$ING_NAME" '{.spec.rules[0].host}' "*.$SUBDOMAIN.workers.local")"
check "Ingress uses configured ingressClassName" "nginx" \
  "$($K get ingress "$ING_NAME" -o jsonpath='{.spec.ingressClassName}')"
check "Ingress routes to the gateway service" "slv-gateway" \
  "$($K get ingress "$ING_NAME" -o jsonpath='{.spec.rules[0].http.paths[0].backend.service.name}')"
check "Ingress carries cert-manager ClusterIssuer annotation" "selfsigned-test" \
  "$($K get ingress "$ING_NAME" -o "jsonpath={.metadata.annotations['cert-manager\.io/cluster-issuer']}")"
check "Ingress configures TLS secret" "$ING_NAME-tls" \
  "$($K get ingress "$ING_NAME" -o jsonpath='{.spec.tls[0].secretName}')"
check "workers-tls reports pending before certificate Secret exists" "pending" \
  "$(wait_tls_status "$ACCOUNT" "$TOKEN" "pending")"
$K create secret generic "$ING_NAME-tls" --from-literal=tls.crt=dummy-cert --from-literal=tls.key=dummy-key > /dev/null
check "workers-tls transitions to ready once TLS Secret is populated" "ready" \
  "$(wait_tls_status "$ACCOUNT" "$TOKEN" "ready")"

TLS_ACCT=$(admin -X POST "$API/accounts" -d '{"name":"tls-lifecycle"}' | json '["result"]["id"]')
TLS_TOK=$(admin -X POST "$API/accounts/$TLS_ACCT/selvedge/tokens" -d '{"name":"tls"}' | json '["result"]["value"]')
TLS_SUB=$(curl -sf -H "Authorization: Bearer $TLS_TOK" "$API/accounts/$TLS_ACCT/workers/subdomain" | json '["result"]["subdomain"]')
TLS_ING="slv-acct-$TLS_ACCT"
check "new account without Workers reports idle TLS status" "idle" \
  "$(wait_tls_status "$TLS_ACCT" "$TLS_TOK" "idle")"
printf 'export default { fetch() { return new Response("ok"); } };\n' > "$WORK/probe.js"
curl -sf -X PUT "$API/accounts/$TLS_ACCT/workers/scripts/probe" -H "Authorization: Bearer $TLS_TOK" \
  -F 'metadata={"main_module":"index.js","compatibility_date":"2026-10-01"};type=application/json' \
  -F "index.js=@$WORK/probe.js;filename=index.js;type=application/javascript+module" > /dev/null
curl -sf -X POST "$API/accounts/$TLS_ACCT/workers/scripts/probe/subdomain" \
  -H "Authorization: Bearer $TLS_TOK" -H 'content-type: application/json' -d '{"enabled":true}' > /dev/null
check "publishing a Worker provisions account Ingress" "*.$TLS_SUB.workers.local" \
  "$(wait_ingress "$TLS_ING" '{.spec.rules[0].host}' "*.$TLS_SUB.workers.local")"
curl -sf -X PUT "$API/accounts/$TLS_ACCT/workers/subdomain" \
  -H "Authorization: Bearer $TLS_TOK" -H 'content-type: application/json' -d '{"subdomain":"renamed-tls-acct"}' > /dev/null
check "renaming subdomain updates Ingress wildcard host" "*.renamed-tls-acct.workers.local" \
  "$(wait_ingress "$TLS_ING" '{.spec.rules[0].host}' "*.renamed-tls-acct.workers.local")"
curl -sf -X POST "$API/accounts/$TLS_ACCT/workers/scripts/probe/subdomain" \
  -H "Authorization: Bearer $TLS_TOK" -H 'content-type: application/json' -d '{"enabled":false}' > /dev/null
gone=""
for _ in $(seq 1 40); do
  if ! $K get ingress "$TLS_ING" > /dev/null 2>&1; then gone=yes; break; fi
  sleep 0.5
done
check "disabling workers.dev cleans up the managed Ingress" "yes" "$gone"
admin -X DELETE "$API/accounts/$TLS_ACCT" > /dev/null

# 3. Losing a zone: kill the node of a runner that runs this account.
victim=""
for pod in $($K get pods -l app.kubernetes.io/component=runner -o name); do
  if $K logs "$pod" | grep -q "account process ready.*$ACCOUNT\|$ACCOUNT.*account process ready"; then victim=$pod; break; fi
done
[ -n "$victim" ] || { echo "FAIL no runner reports the account"; exit 1; }
victim_node=$(node_of "$victim")
echo "     killing node $victim_node (runner $victim)"
# Keep the test's own connection off the doomed node.
gw=$($K get pods -l app.kubernetes.io/component=gateway -o name | while read -r p; do [ "$(node_of "$p")" != "$victim_node" ] && echo "$p" && break; done)
kill $GW_PF; GW_PORT=18081
$K port-forward "$gw" $GW_PORT:8080 > /dev/null 2>&1 &
for _ in $(seq 1 30); do curl -s -o /dev/null "localhost:$GW_PORT/__selvedge/healthz" && break; sleep 0.5; done

load_start
docker kill "$victim_node" > /dev/null
start=$(date +%s)
for n in $OBJECTS; do check "object $n survives the zone loss" "3" "$(retry $n)"; done
echo "     every object was back within $(( $(date +%s) - start ))s (workerd's cluster lease is 20s)"
sleep 20
load_stop
echo "     stateless requests during the zone loss: $FAILS of $TOTAL failed"
# Only requests in flight on the lost node may fail.
[ "$FAILS" -le 5 ] || { echo "FAIL too many stateless failures after losing a zone"; exit 1; }
check "the first object still counts" "2" "$(retry first)"
echo "all kubernetes checks passed"
