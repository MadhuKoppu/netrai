#!/usr/bin/env bash
# From the programs in dist/, make the checksums, the npm package, the MCP bundle and
# the MCP Registry entry: packaging/build.sh VERSION (on a Mac, for lipo).
set -euo pipefail
version=$1
cd "$(dirname "$0")/.."

(cd dist && shasum -a 256 netrai-* > SHA256SUMS)

npm=$(mktemp -d)
cp packaging/npm/* README.md LICENSE "$npm"
jq --arg v "$version" '.version = $v' packaging/npm/package.json > "$npm/package.json"
jq -Rn '[inputs | split(" +"; null) | {(.[1]): .[0]}] | add' dist/SHA256SUMS > "$npm/checksums.json"
(cd "$npm" && npm pack --silent)
mv "$npm/netrai-$version.tgz" dist/netrai-npm.tgz

# One bundle for every system. Mac programs for both kinds of processor go into one file.
bundle=$(mktemp -d)
mkdir "$bundle/server"
"${LIPO:-lipo}" -create dist/netrai-macos-arm64 dist/netrai-macos-x64 -output "$bundle/server/netrai-macos"
cp dist/netrai-linux-x64 "$bundle/server/netrai-linux"
cp dist/netrai-windows-x64.exe "$bundle/server/netrai.exe"
chmod +x "$bundle"/server/*
jq --arg v "$version" '.version = $v' packaging/manifest.json > "$bundle/manifest.json"
cp README.md LICENSE "$bundle"
rm -f dist/netrai.mcpb
out=$PWD/dist/netrai.mcpb
(cd "$bundle" && zip -qr "$out" .)

sum=$(shasum -a 256 dist/netrai.mcpb | cut -d' ' -f1)
jq --arg v "$version" --arg sum "$sum" '
  .version = $v
  | .packages[0].identifier = "https://github.com/MadhuKoppu/netrai/releases/download/v\($v)/netrai.mcpb"
  | .packages[0].fileSha256 = $sum' packaging/server.json > server.json
