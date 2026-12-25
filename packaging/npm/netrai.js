#!/usr/bin/env node
'use strict';
// Runs the Netrai program for this computer. The first run downloads it from the
// project's GitHub release and checks it against the SHA-256 that this package carries.
const { spawn } = require('node:child_process');
const { createHash } = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { version } = require('./package.json');
const checksums = require('./checksums.json');

const system = { linux: 'linux', darwin: 'macos', win32: 'windows' }[process.platform];
const file = `netrai-${system}-${process.arch}${system === 'windows' ? '.exe' : ''}`;

function cache() {
  const home = os.homedir();
  if (process.env.NETRAI_CACHE) return process.env.NETRAI_CACHE;
  if (system === 'windows') return path.join(process.env.LOCALAPPDATA || path.join(home, 'AppData', 'Local'), 'netrai');
  if (system === 'macos') return path.join(home, 'Library', 'Caches', 'netrai');
  return path.join(process.env.XDG_CACHE_HOME || path.join(home, '.cache'), 'netrai');
}

const matches = (bytes) => createHash('sha256').update(bytes).digest('hex') === checksums[file];

async function program() {
  if (!checksums[file]) throw new Error(`there is no download for ${process.platform} on ${process.arch}; see https://github.com/MadhuKoppu/netrai#install`);
  const dir = path.join(cache(), version);
  const target = path.join(dir, file);
  if (fs.existsSync(target) && matches(fs.readFileSync(target))) return target;
  const url = `https://github.com/MadhuKoppu/netrai/releases/download/v${version}/${file}`;
  process.stderr.write(`netrai: downloading ${url}\n`);
  const r = await fetch(url);
  if (!r.ok) throw new Error(`the download failed with HTTP ${r.status}`);
  const bytes = Buffer.from(await r.arrayBuffer());
  if (!matches(bytes)) throw new Error('the download does not match its checksum, so it was not used');
  fs.mkdirSync(dir, { recursive: true });
  // Written aside first, so that two runs at once cannot see half a file.
  const part = `${target}.${process.pid}`;
  fs.writeFileSync(part, bytes, { mode: 0o755 });
  fs.renameSync(part, target);
  return target;
}

program().then((path) => {
  const child = spawn(path, process.argv.slice(2), { stdio: 'inherit' });
  for (const s of ['SIGINT', 'SIGTERM', 'SIGHUP']) process.on(s, () => child.kill(s));
  child.on('error', (e) => { console.error(`netrai: ${e.message}`); process.exit(1); });
  child.on('exit', (code, signal) => process.exit(signal ? 1 : code));
}, (e) => { console.error(`netrai: ${e.message}`); process.exit(1); });
