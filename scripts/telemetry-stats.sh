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
for title, key in (("App (native or Electron)", "byClient"), ("OS", "byOs"), ("App version", "byVersion"), ("Engine", "byEngine"), ("RAM (GB)", "byRam"),
                   ("Download speed (Mbps)", "byNetwork"), ("GPU vendor (the one doing the work)", "byGpu"), ("Integrated GPU", "byIgpu"), ("Discrete GPU", "byDgpu"),
                   ("Linux distribution", "byDistro"), ("Desktop environment", "byDesktop"), ("Display server", "bySession"), ("Window manager / compositor", "byWm"),
                   ("Linux stack: distro | desktop | window manager | display server | GPU | blur path", "byLinuxStack"), ("Lossless on", "byLossless"), ("Streaming quality", "byQuality"), ("Crossfade", "byCrossfade"), ("Theme mode", "byTheme"),
                   ("Background blur", "byBlur"), ("Glass opacity", "byGlassOpacity"), ("Zoom", "byZoom"), ("Launch at login", "byLaunchAtLogin"), ("Window blur path", "byBlurPath"), ("Windows blur material", "byAcrylic"), ("Consent level", "byLevel")):
    rows = d.get(key) or []
    if not rows:
        continue
    print(f"\n{title}")
    for r in rows:
        print(f"  {str(r['k']):<{70 if 'stack' in title else 24}}{r['n']:>6}")
cfg = d.get("byConfig") or []
if cfg:
    print("\nSettings in use (30 days)")
    for r in cfg:
        print(f"  {str(r['k']):<40}{r['n']:>6}")
for title, key in (("New devices per day", "newDevicesByDay"), ("Devices last seen per day (each device counts on its latest day only)", "lastSeenByDay")):
    rows = d.get(key) or []
    if rows:
        print(f"\n{title}")
        for r in rows:
            print(f"  {r['day']:<24}{r['n']:>6}")
groups = d.get("topPayloadGroups") or []
if groups:
    print("\nLargest groups of identical configurations (30 days; a sudden big one can mean inflation)")
    for g in groups:
        s = g.get("sample") or {}
        print(f"  {g['id']}  {g['count']:>6}  {s.get('platform')} {s.get('version')} {s.get('cpu')} [{s.get('level')}]")
lim = d.get("limits") or {}
if lim:
    print(f"\nLimits: proof-of-work {lim.get('powBits')} bits, new devices today {lim.get('newDevicesToday')} of {lim.get('maxNewDevicesPerDay')}, paused: {lim.get('paused')}")
PY
)
# The key goes to curl on stdin, not on its command line, so other local users cannot read it from the process list.
printf 'header = "Authorization: Bearer %s"\n' "$STATS_KEY" | curl -fsS -K - "$TELEMETRY_URL/v1/stats" | python3 -I -c "$py"
