#!/usr/bin/env bash
set -euo pipefail

SERIAL="${1:-192.168.18.15:38919}"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PKG="com.phonecut.agent"
APK="${APK:-$ROOT/android-daemon/phonecut-agent-release.apk}"

adb -s "$SERIAL" install -r -t "$APK" >/dev/null
adb -s "$SERIAL" shell "am force-stop $PKG || true"
adb -s "$SERIAL" shell "nohup am instrument -w -e port 9008 $PKG/.AgentInstrumentation >/data/local/tmp/phonecut-agent.log 2>&1 & echo started" >/dev/null
sleep 2
adb -s "$SERIAL" shell am start -n "$PKG/.StatusActivity" >/dev/null
sleep 2
# Return to a normal app/foreground for tree capture.
adb -s "$SERIAL" shell monkey -p com.twitter.android 1 >/dev/null 2>&1 || adb -s "$SERIAL" shell input keyevent KEYCODE_HOME >/dev/null 2>&1 || true
sleep 3

echo "== doctor =="
"$ROOT/target/debug/phonecut" --device "$SERIAL" doctor --json || true

echo "== tree =="
sleep 2
for i in 1 2 3 4 5; do
  if "$ROOT/target/debug/phonecut" --device "$SERIAL" tree --json > /tmp/phonecut-tree.json 2>/dev/null; then
    break
  fi
  sleep 2
done

# Direct daemon timing/mode checks (via adb forward)
adb -s "$SERIAL" forward --remove tcp:19008 2>/dev/null || true
adb -s "$SERIAL" forward tcp:19008 tcp:9008 >/dev/null || true

python3 - <<'PY'
import socket,json,time,sys
def call(s,obj,timeout=10):
    t0=time.time(); s.sendall((json.dumps(obj)+'\n').encode()); s.settimeout(timeout)
    data=b''
    while not data.endswith(b'\n'): data+=s.recv(65536)
    return round((time.time()-t0)*1000,1), json.loads(data)
s=socket.create_connection(('127.0.0.1',19008),2)
print("== tap/swipe modes ==")
print("normal tap", call(s,{"cmd":"tap","x":360,"y":800}))
print("normal swipe", call(s,{"cmd":"swipe","x":360,"y":1200,"x2":360,"y2":500,"duration_ms":200}))
print("force_shell=true", call(s,{"cmd":"force_shell","force_shell":True}))
print("forced tap", call(s,{"cmd":"tap","x":360,"y":800}))
print("forced swipe", call(s,{"cmd":"swipe","x":360,"y":1200,"x2":360,"y2":500,"duration_ms":200}))
print("force_shell=false", call(s,{"cmd":"force_shell","force_shell":False}))
s.close()
PY

echo "== status UI (tree) =="
"$ROOT/target/debug/phonecut" --device "$SERIAL" tree --json 2>/dev/null | python3 - <<'PY'
import json,sys
d=json.load(sys.stdin); md=d['markdown']
for line in md.split('\n'):
    if 'text=' in line and any(k in line for k in ['Version:','Status: daemon','Needs update','Mode: instrumentation']):
        print(line.strip()[:320])
PY
