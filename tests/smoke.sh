#!/usr/bin/env bash
# Use a finished program the way a person would: smoke.sh PROGRAM VERSION
set -eEuo pipefail
trap 'echo "failed at line $LINENO: $BASH_COMMAND"' ERR
netrai=$1
cd "$(dirname "$0")/.."
export NO_PROXY=127.0.0.1

[ "$("$netrai" --version | tr -d '\r')" = "netrai $2" ]

python=$(command -v python3 || command -v python)
"$python" -m http.server 8765 --bind 127.0.0.1 --directory examples > /dev/null 2>&1 &
server=$!
trap 'kill $server; rm -f smoke.png' EXIT
for _ in $(seq 50); do curl -fs -o /dev/null http://127.0.0.1:8765/shop.html && break; sleep 0.2; done

page=http://127.0.0.1:8765/shop.html
quote="Runs for 38 hours on low"
false_quote="Runs for 48 hours on low"

"$netrai" --allow-private fetch "$page" | grep "$quote" > /dev/null
"$netrai" --allow-private prove "$page" "$quote" | grep '"drawn": true' > /dev/null
if "$netrai" --allow-private prove "$page" "$false_quote" > /dev/null; then echo "a false quote passed"; exit 1; fi
"$netrai" --allow-private shot "$page" -o smoke.png
[ "$(wc -c < smoke.png)" -gt 10000 ]
echo '{"jsonrpc":"2.0","id":1,"method":"tools/list"}' | "$netrai" mcp | grep '"prove"' > /dev/null
# Over the real network, to see that certificates are checked and found. Sites have bad moments, so try again.
online() {
  for wait in 5 20 60 0; do
    if "$netrai" fetch https://raw.githubusercontent.com/MadhuKoppu/netrai/main/LICENSE | grep "Apache License" > /dev/null; then return 0; fi
    sleep "$wait"
  done
  return 1
}
[ -n "${OFFLINE:-}" ] || online
"$netrai" skill | grep "name: netrai" > /dev/null
echo "all good"
