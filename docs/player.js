// Plays the recorded tasks. frame() works out one moment from the time alone, so the same moment always looks the same.
const WIDE = { x: 640, y: 400, z: 1 }, TAIL = 4, SWAP = .5;
const ease = p => { p = Math.min(Math.max(p, 0), 1); return p < .5 ? 4 * p ** 3 : 1 - (2 - 2 * p) ** 3 / 2; };
const mix = (a, b, p) => ({ x: a.x + (b.x - a.x) * p, y: a.y + (b.y - a.y) * p, z: a.z + (b.z - a.z) * p });
const seconds = task => task.steps.reduce((n, s) => n + s.hold, 0) + TAIL;
const picture = (task, i) => { while (task.steps[i].look) i--; return `shots/${task.id}-${String(i).padStart(2, '0')}.webp`; };

/// Where the camera looks for a control: centred on it, as close as `zoom`, without leaving the page.
function aim(box, zoom) {
  const z = Math.max(1, Math.min(zoom, 1280 / (box[2] + 120))), w = 640 / z, h = 400 / z;
  return { x: Math.min(Math.max(box[0] + box[2] / 2, w), 1280 - w), y: Math.min(Math.max(box[1] + box[3] / 2, h), 800 - h), z };
}

/// The moment t seconds into a task: which step, whether its reply is in, and what the camera and the ring show.
function frame(task, t, zoom) {
  const { steps } = task, boxes = BOXES[task.id];
  let i = 0; while (i < steps.length - 1 && t >= steps[i].hold) t -= steps[i++].hold;
  const s = steps[i], p = t / s.hold, replied = p >= (i ? SWAP : .4), box = boxes[i];
  const before = i && !steps[i - 1].url ? aim(boxes[i - 1], zoom) : WIDE;
  const there = box ? aim(box, zoom) : WIDE;
  const left = s.url && replied; // The click has opened another page, so the camera cuts to all of it.
  return {
    i, replied, finished: i === steps.length - 1 && t >= s.hold, shot: replied ? i : Math.max(0, i - 1), blank: !i && !replied,
    camera: left ? WIDE : mix(before, there, ease(p / (SWAP * .8))),
    ring: box && !left ? { box, tag: s.tag, mood: replied && s.look, in: Math.min(1, Math.max(0, (p - .12) * 9)), press: Math.max(0, 1 - Math.abs(p - SWAP) * 9) } : null,
    url: steps.slice(0, i + (replied || !i)).findLast(x => x.url).url,
    ms: steps.slice(0, i + replied).reduce((n, x) => n + x.ms, 0),
  };
}

const el = (tag, cls, ...inside) => { const e = document.createElement(tag); if (cls) e.className = cls; e.append(...inside); return e; };
const reply = got => el('div', 'got', ...got.split('\n').map(l => el('span', l[0] === '+' ? 'add' : l[0] === '-' ? 'del' : /visible/.test(l) ? 'add' : /altered/.test(l) ? 'del' : '', l)));

/// The browser window: the page's picture, the camera over it and the ring round the control in use.
function browserWindow() {
  const img = el('img'), ring = el('div', 'ring', el('b')), url = el('span'), view = el('div', 'view', img, ring), root = el('div', 'window', el('div', 'url', url), view);
  img.alt = 'The page as Netrai draws it'; img.decoding = 'sync';
  return { root, draw(task, f) {
    const src = picture(task, f.shot), { x, y, z } = f.camera, l = x - 640 / z, t = y - 400 / z;
    if (img.getAttribute('src') !== src) img.src = src;
    img.style.opacity = f.blank ? 0 : 1; url.textContent = f.url;
    img.style.transform = `scale(${z}) translate(${-l / 12.8}%, ${-t / 8}%)`;
    ring.hidden = !f.ring; if (!f.ring) return;
    const [bx, by, bw, bh] = f.ring.box, pad = 4;
    Object.assign(ring.style, { left: (bx - pad - l) * z / 12.8 + '%', top: (by - pad - t) * z / 8 + '%', width: (bw + 2 * pad) * z / 12.8 + '%', height: (bh + 2 * pad) * z / 8 + '%', opacity: f.ring.in });
    ring.className = `ring ${f.ring.mood || ''}`; ring.style.setProperty('--press', f.ring.press);
    ring.firstChild.textContent = f.ring.tag ?? ''; ring.firstChild.hidden = !f.ring.tag;
  } };
}
