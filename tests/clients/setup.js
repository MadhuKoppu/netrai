import { spawn } from 'node:child_process';
import http from 'node:http';
import path from 'node:path';

const binary = process.env.NETRAI || path.resolve(import.meta.dirname, '../../target/debug/netrai');

const home = `<!doctype html><title>Home</title>
<style>body{margin:20px;font:16px sans-serif}.gone{display:none}.menu ul{display:none}.menu:hover ul{display:block}#far{margin-top:3000px}</style>
<h1>Welcome</h1><p class=gone>hidden words</p><a href=/two>Second page</a> <a href=/two target=_blank>New window</a>
<form id=f onsubmit="event.preventDefault();out.textContent='sent '+who.value+' '+size.value+' '+ok.checked">
<label>Name <input id=who></label><label>Size <select id=size><option value=s>Small</option><option value=l>Large</option></select></label>
<label><input type=checkbox id=ok> Agree</label><button>Send</button></form>
<p id=out></p><div class=menu>Menu<ul><li><button onclick="out.textContent='menu item'">Hidden item</button></li></ul></div>
<button id=late onclick="setTimeout(()=>{out.textContent='late text'},400)">Later</button>
<button onclick="out.textContent=String(confirm('Sure?'))">Ask</button>
<button onclick="fetch('/api').then(r=>r.json()).then(d=>out.textContent=d.v)">Load</button>
<button onclick="console.log('hi',{a:1})">Log</button><button onclick="throw new Error('boom')">Throw</button><button disabled>Off</button>
<input type=file id=file onchange="out.textContent=this.files[0].name+':'+this.files[0].size"><div contenteditable id=ed>edit me</div>
<input id=key onkeydown="out.textContent=event.key+(event.shiftKey?'+shift':'')"><button id=dbl ondblclick="out.textContent='double'">Dbl</button>
<button id=far onclick="out.textContent='far'">Far</button>`;

/** A small site to browse. */
export async function site() {
  const server = http
    .createServer((q, r) => {
      r.setHeader('content-type', q.url === '/api' ? 'application/json' : 'text/html');
      if (q.url === '/') r.end(home);
      else if (q.url === '/two') r.end('<!doctype html><title>Two</title><h1>Second</h1><a href=/>Back home</a><script>document.cookie="k=v"</script>');
      else if (q.url === '/api') r.end('{"v":"from api"}');
      else if (q.url === '/head') r.end(`<p>${q.headers['x-test'] || 'none'}</p>`);
      else {
        r.statusCode = 404;
        r.end('<h1>Missing</h1>');
      }
    })
    .listen(0, '127.0.0.1');
  await new Promise((ok) => server.once('listening', ok));
  return {
    url: `http://127.0.0.1:${server.address().port}`,
    close: () => {
      server.closeAllConnections();
      server.close();
    },
  };
}

/** Netrai itself, on a free port. */
export async function netrai(...args) {
  const child = spawn(binary, ['serve', '--port', '0', '--allow-private', ...args], {
    env: { ...process.env, NO_PROXY: '127.0.0.1' },
    stdio: ['ignore', 'pipe', 'inherit'],
  });
  const line = await new Promise((ok, no) => {
    child.stdout.once('data', (d) => ok(String(d)));
    child.once('error', no);
    child.once('exit', (code) => no(new Error(`netrai exited with ${code}`)));
  });
  return {
    url: line.match(/http:\S+/)[0],
    close: () =>
      new Promise((ok) => {
        child.once('exit', ok);
        child.kill();
      }),
  };
}

/** Width and height of a PNG. */
export const size = (png) => {
  const b = Buffer.from(png);
  return [b.readUInt32BE(16), b.readUInt32BE(20)];
};
