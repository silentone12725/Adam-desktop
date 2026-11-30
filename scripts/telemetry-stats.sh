#!/bin/sh
# Prints the telemetry numbers from the deployed Worker.
# Reads TELEMETRY_URL and STATS_KEY from the environment, or from signing/telemetry-secrets.env (gitignored).
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
if [ -z "${STATS_KEY:-}" ] && [ -f "$root/signing/telemetry-secrets.env" ]; then
    set -a; . "$root/signing/telemetry-secrets.env"; set +a
fi
: "${TELEMETRY_URL:?set TELEMETRY_URL or create signing/telemetry-secrets.env}"
: "${STATS_KEY:?set STATS_KEY or create signing/telemetry-secrets.env}"
py=$(cat <<'PY'
import json, sys
d = json.load(sys.stdin)
print("Active          today   7 days  30 days")
for name in ("devices", "users"):
    a = d[name]
    print(f"{name:<14}{a['d1']:>7}{a['d7']:>9}{a['d30']:>9}")
for title, key in (("OS", "byOs"), ("App version", "byVersion"), ("Engine", "byEngine"), ("RAM (GB)", "byRam"),
                   ("Download speed (Mbps)", "byNetwork"), ("GPU vendor", "byGpu"), ("Consent level", "byLevel")):
    rows = d.get(key) or []
    if not rows:
        continue
    print(f"\n{title}")
    for r in rows:
        print(f"  {str(r['k']):<24}{r['n']:>6}")
PY
)
curl -fsS -H "Authorization: Bearer $STATS_KEY" "$TELEMETRY_URL/v1/stats" | python3 -c "$py"
