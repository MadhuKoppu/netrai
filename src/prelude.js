// The browser environment page scripts see. Evaluated once per document with
// `h`, the native bindings; returns the hooks that the Rust side calls.
(function (h) {
'use strict';
const G = globalThis;
const define = (o, props) => {
  for (const k of Object.keys(props)) {
    const d = Object.getOwnPropertyDescriptor(props, k);
    d.enumerable = false;
    Object.defineProperty(o, k, d);
  }
};
const expose = (props) => define(G, props);
const later = (f) => Promise.resolve().then(f);
// Filled in by cdp.js when a client is attached.
const hooks = { console: null, error: null, popup: null, load: null };
const report = (e) => {
  if (hooks.error) hooks.error(e);
  const text = e && e.stack ? `${e.name}: ${e.message}\n${e.stack}` : String(e);
  h.log('error', 'Uncaught ' + text.trim());
  const ev = new ErrorEvent('error', { message: String(e && e.message || e), error: e, cancelable: true });
  try { G.dispatchEvent(ev); } catch (_) {}
};
const guard = (f, self, ...args) => { try { return f.apply(self, args); } catch (e) { report(e); } };

class DOMException extends Error {
  constructor(message = '', name = 'Error') { super(message); Object.defineProperty(this, 'name', { value: name }); }
  get code() { return { NotFoundError: 8, SyntaxError: 12, AbortError: 20, HierarchyRequestError: 3 }[this.name] || 0; }
}

// ------------------------------------------------------------------ clock
// Time is virtual: it jumps to the next timer whenever the page is idle.
const RealDate = Date;
class VDate extends RealDate {
  constructor(...a) { if (a.length) super(...a); else super(h.now()); }
  static now() { return Math.floor(h.now()); }
}
expose({ Date: new Proxy(VDate, { apply: () => new VDate().toString() }) });
Object.defineProperty(RealDate.prototype, 'constructor', { value: G.Date, writable: true, configurable: true });
const origin0 = h.now();
let seed = h.seed();
if (seed) Math.random = () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};

const timers = new Map();
let nextTimer = 1;
const addTimer = (fn, ms, every, args) => {
  const id = nextTimer++;
  ms = Math.max(Number(ms) || 0, every ? 4 : 0);
  timers.set(id, { id, ms, at: h.peek() + ms, every: every ? ms : 0, fn: typeof fn === 'function' ? fn : () => (0, eval)(String(fn)), args });
  return id;
};
const due = () => {
  let best = null;
  for (const t of timers.values()) if (!best || t.at < best.at) best = t;
  return best;
};
expose({
  setTimeout(fn, ms, ...a) { return addTimer(fn, ms, false, a); },
  setInterval(fn, ms, ...a) { return addTimer(fn, ms, true, a); },
  clearTimeout(id) { timers.delete(Number(id)); },
  clearInterval(id) { timers.delete(Number(id)); },
  requestAnimationFrame(fn) { return addTimer(() => fn(performance.now()), 16, false, []); },
  cancelAnimationFrame(id) { timers.delete(id); },
  requestIdleCallback(fn) { return addTimer(() => fn({ didTimeout: false, timeRemaining: () => 40 }), 1, false, []); },
  cancelIdleCallback(id) { timers.delete(id); },
  queueMicrotask(fn) { later(() => guard(fn)); },
});

// ----------------------------------------------------------------- events
const PATH = Symbol(), STOP = Symbol(), LISTEN = Symbol(), HANDLERS = Symbol();
class Event {
  constructor(type, o = {}) {
    o = o || {};
    this.type = String(type);
    this.bubbles = !!o.bubbles; this.cancelable = !!o.cancelable; this.composed = !!o.composed;
    this.target = null; this.currentTarget = null; this.eventPhase = 0;
    this.defaultPrevented = false; this.isTrusted = false;
    this.timeStamp = performance.now();
    this[STOP] = 0; this[PATH] = [];
  }
  get srcElement() { return this.target; }
  get cancelBubble() { return this[STOP] > 0; }
  set cancelBubble(v) { if (v) this.stopPropagation(); }
  get returnValue() { return !this.defaultPrevented; }
  set returnValue(v) { if (!v) this.preventDefault(); }
  preventDefault() { if (this.cancelable) this.defaultPrevented = true; }
  stopPropagation() { this[STOP] = Math.max(this[STOP], 1); }
  stopImmediatePropagation() { this[STOP] = 2; }
  composedPath() { return this[PATH].slice(); }
  initEvent(t, b, c) { this.type = t; this.bubbles = !!b; this.cancelable = !!c; }
}
[['NONE', 0], ['CAPTURING_PHASE', 1], ['AT_TARGET', 2], ['BUBBLING_PHASE', 3]].forEach(([k, v]) => { Event[k] = v; Event.prototype[k] = v; });
const subEvent = (name, Base, defaults) => {
  const C = { [name]: class extends Base {
    constructor(t, o) { super(t, o); for (const k in defaults) this[k] = o && k in o ? o[k] : defaults[k]; }
  } }[name];
  expose({ [name]: C });
  return C;
};
expose({ Event, DOMException });
const CustomEvent = subEvent('CustomEvent', Event, { detail: null });
CustomEvent.prototype.initCustomEvent = function (t, b, c, d) { this.initEvent(t, b, c); this.detail = d; };
const UIEvent = subEvent('UIEvent', Event, { view: null, detail: 0 });
const mods = { ctrlKey: false, shiftKey: false, altKey: false, metaKey: false };
const MouseEvent = subEvent('MouseEvent', UIEvent, { ...mods, button: 0, buttons: 0, clientX: 0, clientY: 0, screenX: 0, screenY: 0, pageX: 0, pageY: 0, relatedTarget: null });
const PointerEvent = subEvent('PointerEvent', MouseEvent, { pointerId: 1, pointerType: 'mouse', isPrimary: true });
const KeyboardEvent = subEvent('KeyboardEvent', UIEvent, { ...mods, key: '', code: '', keyCode: 0, which: 0, charCode: 0, repeat: false, isComposing: false });
[MouseEvent, KeyboardEvent].forEach((C) => { C.prototype.getModifierState = function (k) { return !!this[{ Control: 'ctrlKey', Shift: 'shiftKey', Alt: 'altKey', Meta: 'metaKey' }[k]]; }; });
const InputEvent = subEvent('InputEvent', UIEvent, { data: null, inputType: '', isComposing: false });
const FocusEvent = subEvent('FocusEvent', UIEvent, { relatedTarget: null });
const SubmitEvent = subEvent('SubmitEvent', Event, { submitter: null });
const ErrorEvent = subEvent('ErrorEvent', Event, { message: '', filename: '', lineno: 0, colno: 0, error: null });
const MessageEvent = subEvent('MessageEvent', Event, { data: null, origin: '', lastEventId: '', source: null, ports: [] });
const ProgressEvent = subEvent('ProgressEvent', Event, { lengthComputable: false, loaded: 0, total: 0 });
subEvent('WheelEvent', MouseEvent, { deltaX: 0, deltaY: 0, deltaMode: 0 });
subEvent('TouchEvent', UIEvent, { touches: [], changedTouches: [], targetTouches: [] });
subEvent('CompositionEvent', UIEvent, { data: '' });
subEvent('AnimationEvent', Event, { animationName: '', elapsedTime: 0 });
subEvent('TransitionEvent', Event, { propertyName: '', elapsedTime: 0 });
subEvent('ClipboardEvent', Event, { clipboardData: null });
subEvent('DragEvent', MouseEvent, { dataTransfer: null });
const HashChangeEvent = subEvent('HashChangeEvent', Event, { oldURL: '', newURL: '' });
const PopStateEvent = subEvent('PopStateEvent', Event, { state: null });
subEvent('PageTransitionEvent', Event, { persisted: false });
subEvent('BeforeUnloadEvent', Event, {});
const StorageEvent = subEvent('StorageEvent', Event, { key: null, newValue: null, oldValue: null, url: '' });
subEvent('PromiseRejectionEvent', Event, { promise: null, reason: null });
subEvent('CloseEvent', Event, { code: 1006, reason: '', wasClean: false });

class EventTarget {
  addEventListener(type, fn, o) {
    if (!fn) return;
    if (typeof o !== 'object' || !o) o = { capture: !!o };
    if (o.signal && o.signal.aborted) return;
    const self = this == null ? G : this;
    if (!self[LISTEN]) Object.defineProperty(self, LISTEN, { value: new Map() });
    const map = self[LISTEN];
    let list = map.get(type);
    if (!list) map.set(type, list = []);
    if (list.some((l) => l.fn === fn && l.capture === !!o.capture)) return;
    list.push({ fn, capture: !!o.capture, once: !!o.once, passive: !!o.passive });
    if (o.signal) o.signal.addEventListener('abort', () => self.removeEventListener(type, fn, o));
    if ((type === 'click' || type === 'mousedown' || type === 'pointerdown') && self instanceof Element) h.clickable(ID(self));
  }
  removeEventListener(type, fn, o) {
    const self = this == null ? G : this;
    const list = self[LISTEN] && self[LISTEN].get(type);
    if (!list) return;
    const capture = typeof o === 'object' && o ? !!o.capture : !!o;
    const i = list.findIndex((l) => l.fn === fn && l.capture === capture);
    if (i >= 0) { list[i].gone = true; self[LISTEN].set(type, list.filter((_, j) => j !== i)); }
  }
  dispatchEvent(ev) {
    const self = this == null ? G : this;
    ev.target = self;
    const path = ev[PATH] = [];
    for (let n = self; n; n = parentTarget(n, ev)) path.push(n);
    const before = G.event;
    G.event = ev;
    const call = (n, phase) => {
      if (ev[STOP]) return;
      ev.currentTarget = n; ev.eventPhase = phase;
      const root = n instanceof Node && n.getRootNode();
      ev.target = root ? retarget(self, root) : retarget(self, document);
      const list = n[LISTEN] && n[LISTEN].get(ev.type) || [];
      for (const l of list) {
        if (l.gone || (phase === 1 && !l.capture) || (phase === 3 && l.capture)) continue;
        if (l.once) n.removeEventListener(ev.type, l.fn, l.capture);
        const cancelable = ev.cancelable;
        if (l.passive) ev.cancelable = false;
        if (typeof l.fn === 'function') guard(l.fn, n, ev);
        else if (l.fn.handleEvent) guard(l.fn.handleEvent, l.fn, ev);
        ev.cancelable = cancelable;
        if (ev[STOP] === 2) return;
      }
      if (phase !== 1) {
        const f = handler(n, ev.type);
        if (f) {
          const r = n === G && ev.type === 'error' ? guard(f, n, ev.message, '', 0, 0, ev.error) : guard(f, n, ev);
          if (r === false) ev.preventDefault();
        }
      }
    };
    for (let i = path.length - 1; i > 0; i--) call(path[i], 1);
    call(self, 2);
    if (ev.bubbles) for (let i = 1; i < path.length; i++) call(path[i], 3);
    G.event = before;
    ev.currentTarget = null; ev.eventPhase = 0; ev[STOP] = 0; ev.target = self;
    return !ev.defaultPrevented;
  }
}
const retarget = (node, root) => {
  while (node instanceof Node) {
    const r = node.getRootNode();
    if (!(r instanceof ShadowRoot) || r === root || r.contains(root)) break;
    node = r.host;
  }
  return node;
};
const parentTarget = (n, ev) => {
  if (n === G) return null;
  if (n === document) return ev.type === 'load' ? null : G;
  if (n instanceof ShadowRoot) return ev.composed ? n.host : null;
  return n instanceof Node ? n.parentNode : null;
};
const handler = (n, type) => {
  const own = n[HANDLERS] && n[HANDLERS][type];
  if (own !== undefined) return typeof own === 'function' ? own : null;
  let el = n;
  if (n === G) { el = document.body; if (!el || type !== 'load') return null; } else if (n === document.body && type === 'load') return null;
  if (!(el instanceof Element)) return null;
  const code = el.getAttribute('on' + type);
  if (code == null) return null;
  const f = guard(() => new Function('event', code));
  (n[HANDLERS] || (n[HANDLERS] = {}))[type] = f || null;
  return f;
};
const EVENTS = ('abort animationend animationstart auxclick beforeinput blur cancel canplay change click close contextmenu copy cut dblclick drag dragend dragenter dragleave dragover dragstart drop ended error focus focusin focusout input invalid keydown keypress keyup load loadeddata loadedmetadata loadstart mousedown mouseenter mouseleave mousemove mouseout mouseover mouseup paste pause play playing pointercancel pointerdown pointerenter pointerleave pointermove pointerout pointerover pointerup progress reset resize scroll select selectionchange selectstart submit timeupdate toggle touchcancel touchend touchmove touchstart transitionend volumechange waiting wheel').split(' ');
const WINDOW_EVENTS = 'beforeunload hashchange languagechange message messageerror offline online pagehide pageshow popstate storage unhandledrejection rejectionhandled unload'.split(' ');
const addHandlers = (proto, names) => names.forEach((t) => Object.defineProperty(proto, 'on' + t, {
  configurable: true, enumerable: true,
  get() { return handler(this == null ? G : this, t); },
  set(f) {
    const self = this == null ? G : this;
    if (!self[HANDLERS]) Object.defineProperty(self, HANDLERS, { value: {}, writable: true });
    self[HANDLERS][t] = f;
    if (f && t === 'click' && self instanceof Element) h.clickable(ID(self));
  },
}));
expose({ EventTarget });

// -------------------------------------------------------------------- DOM
const NID = Symbol();
const cache = [];
const ID = (n) => { if (!n || n[NID] === undefined) throw new TypeError('parameter is not of type Node'); return n[NID]; };
const HTML = 'http://www.w3.org/1999/xhtml', SVG = 'http://www.w3.org/2000/svg';
let upgrading = null;
const registry = new Map();
const byClass = new Map();
const wrap = (id) => {
  if (id == null || id < 0) return null;
  let n = cache[id];
  if (n) return n;
  const type = h.type(id);
  let C = { 3: Text, 8: Comment, 9: HTMLDocument, 10: DocumentType, 11: DocumentFragment }[type];
  if (type === 1) C = h.ns(id) === HTML ? TAGS[h.tag(id)] || (h.tag(id).includes('-') ? HTMLElement : HTMLUnknownElement) : SVGElement;
  n = Object.create(C.prototype);
  n[NID] = id;
  return cache[id] = n;
};
const wrapAll = (ids) => ids.map(wrap);
class NodeList {
  item(i) { return this[i] || null; }
  forEach(f, t) { Array.prototype.forEach.call(this, f, t); }
  entries() { return Array.from(this).entries(); }
  keys() { return Array.from(this).keys(); }
  values() { return Array.from(this).values(); }
  [Symbol.iterator]() { return Array.prototype[Symbol.iterator].call(this); }
}
class HTMLCollection {
  item(i) { return this[i] || null; }
  namedItem(k) { return Array.from(this).find((e) => e.id === k || e.getAttribute('name') === k) || null; }
  [Symbol.iterator]() { return Array.prototype[Symbol.iterator].call(this); }
}
const fixed = (list, C = NodeList) => {
  const o = Object.create(C.prototype);
  list.forEach((n, i) => { o[i] = n; });
  Object.defineProperty(o, 'length', { value: list.length });
  return o;
};
// Collections re-run their query on every access, which keeps them live.
const live = (ids, C = HTMLCollection) => new Proxy(Object.create(C.prototype), {
  get(t, k, r) {
    if (k === 'length') return ids().length;
    if (typeof k === 'string' && /^\d+$/.test(k)) return wrap(ids()[k]) || undefined;
    if (k in t || typeof k === 'symbol') return Reflect.get(t, k, r);
    return C === HTMLCollection ? C.prototype.namedItem.call(r, k) || undefined : undefined;
  },
  has(t, k) { return typeof k === 'string' && /^\d+$/.test(k) ? k < ids().length : k in t || k === 'length'; },
  ownKeys: () => ids().map((_, i) => String(i)),
  getOwnPropertyDescriptor(t, k) { const v = /^\d+$/.test(String(k)) && wrap(ids()[k]); return v ? { value: v, enumerable: true, configurable: true } : undefined; },
});

// Mutation observers
const observers = new Set();
const mutated = (target, rec) => {
  if (!observers.size) return;
  for (const ob of observers) {
    for (const [node, o] of ob.targets) {
      if (node !== target && !(o.subtree && node.contains(target))) continue;
      if (!o[rec.type] || (rec.type === 'attributes' && o.attributeFilter && !o.attributeFilter.includes(rec.attributeName))) continue;
      const r = { target, addedNodes: fixed([]), removedNodes: fixed([]), previousSibling: null, nextSibling: null, attributeName: null, attributeNamespace: null, ...rec };
      if (!(o.attributeOldValue || o.characterDataOldValue)) r.oldValue = null;
      ob.queue.push(r);
      if (ob.queue.length === 1) later(() => { const q = ob.takeRecords(); if (q.length) guard(ob.fn, ob, q, ob); });
      break;
    }
  }
};
class MutationObserver {
  constructor(fn) { this.fn = fn; this.queue = []; this.targets = new Map(); }
  observe(n, o) {
    o = { ...o };
    if ((o.attributeOldValue || o.attributeFilter) && o.attributes === undefined) o.attributes = true;
    if (o.characterDataOldValue && o.characterData === undefined) o.characterData = true;
    this.targets.set(n, o); observers.add(this);
  }
  disconnect() { this.targets.clear(); this.queue = []; observers.delete(this); }
  takeRecords() { const q = this.queue; this.queue = []; return q; }
}
const fresh = new Set(); // <script> elements made by scripts, which run once inserted
const react = (node, name) => { const f = node[name]; if (typeof f === 'function') guard(f, node); };
const customsIn = (id) => registry.size ? wrapAll(h.customs(id)) : [];
const upgrade = (el) => {
  const def = registry.get(el.localName);
  if (!def || el instanceof def.C) return !!def;
  Object.setPrototypeOf(el, def.C.prototype);
  upgrading = el;
  try { new def.C(); } catch (e) { report(e); } finally { upgrading = null; }
  for (const a of def.watch) if (el.hasAttribute(a) && el.attributeChangedCallback) guard(el.attributeChangedCallback, el, a, null, el.getAttribute(a), null);
  return true;
};
const inserted = (nodes) => {
  for (const n of nodes) {
    if (!n.isConnected) continue;
    for (const c of customsIn(ID(n))) if (upgrade(c)) react(c, 'connectedCallback');
    if (fresh.size && n.nodeType === 1) {
      const list = n.localName === 'script' ? [n] : n.localName && fresh.size ? Array.from(n.querySelectorAll('script')) : [];
      list.filter((s) => fresh.delete(s)).forEach(runScript);
    }
    if (n.localName === 'link') loadSheet(n);
    if (n.localName === 'style') setTimeout(() => n.dispatchEvent(new Event('load')));
    if (n.localName === 'iframe') setTimeout(() => n.dispatchEvent(new Event('load')));
  }
};
// Stylesheets are read only to learn what they hide.
const loadSheet = (el) => {
  if (!el.relList.contains('stylesheet') || el.relList.contains('alternate') || !el.href) return;
  request({ url: el.href, method: 'GET', headers: [], kind: 'style' }).then((r) => {
    if (r.status >= 400) throw new Error();
    h.sheet(ID(el), h.decode(r.body, ''));
    el.dispatchEvent(new Event('load'));
  }).catch(() => { h.sheet(ID(el), null); el.dispatchEvent(new Event('error')); });
};
const evalIn = (el, code, url) => {
  document.currentScript = el;
  try { h.evalScript(code, url); } catch (e) { report(e); } finally { document.currentScript = null; }
};
const runScript = (el) => {
  const type = (el.getAttribute('type') || '').trim().toLowerCase();
  if (type === 'module') return h.runModule(el.src || '', el.textContent).then(() => el.dispatchEvent(new Event('load')), (e) => { report(e); el.dispatchEvent(new Event('error')); });
  if (type && !/^(text|application)\/(x-)?(java|ecma|j)script$/.test(type)) return;
  if (!el.hasAttribute('src')) return evalIn(el, el.textContent, location.href);
  request({ url: el.src, method: 'GET', headers: [], kind: 'script' }).then((r) => {
    if (r.status >= 400) throw new Error(`${el.src} returned ${r.status}`);
    evalIn(el, h.decode(r.body, ''), el.src);
    el.dispatchEvent(new Event('load'));
  }).catch((e) => { h.log('error', String(e.message)); el.dispatchEvent(new Event('error')); });
};

const toNodes = (items) => {
  const nodes = items.map((x) => x instanceof Node ? x : document.createTextNode(x));
  if (nodes.length === 1) return nodes[0];
  const f = document.createDocumentFragment();
  nodes.forEach((n) => f.appendChild(n));
  return f;
};
const insert = (parent, node, before) => {
  if (before === undefined) before = null;
  const moved = node.nodeType === 11 ? Array.from(node.childNodes) : [node];
  const old = node.nodeType !== 11 && node.parentNode;
  if (old) detached(node, () => {});
  const ok = h.insert(ID(parent), ID(node), before ? ID(before) : -1);
  if (!ok) {
    if (before && before.parentNode !== parent) throw new DOMException('The node before which the new node is to be inserted is not a child of this node.', 'NotFoundError');
    throw new DOMException('The new child element contains the parent.', 'HierarchyRequestError');
  }
  if (old) mutated(old, { type: 'childList', removedNodes: fixed([node]) });
  if (moved.length) mutated(parent, { type: 'childList', addedNodes: fixed(moved), previousSibling: moved[0].previousSibling, nextSibling: before });
  inserted(moved);
  return node;
};
const detached = (node, act) => {
  const was = registry.size && node.isConnected ? customsIn(ID(node)) : [];
  if (focused && node.contains(focused)) focused = null;
  act();
  was.forEach((c) => react(c, 'disconnectedCallback'));
};
const removeNode = (node) => {
  const p = node.parentNode;
  if (!p) return;
  const rec = { type: 'childList', removedNodes: fixed([node]), previousSibling: node.previousSibling, nextSibling: node.nextSibling };
  detached(node, () => h.remove(ID(node)));
  mutated(p, rec);
};
const replaceAll = (el, act) => {
  const old = Array.from(el.childNodes);
  const gone = registry.size && el.isConnected ? old.flatMap((n) => customsIn(ID(n))) : [];
  act();
  gone.forEach((c) => react(c, 'disconnectedCallback'));
  const now = Array.from(el.childNodes);
  if (old.length || now.length) mutated(el, { type: 'childList', addedNodes: fixed(now), removedNodes: fixed(old) });
  inserted(now);
};

class Node extends EventTarget {
  get nodeType() { return h.type(ID(this)); }
  get nodeName() { return { 1: this.tagName, 3: '#text', 8: '#comment', 9: '#document', 10: 'html', 11: '#document-fragment' }[this.nodeType]; }
  get nodeValue() { return null; }
  set nodeValue(_) {}
  get ownerDocument() { return this === document ? null : document; }
  get baseURI() { return document.baseURI; }
  get parentNode() { return wrap(h.parent(ID(this))); }
  get parentElement() { const p = this.parentNode; return p && p.nodeType === 1 ? p : null; }
  get childNodes() { const id = ID(this); return live(() => h.children(id), NodeList); }
  get firstChild() { return wrap(h.children(ID(this))[0]); }
  get lastChild() { return wrap(h.children(ID(this)).at(-1)); }
  get nextSibling() { return wrap(h.sibling(ID(this), 1)); }
  get previousSibling() { return wrap(h.sibling(ID(this), -1)); }
  get isConnected() { return this.getRootNode({ composed: true }) === document; }
  getRootNode(o) {
    let r = wrap(h.root(ID(this)));
    while (o && o.composed && r instanceof ShadowRoot) r = wrap(h.root(ID(r.host)));
    return r;
  }
  hasChildNodes() { return h.children(ID(this)).length > 0; }
  get textContent() { return h.text(ID(this)); }
  set textContent(v) { replaceAll(this, () => { h.setInner(ID(this), ''); if (v != null && v !== '') h.insert(ID(this), h.createText(String(v)), -1); }); }
  appendChild(n) { return insert(this, n, null); }
  insertBefore(n, b) { return insert(this, n, b); }
  removeChild(n) {
    if (!(n instanceof Node) || n.parentNode !== this) throw new DOMException('The node to be removed is not a child of this node.', 'NotFoundError');
    removeNode(n); return n;
  }
  replaceChild(n, old) { if (n !== old) { insert(this, n, old); this.removeChild(old); } return old; }
  cloneNode(deep) {
    const c = wrap(h.clone(ID(this), !!deep));
    if (fresh.has(this)) fresh.add(c);
    customsIn(ID(c)).forEach(upgrade);
    return c;
  }
  contains(n) { for (; n; n = n.parentNode) if (n === this) return true; return false; }
  isSameNode(n) { return n === this; }
  isEqualNode(n) { return !!n && (n === this || (n.nodeType === this.nodeType && h.outer(ID(this)) === h.outer(ID(n)))); }
  normalize() {}
  compareDocumentPosition(o) {
    if (o === this) return 0;
    if (this.contains(o)) return 20;
    if (o.contains(this)) return 10;
    const chain = (n) => { const c = []; for (; n; n = n.parentNode) c.unshift(n); return c; };
    const a = chain(this), b = chain(o);
    if (a[0] !== b[0]) return 35;
    let i = 0;
    while (a[i] === b[i]) i++;
    const kids = Array.from(a[i - 1].childNodes);
    return kids.indexOf(a[i]) < kids.indexOf(b[i]) ? 4 : 2;
  }
}
Object.entries({ ELEMENT_NODE: 1, ATTRIBUTE_NODE: 2, TEXT_NODE: 3, CDATA_SECTION_NODE: 4, PROCESSING_INSTRUCTION_NODE: 7, COMMENT_NODE: 8, DOCUMENT_NODE: 9, DOCUMENT_TYPE_NODE: 10, DOCUMENT_FRAGMENT_NODE: 11, DOCUMENT_POSITION_DISCONNECTED: 1, DOCUMENT_POSITION_PRECEDING: 2, DOCUMENT_POSITION_FOLLOWING: 4, DOCUMENT_POSITION_CONTAINS: 8, DOCUMENT_POSITION_CONTAINED_BY: 16 }).forEach(([k, v]) => { Node[k] = v; Node.prototype[k] = v; });

const ChildNode = {
  remove() { removeNode(this); },
  before(...n) { if (this.parentNode) insert(this.parentNode, toNodes(n), this); },
  after(...n) { if (this.parentNode) insert(this.parentNode, toNodes(n), this.nextSibling); },
  replaceWith(...n) { const p = this.parentNode, next = this.nextSibling; if (p) { removeNode(this); insert(p, toNodes(n), next); } },
  get nextElementSibling() { let n = this.nextSibling; while (n && n.nodeType !== 1) n = n.nextSibling; return n; },
  get previousElementSibling() { let n = this.previousSibling; while (n && n.nodeType !== 1) n = n.previousSibling; return n; },
};
const selectorError = (f) => { try { return f(); } catch (e) { throw new DOMException(e.message, 'SyntaxError'); } };
const elementIds = (id) => h.children(id).filter((c) => h.type(c) === 1);
const ParentNode = {
  get children() { const id = ID(this); return live(() => elementIds(id)); },
  get childElementCount() { return elementIds(ID(this)).length; },
  get firstElementChild() { return wrap(elementIds(ID(this))[0]); },
  get lastElementChild() { return wrap(elementIds(ID(this)).at(-1)); },
  append(...n) { insert(this, toNodes(n), null); },
  prepend(...n) { insert(this, toNodes(n), this.firstChild); },
  replaceChildren(...n) { this.textContent = ''; if (n.length) this.append(...n); },
  querySelector(s) { return selectorError(() => wrap(h.query(ID(this), String(s)))); },
  querySelectorAll(s) { return selectorError(() => fixed(wrapAll(h.queryAll(ID(this), String(s))))); },
};
const byQuery = {
  getElementsByTagName(t) { const id = ID(this); return live(() => h.queryAll(id, t === '*' ? '*' : CSS.escape(t))); },
  getElementsByTagNameNS(_, t) { return this.getElementsByTagName(t); },
  getElementsByClassName(c) { const id = ID(this), s = String(c).trim().split(/\s+/).map((x) => '.' + CSS.escape(x)).join(''); return live(() => h.queryAll(id, s)); },
};

class CharacterData extends Node {
  get data() { return h.text(ID(this)); }
  set data(v) { const oldValue = this.data; h.setData(ID(this), v == null ? '' : String(v)); mutated(this, { type: 'characterData', oldValue }); }
  get nodeValue() { return this.data; }
  set nodeValue(v) { this.data = v; }
  get textContent() { return this.data; }
  set textContent(v) { this.data = v; }
  get length() { return this.data.length; }
  appendData(s) { this.data += s; }
  substringData(a, n) { return this.data.substr(a, n); }
  deleteData(a, n) { this.replaceData(a, n, ''); }
  insertData(a, s) { this.replaceData(a, 0, s); }
  replaceData(a, n, s) { const d = this.data; this.data = d.slice(0, a) + s + d.slice(a + n); }
}
define(CharacterData.prototype, ChildNode);
class Text extends CharacterData {
  constructor(s = '') { super(); return wrap(h.createText(String(s))); }
  get wholeText() { return this.data; }
  splitText(i) { const t = document.createTextNode(this.data.slice(i)); this.data = this.data.slice(0, i); if (this.parentNode) insert(this.parentNode, t, this.nextSibling); return t; }
}
class Comment extends CharacterData { constructor(s = '') { super(); return wrap(h.createComment(String(s))); } }
class DocumentType extends Node { get name() { return 'html'; } get publicId() { return ''; } get systemId() { return ''; } }
define(DocumentType.prototype, ChildNode);
class DocumentFragment extends Node {
  constructor() { super(); if (new.target === DocumentFragment) return wrap(h.createFragment()); }
  getElementById(i) { return this.querySelector('#' + CSS.escape(i)); }
}
define(DocumentFragment.prototype, ParentNode);
class ShadowRoot extends DocumentFragment {
  get innerHTML() { return h.inner(ID(this)); }
  set innerHTML(v) { replaceAll(this, () => h.setInner(ID(this), String(v))); }
  get activeElement() { return null; }
}
// Scripts may replace this list or push to it, and may change a sheet after adding it.
const adopted = {
  get() {
    return lazy(this, 'adopted', () => {
      const root = this, sync = () => h.rules(ID(root), list.map((s) => s.cssRules.map((r) => r.cssText).join('\n')).join('\n'));
      const list = [];
      list.sync = sync;
      Object.defineProperty(list, 'sync', { enumerable: false });
      return new Proxy(list, { set(t, k, v) { t[k] = v; if (v instanceof CSSStyleSheet) v.users.add(sync); sync(); return true; } });
    });
  },
  set(v) { this.adoptedStyleSheets.splice(0, Infinity, ...v); },
};
Object.defineProperty(ShadowRoot.prototype, 'adoptedStyleSheets', adopted);

class DOMTokenList {
  constructor(el, name) { define(this, { el, name }); }
  get value() { return this.el.getAttribute(this.name) || ''; }
  set value(v) { this.el.setAttribute(this.name, v); }
  get list() { return [...new Set(this.value.split(/\s+/).filter(Boolean))]; }
  get length() { return this.list.length; }
  item(i) { return this.list[i] || null; }
  contains(c) { return this.list.includes(String(c)); }
  add(...c) { this.value = [...new Set([...this.list, ...c.map(String)])].join(' '); }
  remove(...c) { if (this.el.hasAttribute(this.name)) this.value = this.list.filter((x) => !c.includes(x)).join(' '); }
  toggle(c, force) { const on = force === undefined ? !this.contains(c) : !!force; if (on) this.add(c); else this.remove(c); return on; }
  replace(a, b) { if (!this.contains(a)) return false; this.value = this.list.map((x) => x === a ? b : x).join(' '); return true; }
  supports() { return true; }
  forEach(f, t) { this.list.forEach(f, t); }
  toString() { return this.value; }
  [Symbol.iterator]() { return this.list[Symbol.iterator](); }
}
const kebab = (s) => s.startsWith('--') ? s : s === 'cssFloat' ? 'float' : s.replace(/[A-Z]/g, (c) => '-' + c.toLowerCase()).replace(/^(webkit|moz|ms)-/, '-$1-');
class CSSStyleDeclaration {
  constructor(read, write) { define(this, { read, write }); }
  get cssText() { return this.read(); }
  set cssText(v) { this.write(String(v)); }
  parsed() {
    const m = new Map();
    for (const part of this.read().match(/(?:[^;("']|\([^)]*\)|"[^"]*"|'[^']*')+/g) || []) {
      const i = part.indexOf(':');
      if (i > 0) m.set(part.slice(0, i).trim(), part.slice(i + 1).trim());
    }
    return m;
  }
  getPropertyValue(k) { return (this.parsed().get(k) || '').replace(/\s*!important$/, ''); }
  getPropertyPriority(k) { return /!important$/.test(this.parsed().get(k) || '') ? 'important' : ''; }
  setProperty(k, v, pri) {
    const m = this.parsed();
    if (v == null || v === '') m.delete(k); else m.set(k, String(v).trim() + (pri ? ' !important' : ''));
    this.write([...m].map(([a, b]) => `${a}: ${b};`).join(' '));
  }
  removeProperty(k) { const v = this.getPropertyValue(k); this.setProperty(k, ''); return v; }
  get length() { return this.parsed().size; }
  item(i) { return [...this.parsed().keys()][i] || ''; }
}
const styleProxy = (read, write) => new Proxy(new CSSStyleDeclaration(read, write), {
  get(t, k) { if (typeof k === 'symbol' || k in t) { const v = Reflect.get(t, k, t); return typeof v === 'function' ? v.bind(t) : v; } return /^\d+$/.test(k) ? t.item(k) : t.getPropertyValue(kebab(k)); },
  set(t, k, v) { if (k === 'cssText') t.cssText = v; else t.setProperty(kebab(String(k)), v); return true; },
  has: () => true,
});
const box = (el) => {
  if (h.geometry()) return new DOMRect(...(el.isConnected && h.rect(ID(el)) || []));
  const shown = el.isConnected && !h.hidden(ID(el));
  return new DOMRect(0, 0, shown ? 100 : 0, shown ? 20 : 0);
};
class DOMRect {
  constructor(x = 0, y = 0, width = 0, height = 0) { Object.assign(this, { x, y, width, height, top: y, left: x, right: x + width, bottom: y + height }); }
  toJSON() { return { ...this }; }
}

// Kept off the object itself: `o` may be a page's Proxy around an element.
const made = new WeakMap();
const lazy = (o, k, make) => { let m = made.get(o); if (!m) made.set(o, m = {}); return m[k] || (m[k] = make()); };
class Attr { constructor(el, name) { this.ownerElement = el; this.name = this.localName = this.nodeName = name; } get value() { return this.ownerElement ? this.ownerElement.getAttribute(this.name) || '' : this.v || ''; } set value(v) { if (this.ownerElement) this.ownerElement.setAttribute(this.name, v); else this.v = v; } get nodeValue() { return this.value; } get specified() { return true; } get namespaceURI() { return null; } }

class Element extends Node {
  get localName() { return h.tag(ID(this)); }
  get namespaceURI() { return h.ns(ID(this)); }
  get prefix() { return null; }
  get tagName() { return this.namespaceURI === HTML ? this.localName.toUpperCase() : this.localName; }
  getAttribute(k) { const v = h.getAttr(ID(this), this.attrName(k)); return v === undefined ? null : v; }
  attrName(k) { k = String(k); return h.ns(ID(this)) === HTML ? k.toLowerCase() : k; }
  setAttribute(k, v) {
    k = this.attrName(k); v = String(v);
    if (!k || /[\s"'>/=]/.test(k)) throw new DOMException(`'${k}' is not a valid attribute name.`, 'InvalidCharacterError');
    const old = this.getAttribute(k);
    h.setAttr(ID(this), k, v);
    this.changed(k, old, v);
  }
  removeAttribute(k) { k = this.attrName(k); const old = this.getAttribute(k); if (old === null) return; h.delAttr(ID(this), k); this.changed(k, old, null); }
  changed(k, old, v) {
    if (k.startsWith('on') && this[HANDLERS]) delete this[HANDLERS][k.slice(2)];
    if (k === 'onclick' && v) h.clickable(ID(this));
    mutated(this, { type: 'attributes', attributeName: k, oldValue: old });
    const def = registry.get(this.localName);
    if (def && def.watch.includes(k) && this instanceof def.C && this.attributeChangedCallback) guard(this.attributeChangedCallback, this, k, old, v, null);
  }
  hasAttribute(k) { return this.getAttribute(k) !== null; }
  toggleAttribute(k, force) { const on = force === undefined ? !this.hasAttribute(k) : !!force; if (on) { if (!this.hasAttribute(k)) this.setAttribute(k, ''); } else this.removeAttribute(k); return on; }
  getAttributeNS(_, k) { return this.getAttribute(k); }
  setAttributeNS(_, k, v) { this.setAttribute(k, v); }
  removeAttributeNS(_, k) { this.removeAttribute(k); }
  hasAttributeNS(_, k) { return this.hasAttribute(k); }
  getAttributeNames() { return h.attrs(ID(this)); }
  hasAttributes() { return h.attrs(ID(this)).length > 0; }
  getAttributeNode(k) { return this.hasAttribute(k) ? new Attr(this, k) : null; }
  setAttributeNode(a) { this.setAttribute(a.name, a.value); return null; }
  removeAttributeNode(a) { this.removeAttribute(a.name); return a; }
  get attributes() {
    const names = this.getAttributeNames(), out = names.map((k) => new Attr(this, k));
    names.forEach((k, i) => { if (!(k in out)) Object.defineProperty(out, k, { value: out[i] }); });
    out.getNamedItem = (k) => this.getAttributeNode(k);
    out.item = (i) => out[i] || null;
    return out;
  }
  get id() { return this.getAttribute('id') || ''; } set id(v) { this.setAttribute('id', v); }
  get className() { return this.getAttribute('class') || ''; } set className(v) { this.setAttribute('class', v); }
  get slot() { return this.getAttribute('slot') || ''; } set slot(v) { this.setAttribute('slot', v); }
  get classList() { return lazy(this, 'class', () => new DOMTokenList(this, 'class')); }
  set classList(v) { this.className = v; }
  get innerHTML() { return h.inner(ID(this)); }
  set innerHTML(v) { replaceAll(this, () => h.setInner(ID(this), v == null ? '' : String(v))); }
  get outerHTML() { return h.outer(ID(this)); }
  set outerHTML(v) { this.replaceWith(wrap(h.fragment(ID(this.parentNode), String(v)))); }
  insertAdjacentHTML(where, html) {
    const inside = /^(after)begin$|^beforeend$/i.test(where);
    this.insertAdjacent(where, wrap(h.fragment(ID(inside ? this : this.parentNode), String(html))));
  }
  insertAdjacentElement(where, el) { this.insertAdjacent(where, el); return el; }
  insertAdjacentText(where, s) { this.insertAdjacent(where, document.createTextNode(s)); }
  insertAdjacent(where, n) {
    const w = String(where).toLowerCase();
    if (w === 'beforebegin') this.before(n); else if (w === 'afterbegin') this.prepend(n);
    else if (w === 'beforeend') this.append(n); else if (w === 'afterend') this.after(n);
    else throw new DOMException(`'${where}' is not a valid position.`, 'SyntaxError');
  }
  matches(s) { return selectorError(() => h.matches(ID(this), String(s))); }
  webkitMatchesSelector(s) { return this.matches(s); }
  closest(s) { for (let n = this; n && n.nodeType === 1; n = n.parentNode) if (n.matches(s)) return n; return null; }
  attachShadow({ mode = 'open' } = {}) {
    const id = h.attachShadow(ID(this));
    if (id == null) throw new DOMException('Shadow root cannot be created on a host which already hosts a shadow tree.', 'NotSupportedError');
    const root = Object.create(ShadowRoot.prototype);
    root[NID] = id; cache[id] = root;
    define(root, { host: this, mode });
    lazy(this, 'shadow', () => root);
    return root;
  }
  get shadowRoot() { const r = made.get(this)?.shadow; return r && r.mode === 'open' ? r : null; }
  getBoundingClientRect() { return box(this); }
  getClientRects() { const b = box(this); return b.width ? [b] : []; }
  checkVisibility() { return box(this).width > 0; }
  // Moves the window just far enough, and only if it has to.
  scrollIntoView(o) {
    if (!h.geometry()) return;
    const b = box(this), [w, t] = h.view(), [x, y] = h.scroll();
    const block = o && o.block || (o === false ? 'end' : 'start');
    const seen = b.top >= 0 && b.bottom <= t && b.left >= 0 && b.right <= w;
    if (seen && block === 'nearest') return;
    scrollWindow(b.left >= 0 && b.right <= w ? x : x + b.left, y + (block === 'center' ? b.top - (t - b.height) / 2 : block === 'end' ? b.bottom - t : block === 'nearest' && b.bottom > t ? b.bottom - t : b.top));
  }
  scrollIntoViewIfNeeded() { const b = box(this), [w, t] = h.view(); if (b.top < 0 || b.bottom > t || b.left < 0 || b.right > w) this.scrollIntoView({ block: 'center' }); }
  scroll() {} scrollTo() {} scrollBy() {}
  setPointerCapture() {} releasePointerCapture() {} hasPointerCapture() { return false; }
  animate() { const a = new EventTarget(); Object.assign(a, { finished: Promise.resolve(a), playState: 'finished', cancel() {}, play() {}, pause() {}, finish() {} }); setTimeout(() => { if (a.onfinish) a.onfinish(new Event('finish')); a.dispatchEvent(new Event('finish')); }); return a; }
  getAnimations() { return []; }
  requestFullscreen() { return Promise.reject(new TypeError('Fullscreen is not available')); }
}
const isRoot = (el) => el === document.documentElement || el === document.body;
['scrollTop', 'scrollLeft'].forEach((k, i) => Object.defineProperty(Element.prototype, k, { configurable: true, get() { return this === document.documentElement ? h.scroll()[1 - i] : 0; }, set(v) { if (this === document.documentElement) { const s = h.scroll(); s[1 - i] = Number(v) || 0; scrollWindow(...s); } } }));
['clientWidth', 'scrollWidth', 'offsetWidth'].forEach((k) => Object.defineProperty(Element.prototype, k, { get() { return isRoot(this) ? k === 'scrollWidth' && h.pageSize()?.[0] || h.view()[0] : Math.round(box(this).width); }, configurable: true }));
['clientHeight', 'scrollHeight', 'offsetHeight'].forEach((k) => Object.defineProperty(Element.prototype, k, { get() { return isRoot(this) ? k !== 'clientHeight' && h.pageSize()?.[1] || h.view()[1] : Math.round(box(this).height); }, configurable: true }));
['clientTop', 'clientLeft'].forEach((k) => Object.defineProperty(Element.prototype, k, { get: () => 0, configurable: true }));
// Every offsetParent here is the body, so offsets are positions on the page.
['offsetTop', 'offsetLeft'].forEach((k, i) => Object.defineProperty(Element.prototype, k, { get() { return h.geometry() ? Math.round((i ? box(this).x : box(this).y) + h.scroll()[1 - i]) : 0; }, configurable: true }));
define(Element.prototype, ChildNode); define(Element.prototype, ParentNode); define(Element.prototype, byQuery);

let focused = null;
class HTMLElement extends Element {
  constructor() {
    super();
    if (upgrading) { const el = upgrading; upgrading = null; return el; }
    const def = byClass.get(new.target);
    if (!def) throw new TypeError('Illegal constructor');
    const id = h.createElement(HTML, def.name);
    this[NID] = id; cache[id] = this;
  }
  get style() { return lazy(this, 'style', () => styleProxy(() => this.getAttribute('style') || '', (v) => v ? this.setAttribute('style', v) : this.removeAttribute('style'))); }
  set style(v) { this.style.cssText = v; }
  get dataset() {
    const name = (k) => 'data-' + String(k).replace(/[A-Z]/g, (c) => '-' + c.toLowerCase());
    return lazy(this, 'dataset', () => new Proxy({}, {
      get: (_, k) => { if (typeof k === 'symbol') return undefined; const v = this.getAttribute(name(k)); return v === null ? undefined : v; },
      set: (_, k, v) => { this.setAttribute(name(k), v); return true; },
      has: (_, k) => this.hasAttribute(name(k)),
      deleteProperty: (_, k) => { this.removeAttribute(name(k)); return true; },
      ownKeys: () => this.getAttributeNames().filter((k) => k.startsWith('data-')).map((k) => k.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase())),
      getOwnPropertyDescriptor: (_, k) => this.hasAttribute(name(k)) ? { value: this.getAttribute(name(k)), enumerable: true, configurable: true, writable: true } : undefined,
    }));
  }
  get innerText() { return h.innerText(ID(this)); }
  set innerText(v) { this.textContent = v; }
  get outerText() { return this.innerText; }
  get offsetParent() { return box(this).width ? document.body : null; }
  get isContentEditable() { const e = this.closest('[contenteditable]'); return !!e && e.getAttribute('contenteditable') !== 'false'; }
  get contentEditable() { return this.getAttribute('contenteditable') || 'inherit'; } set contentEditable(v) { this.setAttribute('contenteditable', v); }
  get tabIndex() { const t = this.getAttribute('tabindex'); return t !== null ? parseInt(t) || 0 : this.matches('a[href],button,input,select,textarea,summary') ? 0 : -1; }
  set tabIndex(v) { this.setAttribute('tabindex', v); }
  focus() {
    if (focused === this || !this.isConnected || this.disabled) return;
    const old = focused;
    if (old) old.blur();
    focused = this;
    this.dispatchEvent(new FocusEvent('focus', { relatedTarget: old, composed: true }));
    this.dispatchEvent(new FocusEvent('focusin', { bubbles: true, relatedTarget: old, composed: true }));
  }
  blur() {
    if (focused !== this) return;
    focused = null;
    this.dispatchEvent(new FocusEvent('blur', { composed: true }));
    this.dispatchEvent(new FocusEvent('focusout', { bubbles: true, composed: true }));
  }
  click() { if (!this.disabled) activate(this, new PointerEvent('click', { bubbles: true, cancelable: true, composed: true, view: G, detail: 1 })); }
  attachInternals() { return { setFormValue() {}, setValidity() {}, states: new Set(), shadowRoot: this.shadowRoot }; }
  showPopover() { this.removeAttribute('hidden'); } hidePopover() {}
}
addHandlers(HTMLElement.prototype, EVENTS);
class SVGElement extends Element {
  get style() { return Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'style').get.call(this); }
  get dataset() { return Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'dataset').get.call(this); }
  get className() { return { baseVal: this.getAttribute('class') || '', animVal: this.getAttribute('class') || '' }; }
  getBBox() { return new DOMRect(0, 0, 100, 20); }
  getComputedTextLength() { return 0; }
  focus() {} blur() {}
}
addHandlers(SVGElement.prototype, EVENTS);
class HTMLUnknownElement extends HTMLElement {}

const absolute = (s) => { try { return h.resolve(s, document.baseURI); } catch (_) { return s; } };
const kinds = {
  s: (k) => ({ get() { return this.getAttribute(k) || ''; }, set(v) { this.setAttribute(k, v); } }),
  b: (k) => ({ get() { return this.hasAttribute(k); }, set(v) { this.toggleAttribute(k, !!v); } }),
  n: (k) => ({ get() { return parseInt(this.getAttribute(k)) || 0; }, set(v) { this.setAttribute(k, v); } }),
  u: (k) => ({ get() { const v = this.getAttribute(k); return v === null ? '' : absolute(v); }, set(v) { this.setAttribute(k, v); } }),
};
const reflect = (C, spec) => {
  for (const item of spec.split(' ')) {
    const [kind, prop, attr] = item.split(':');
    Object.defineProperty(C.prototype, prop, { configurable: true, enumerable: true, ...kinds[kind](attr || prop.toLowerCase()) });
  }
};
reflect(HTMLElement, 's:title s:lang s:dir b:hidden s:accessKey b:inert s:role s:nonce s:popover s:inputMode');
['label', 'hidden', 'expanded', 'checked', 'selected', 'current', 'disabled', 'live', 'modal', 'pressed'].forEach((k) => reflect(Element, `s:aria${k[0].toUpperCase()}${k.slice(1)}:aria-${k}`));
const TAGS = Object.create(null);
const element = (name, tags, spec, body) => {
  const C = { [name]: class extends HTMLElement {} }[name];
  if (spec) reflect(C, spec);
  if (body) define(C.prototype, body);
  tags.split(' ').forEach((t) => { TAGS[t] = C; });
  expose({ [name]: C });
  return C;
};
'address article aside b bdi bdo cite code dd dfn dt em figcaption figure footer header hgroup i kbd main mark nav noscript rp rt ruby s samp search section small strong sub summary sup u var wbr abbr acronym center nobr noembed noframes tt big strike'.split(' ').forEach((t) => { TAGS[t] = HTMLElement; });

const urlParts = {};
['protocol', 'host', 'hostname', 'port', 'pathname', 'search', 'hash', 'origin', 'username', 'password'].forEach((k) => Object.defineProperty(urlParts, k, {
  enumerable: true,
  get() { try { return new URL(this.href)[k]; } catch (_) { return ''; } },
  set(v) { const u = new URL(this.href); u[k] = v; this.href = u.href; },
}));
const anchor = element('HTMLAnchorElement', 'a', 'u:href s:target s:rel s:download s:type s:hreflang', urlParts);
Object.defineProperty(anchor.prototype, 'text', { get() { return this.textContent; }, set(v) { this.textContent = v; } });
anchor.prototype.toString = function () { return this.href; };
element('HTMLAreaElement', 'area', 'u:href s:target s:alt', urlParts);
element('HTMLScriptElement', 'script', 'u:src s:type b:async b:defer s:charset s:crossOrigin s:integrity b:noModule', { get text() { return this.textContent; }, set text(v) { this.textContent = v; } }).supports = (t) => ['classic', 'module', 'importmap'].includes(t);
element('HTMLLinkElement', 'link', 'u:href s:rel s:type s:media s:as s:crossOrigin s:integrity b:disabled', { get sheet() { return null; }, get relList() { return new DOMTokenList(this, 'rel'); } });
class CSSStyleSheet {
  constructor() { this.cssRules = []; this.disabled = false; Object.defineProperty(this, 'users', { value: new Set() }); }
  // Frameworks add rules this way in production, so they count like written ones.
  changed() { this.users.forEach((f) => f()); if (this.ownerNode) h.rules(ID(this.ownerNode), this.cssRules.map((r) => r.cssText).join('\n')); }
  insertRule(r, i = 0) { this.cssRules.splice(i, 0, { cssText: String(r), selectorText: String(r).split('{')[0].trim() }); this.changed(); return i; }
  deleteRule(i) { this.cssRules.splice(i, 1); this.changed(); }
  addRule(s, r, i = this.cssRules.length) { this.insertRule(`${s} { ${r} }`, i); return -1; }
  replaceSync(css) { this.cssRules = [{ cssText: String(css) }]; this.changed(); }
  replace(css) { this.replaceSync(css); return Promise.resolve(this); }
  get rules() { return this.cssRules; }
}
element('HTMLStyleElement', 'style', 's:type s:media', { get sheet() { return lazy(this, 'sheet', () => Object.assign(new CSSStyleSheet(), { ownerNode: this })); } });
const img = element('HTMLImageElement', 'img', 'u:src s:alt s:srcset s:sizes s:loading s:decoding s:crossOrigin n:width n:height', { get complete() { return true; }, get naturalWidth() { return this.width || 100; }, get naturalHeight() { return this.height || 100; }, get currentSrc() { return this.src; }, decode: () => Promise.resolve() });
const imgSrc = Object.getOwnPropertyDescriptor(img.prototype, 'src');
Object.defineProperty(img.prototype, 'src', { ...imgSrc, set(v) { imgSrc.set.call(this, v); setTimeout(() => this.dispatchEvent(new Event('load'))); } });
element('HTMLIFrameElement', 'iframe', 'u:src s:name s:srcdoc s:allow s:width s:height s:loading', {
  // Frames load only when the agent opens them, so scripts get something inert to talk to.
  get contentWindow() { return this.isConnected ? lazy(this, 'window', () => Object.assign(new EventTarget(), { postMessage() {}, focus() {}, blur() {}, parent: G, top: G, closed: false, length: 0 })) : null; },
  get contentDocument() { return null; },
});
element('HTMLTemplateElement', 'template', '', { get content() { return wrap(h.template(ID(this))); } });
element('HTMLMetaElement', 'meta', 's:name s:content s:httpEquiv:http-equiv');
element('HTMLBaseElement', 'base', 's:target', { get href() { return h.base(); }, set href(v) { this.setAttribute('href', v); } });
element('HTMLTitleElement', 'title', '', { get text() { return this.textContent; }, set text(v) { this.textContent = v; } });
element('HTMLLabelElement', 'label', 's:htmlFor:for', { get control() { return this.htmlFor ? document.getElementById(this.htmlFor) : this.querySelector('input,select,textarea,button'); } });
// Nothing is drawn on a canvas, but chart libraries take the whole page down when they cannot try.
class CanvasRenderingContext2D {
  constructor(canvas) {
    Object.assign(this, { canvas, font: '10px sans-serif', fillStyle: '#000000', strokeStyle: '#000000', lineWidth: 1, globalAlpha: 1, textAlign: 'start', textBaseline: 'alphabetic', lineCap: 'butt', lineJoin: 'miter', miterLimit: 10, lineDashOffset: 0, shadowBlur: 0, shadowColor: 'rgba(0, 0, 0, 0)', shadowOffsetX: 0, shadowOffsetY: 0, globalCompositeOperation: 'source-over', imageSmoothingEnabled: true, direction: 'ltr', filter: 'none' });
  }
  measureText(s) {
    const size = parseFloat((/([\d.]+)px/.exec(this.font) || [])[1]) || 10, width = String(s).length * size * 0.5;
    return { width, actualBoundingBoxLeft: 0, actualBoundingBoxRight: width, actualBoundingBoxAscent: size * 0.75, actualBoundingBoxDescent: size * 0.2, fontBoundingBoxAscent: size * 0.9, fontBoundingBoxDescent: size * 0.2 };
  }
  createImageData(w, h) { return { width: w, height: h, data: new Uint8ClampedArray(Math.min(w * h * 4 || 0, 1 << 26)) }; }
  getImageData(x, y, w, h) { return this.createImageData(w, h); }
  createLinearGradient() { return { addColorStop() {} }; }
  getContextAttributes() { return { alpha: true, colorSpace: 'srgb', desynchronized: false, willReadFrequently: false }; }
  getTransform() { return { a: 1, b: 0, c: 0, d: 1, e: 0, f: 0 }; }
  getLineDash() { return []; }
  isPointInPath() { return false; }
  isPointInStroke() { return false; }
}
CanvasRenderingContext2D.prototype.createRadialGradient = CanvasRenderingContext2D.prototype.createConicGradient = CanvasRenderingContext2D.prototype.createLinearGradient;
CanvasRenderingContext2D.prototype.createPattern = () => ({ setTransform() {} });
'save restore scale rotate translate transform setTransform resetTransform beginPath closePath moveTo lineTo bezierCurveTo quadraticCurveTo arc arcTo ellipse rect roundRect fill stroke clip fillRect strokeRect clearRect fillText strokeText drawImage putImageData setLineDash drawFocusIfNeeded reset'.split(' ').forEach((k) => { CanvasRenderingContext2D.prototype[k] = function () {}; });
expose({ CanvasRenderingContext2D });
if (!globalThis.Path2D) expose({ Path2D: class Path2D { addPath() {} moveTo() {} lineTo() {} bezierCurveTo() {} quadraticCurveTo() {} arc() {} arcTo() {} ellipse() {} rect() {} roundRect() {} closePath() {} } });
element('HTMLCanvasElement', 'canvas', 'n:width n:height', { getContext(kind) { return kind === '2d' ? lazy(this, 'context', () => new CanvasRenderingContext2D(this)) : null; }, toDataURL: () => 'data:,', toBlob(f) { setTimeout(() => f(null)); } });
const media = { play() { return Promise.reject(new DOMException('Media playback is not available', 'NotSupportedError')); }, pause() {}, load() {}, canPlayType: () => '', get paused() { return true; } };
G.HTMLMediaElement = class HTMLMediaElement extends HTMLElement {};
element('HTMLVideoElement', 'video', 'u:src u:poster b:controls b:autoplay b:loop b:muted', media);
element('HTMLAudioElement', 'audio', 'u:src b:controls b:autoplay b:loop b:muted', media);
element('HTMLSourceElement', 'source', 'u:src s:type s:srcset s:media');
element('HTMLDetailsElement', 'details', 'b:open s:name');
element('HTMLDialogElement', 'dialog', 'b:open', { returnValue: '', show() { this.open = true; }, showModal() { this.open = true; }, close(v) { if (!this.open) return; this.open = false; if (v !== undefined) Object.defineProperty(this, 'returnValue', { value: v, configurable: true }); this.dispatchEvent(new Event('close')); } });
element('HTMLTableElement', 'table', '', { get rows() { return this.querySelectorAll('tr'); }, get tBodies() { return this.querySelectorAll(':scope > tbody'); }, get tHead() { return this.querySelector('thead'); }, insertRow(i = -1) { const b = this.querySelector('tbody') || this.appendChild(document.createElement('tbody')); return b.insertBefore(document.createElement('tr'), i < 0 ? null : b.children[i] || null); } });
element('HTMLTableRowElement', 'tr', '', { get cells() { return this.querySelectorAll(':scope > td, :scope > th'); }, get rowIndex() { return Array.from(this.closest('table').rows).indexOf(this); }, insertCell(i = -1) { return this.insertBefore(document.createElement('td'), i < 0 ? null : this.children[i] || null); } });
element('HTMLTableCellElement', 'td th', 'n:colSpan n:rowSpan s:scope');
element('HTMLTableSectionElement', 'tbody thead tfoot', '', { get rows() { return this.querySelectorAll(':scope > tr'); } });
[['HTMLDivElement', 'div'], ['HTMLSpanElement', 'span'], ['HTMLParagraphElement', 'p'], ['HTMLHeadingElement', 'h1 h2 h3 h4 h5 h6'], ['HTMLUListElement', 'ul'], ['HTMLOListElement', 'ol'], ['HTMLDListElement', 'dl'], ['HTMLBodyElement', 'body'], ['HTMLHeadElement', 'head'], ['HTMLHtmlElement', 'html'], ['HTMLBRElement', 'br'], ['HTMLHRElement', 'hr'], ['HTMLPreElement', 'pre'], ['HTMLQuoteElement', 'blockquote q'], ['HTMLPictureElement', 'picture'], ['HTMLSlotElement', 'slot'], ['HTMLTableCaptionElement', 'caption'], ['HTMLTableColElement', 'col colgroup'], ['HTMLModElement', 'ins del'], ['HTMLDataListElement', 'datalist'], ['HTMLObjectElement', 'object'], ['HTMLEmbedElement', 'embed'], ['HTMLMapElement', 'map'], ['HTMLTrackElement', 'track'], ['HTMLMenuElement', 'menu']].forEach(([n, t]) => element(n, t));
element('HTMLLIElement', 'li', 'n:value');
element('HTMLTimeElement', 'time', 's:dateTime');
element('HTMLDataElement', 'data', 's:value');
element('HTMLProgressElement', 'progress', 'n:value n:max'); element('HTMLMeterElement', 'meter', 'n:value n:max n:min');
TAGS.slot.prototype.assignedNodes = function () { const r = this.getRootNode(); return r.host ? Array.from(r.host.childNodes).filter((n) => (n.slot || '') === (this.getAttribute('name') || '')) : []; };
TAGS.slot.prototype.assignedElements = function () { return this.assignedNodes().filter((n) => n.nodeType === 1); };

// Form controls. Values and checkedness live natively so snapshots can see them.
const control = {
  get form() { const f = this.getAttribute('form'); return f ? document.getElementById(f) : this.closest('form'); },
  get labels() { const id = this.id; return fixed(Array.from(document.querySelectorAll('label')).filter((l) => l.contains(this) || (id && l.htmlFor === id))); },
  get willValidate() { return !this.disabled; },
  get validity() { const valueMissing = this.required && !(this.type === 'checkbox' || this.type === 'radio' ? this.checked : this.value); return { valid: !valueMissing && !made.get(this)?.error, valueMissing, customError: !!made.get(this)?.error }; },
  get validationMessage() { return made.get(this)?.error || (this.validity.valueMissing ? 'Please fill out this field.' : ''); },
  setCustomValidity(m) { lazy(this, 'form', () => ({})); made.get(this).error = m; },
  checkValidity() { const ok = this.disabled || this.validity.valid; if (!ok) this.dispatchEvent(new Event('invalid', { cancelable: true })); return ok; },
  reportValidity() { return this.checkValidity(); },
};
const textual = {
  get value() { return h.value(ID(this)); },
  // Setting a value puts the caret at its end.
  set value(v) { h.setValue(ID(this), v == null ? '' : String(v)); const m = made.get(this); if (m) delete m.selectionStart, delete m.selectionEnd; if (m && this.type === 'file') m.files = []; },
  select() { this.setSelectionRange(0, this.value.length); }, setSelectionRange(a, b) { this.selectionStart = a; this.selectionEnd = b; }, setRangeText(s) { this.value += s; },
  get textLength() { return this.value.length; },
};
const input = element('HTMLInputElement', 'input', 's:name s:placeholder b:disabled b:required b:readOnly b:multiple s:min s:max s:step s:pattern s:accept s:autocomplete b:autofocus s:defaultValue:value b:defaultChecked:checked u:src s:alt s:formAction n:size', {
  ...{}, get type() { return (this.getAttribute('type') || 'text').toLowerCase(); }, set type(v) { this.setAttribute('type', v); },
  get checked() { return h.checked(ID(this)); },
  set checked(v) { check(this, !!v); },
  indeterminate: false,
  get files() { return this.type === 'file' ? fixed(made.get(this)?.files || []) : null; },
  set files(v) { if (this.type === 'file' && v) { if (!made.has(this)) made.set(this, {}); made.get(this).files = Array.from(v); } },
  get valueAsNumber() { return parseFloat(this.value); }, set valueAsNumber(v) { this.value = v; },
  get valueAsDate() { return this.value ? new Date(this.value) : null; },
  get maxLength() { return parseInt(this.getAttribute('maxlength') ?? -1); }, set maxLength(v) { this.setAttribute('maxlength', v); },
  get list() { return document.getElementById(this.getAttribute('list')); },
  stepUp(n = 1) { this.value = Number(this.value) + n * (Number(this.step) || 1); }, stepDown(n = 1) { this.stepUp(-n); },
});
const area = element('HTMLTextAreaElement', 'textarea', 's:name s:placeholder b:disabled b:required b:readOnly n:rows n:cols s:autocomplete', { get type() { return 'textarea'; }, get defaultValue() { return this.textContent; }, set defaultValue(v) { this.textContent = v; } });
const button = element('HTMLButtonElement', 'button', 's:name s:value b:disabled s:formAction', { get type() { const t = (this.getAttribute('type') || '').toLowerCase(); return t === 'button' || t === 'reset' ? t : 'submit'; }, set type(v) { this.setAttribute('type', v); } });
const select = element('HTMLSelectElement', 'select', 's:name b:disabled b:required b:multiple n:size', {
  get type() { return this.multiple ? 'select-multiple' : 'select-one'; },
  get options() { const id = ID(this); const l = live(() => h.queryAll(id, 'option')); return l; },
  get length() { return this.options.length; },
  get selectedOptions() { return fixed(Array.from(this.options).filter((o) => o.selected), HTMLCollection); },
  get selectedIndex() { return Array.from(this.options).findIndex((o) => o.selected); },
  set selectedIndex(i) { Array.from(this.options).forEach((o, j) => h.setChecked(ID(o), i === j)); },
  get value() { return h.value(ID(this)); },
  set value(v) { let hit = false; for (const o of this.options) { const on = !hit && o.value === String(v); hit = hit || on; h.setChecked(ID(o), on); } },
  add(o, before = null) { this.insertBefore(o, before); }, item(i) { return this.options[i]; },
});
element('HTMLOptionElement', 'option', 'b:disabled b:defaultSelected:selected s:label', {
  get value() { return h.value(ID(this)); }, set value(v) { this.setAttribute('value', v); },
  get text() { return this.textContent.trim().replace(/\s+/g, ' '); }, set text(v) { this.textContent = v; },
  get index() { const s = this.closest('select'); return s ? Array.from(s.options).indexOf(this) : 0; },
  get selected() { const s = this.closest('select'); return s && !s.multiple ? h.selectedOption(ID(s)) === ID(this) : h.checked(ID(this)); },
  set selected(v) { const s = this.closest('select'); if (v && s && !s.multiple) for (const o of s.options) h.setChecked(ID(o), false); h.setChecked(ID(this), !!v); },
});
element('HTMLOptGroupElement', 'optgroup', 'b:disabled s:label');
element('HTMLFieldSetElement', 'fieldset', 'b:disabled s:name'); element('HTMLLegendElement', 'legend');
element('HTMLOutputElement', 'output', 's:name', { get value() { return this.textContent; }, set value(v) { this.textContent = v; } });
[input, area].forEach((C) => { define(C.prototype, textual); ['selectionStart', 'selectionEnd'].forEach((k) => Object.defineProperty(C.prototype, k, { configurable: true, get() { return made.get(this)?.[k] ?? this.value.length; }, set(v) { lazy(this, 'sel', () => ({})); made.get(this)[k] = v; } })); });
[input, area, button, select, TAGS.output, TAGS.fieldset].forEach((C) => define(C.prototype, control));
const check = (el, on) => {
  if (on && el.type === 'radio' && el.name) {
    for (const r of (el.form || document).querySelectorAll('input[type=radio]')) if (r !== el && r.name === el.name && r.form === el.form) h.setChecked(ID(r), false);
  }
  h.setChecked(ID(el), on);
};
const FIELDS = 'input,select,textarea,button,output,fieldset';
const formEl = element('HTMLFormElement', 'form', 's:name s:target s:enctype b:noValidate s:autocomplete s:acceptCharset:accept-charset', {
  get action() { const a = this.getAttribute('action'); return a ? absolute(a) : location.href; }, set action(v) { this.setAttribute('action', v); },
  get method() { const m = (this.getAttribute('method') || 'get').toLowerCase(); return ['post', 'dialog'].includes(m) ? m : 'get'; }, set method(v) { this.setAttribute('method', v); },
  get elements() { const id = this.id, own = ID(this); return live(() => { const inside = h.queryAll(own, FIELDS); return id ? inside.concat(h.queryAll(0, FIELDS).filter((e) => h.getAttr(e, 'form') === id)) : inside; }); },
  get length() { return this.elements.length; },
  checkValidity() { return Array.from(this.elements).filter((e) => e.checkValidity && !e.checkValidity()).length === 0; },
  reportValidity() { return this.checkValidity(); },
  requestSubmit(by) { submit(this, by || null); },
  submit() { send(this, null); },
  reset() { if (this.dispatchEvent(new Event('reset', { bubbles: true, cancelable: true }))) for (const e of this.elements) h.resetValue(ID(e)); },
});

const submit = (form, by) => {
  const lax = form.noValidate || (by && by.hasAttribute('formnovalidate'));
  if (!lax && !form.checkValidity()) {
    const bad = Array.from(form.elements).filter((e) => e.validity && !e.disabled && !e.validity.valid).map((e) => e.name || e.id || e.localName);
    h.log('warn', `Form not submitted: ${bad.join(', ')} must be filled in`);
    return;
  }
  if (form.dispatchEvent(new SubmitEvent('submit', { bubbles: true, cancelable: true, submitter: by }))) send(form, by);
};
const send = (form, by) => {
  const attr = (k) => by && by.hasAttribute('form' + k) ? by.getAttribute('form' + k) : null;
  const method = (attr('method') || form.method).toLowerCase();
  if (method === 'dialog') { const d = form.closest('dialog'); if (d) d.close(by ? by.value : undefined); return; }
  const url = new URL(attr('action') ? absolute(attr('action')) : form.action);
  const data = new FormData(form, by);
  const pairs = new URLSearchParams([...data].map(([k, v]) => [k, typeof v === 'string' ? v : v.name]));
  if (method === 'get') { url.search = pairs.toString(); return h.navigate(url.href, 'GET', '', null, false); }
  if ((attr('enctype') || form.enctype) === 'multipart/form-data') {
    const [bytes, type] = multipart(data);
    return h.navigate(url.href, 'POST', type, bytes, false);
  }
  h.navigate(url.href, 'POST', 'application/x-www-form-urlencoded', encode(pairs.toString()), false);
};
// Dispatch a click together with the browser's built-in response to it.
const activate = (el, ev) => {
  const box = el.closest('input[type=checkbox],input[type=radio]');
  let undo = null;
  if (box && !box.disabled) {
    const was = box.checked, peer = box.type === 'radio' && box.name && Array.from((box.form || document).querySelectorAll('input[type=radio]')).find((r) => r.checked && r.name === box.name);
    check(box, box.type === 'radio' ? true : !was);
    undo = () => { check(box, was); if (peer) check(peer, true); };
    if (box.checked === was) undo = () => {};
  }
  const proceed = el.dispatchEvent(ev);
  if (!proceed) { if (undo) undo(); return; }
  if (box) {
    if (String(undo) !== '() => {}') { box.dispatchEvent(new Event('input', { bubbles: true, composed: true })); box.dispatchEvent(new Event('change', { bubbles: true })); }
    return;
  }
  const hit = el.closest('a[href],area[href],button,input,summary,label');
  if (!hit || hit.disabled) return;
  if (hit.localName === 'a' || hit.localName === 'area') {
    if (/^javascript:/i.test(hit.getAttribute('href'))) return void guard(() => (0, eval)(decodeURIComponent(hit.getAttribute('href').slice(11))));
    if (/^(mailto|tel|sms|blob|data):/i.test(hit.href)) return;
    if (hooks.popup && hit.target === '_blank') return hooks.popup(hit.href);
    return go(hit.href, false);
  }
  if (hit.localName === 'summary') { const d = hit.parentNode; if (d.localName === 'details') { d.open = !d.open; setTimeout(() => d.dispatchEvent(new Event('toggle'))); } return; }
  if (hit.localName === 'label') { const c = hit.control; if (c && !c.contains(el) && !c.disabled) { c.focus(); c.click(); } return; }
  const form = hit.form;
  if (form && (hit.type === 'submit' || hit.type === 'image')) submit(form, hit);
  else if (form && hit.type === 'reset') form.reset();
};

// --------------------------------------------------------------- document
class Document extends Node {
  get documentElement() { return wrap(elementIds(ID(this))[0]); }
  get head() { return this.querySelector('head'); }
  get body() { return this.querySelector('body'); }
  set body(b) { this.documentElement.replaceChild(b, this.body); }
  get doctype() { return Array.from(this.childNodes).find((n) => n.nodeType === 10) || null; }
  get title() { const t = this.querySelector('title'); return t ? t.textContent.trim().replace(/\s+/g, ' ') : ''; }
  set title(v) { let t = this.querySelector('title'); if (!t) t = this.head.appendChild(this.createElement('title')); t.textContent = v; }
  get baseURI() { return h.base(); }
  get URL() { return h.url(); } get documentURI() { return h.url(); }
  get location() { return location; } set location(v) { go(v); }
  get defaultView() { return this === document ? G : null; }
  get cookie() { return h.cookie(); } set cookie(v) { h.setCookie(String(v)); }
  get domain() { return location.hostname; } get referrer() { return h.referrer(); }
  get readyState() { return ready; }
  get activeElement() { return focused || this.body; }
  hasFocus() { return true; }
  get compatMode() { return 'CSS1Compat'; } get characterSet() { return 'UTF-8'; } get charset() { return 'UTF-8'; } get contentType() { return 'text/html'; }
  get hidden() { return false; } get visibilityState() { return 'visible'; }
  get scripts() { return live(() => h.queryAll(0, 'script')); } get forms() { return live(() => h.queryAll(0, 'form')); }
  get images() { return live(() => h.queryAll(0, 'img')); } get links() { return live(() => h.queryAll(0, 'a[href]')); }
  get styleSheets() { return Array.from(this.querySelectorAll('style'), (s) => s.sheet); } get all() { return live(() => h.queryAll(0, '*')); }
  get scrollingElement() { return this.documentElement; }
  get implementation() { return { createHTMLDocument: (t = '') => new DOMParser().parseFromString(`<title>${t}</title>`, 'text/html'), createDocument: (_, name) => { const d = new DOMParser().parseFromString('', 'text/html'); if (name) d.documentElement.replaceWith(document.createElement(name)); return d; }, createDocumentType: () => document.doctype, hasFeature: () => true }; }
  createElement(tag, o) {
    tag = String(tag);
    if (!/^[A-Za-z_][^\s>/]*$/.test(tag)) throw new DOMException(`'${tag}' is not a valid name.`, 'InvalidCharacterError');
    tag = tag.toLowerCase();
    const def = registry.get(tag);
    if (def) try { return new def.C(); } catch (e) { report(e); }
    const el = wrap(h.createElement(HTML, tag));
    if (tag === 'script') fresh.add(el);
    return el;
  }
  createElementNS(ns, tag) { return ns === HTML || !ns ? this.createElement(tag) : wrap(h.createElement(ns, String(tag))); }
  createTextNode(s) { return wrap(h.createText(String(s))); }
  createComment(s) { return wrap(h.createComment(String(s))); }
  createDocumentFragment() { return wrap(h.createFragment()); }
  createAttribute(k) { return new Attr(null, k); }
  createEvent(kind) { const C = G[{ Events: 'Event', HTMLEvents: 'Event', MouseEvents: 'MouseEvent', UIEvents: 'UIEvent' }[kind] || kind] || Event; return new C(''); }
  createRange() { return new Range(); }
  createTreeWalker(root, what = 0xffffffff, filter = null) { return new TreeWalker(root, what, filter); }
  createNodeIterator(root, what, filter) { return new NodeIterator(root, what, filter); }
  getElementById(i) { return i === '' || i == null ? null : wrap(h.byId(ID(this), String(i))); }
  getElementsByName(n) { return live(() => h.queryAll(0, `[name="${String(n).replace(/["\\]/g, '\\$&')}"]`), NodeList); }
  importNode(n, deep) { return n.cloneNode(deep); }
  adoptNode(n) { removeNode(n); return n; }
  write(...s) {
    if (this.rewriting != null) { this.rewriting += s.join(''); return; }
    const f = wrap(h.fragment(ID(this.body), s.join('')));
    f.querySelectorAll('script').forEach((x) => fresh.add(x));
    const at = this.currentScript;
    if (at && at.parentNode && at.closest('body')) at.after(f); else this.body.append(f);
  }
  writeln(...s) { this.write(...s, '\n'); }
  open() { this.replaceChildren(); this.rewriting = ''; return this; }
  close() {
    if (this.rewriting == null) return;
    const doc = wrap(h.parseDocument(this.rewriting)), root = doc.firstChild;
    this.rewriting = null;
    fresh.clear();
    const scripts = Array.from(root.querySelectorAll('script'));
    this.append(root);
    scripts.forEach(runScript);
    // External scripts among these load like any other a page adds.
    setTimeout(() => { this.dispatchEvent(new Event('DOMContentLoaded', { bubbles: true })); if (hooks.load) hooks.load('DOMContentLoaded'); setTimeout(() => { G.dispatchEvent(new Event('load')); if (hooks.load) hooks.load('load'); }, 1); });
  }
  execCommand() { return false; } queryCommandSupported() { return false; }
  getSelection() { return selection; }
  elementFromPoint(x, y) { return wrap(h.at(Number(x), Number(y))[0]); } elementsFromPoint(x, y) { return wrapAll(h.at(Number(x), Number(y))); }
  exitFullscreen() { return Promise.resolve(); }
  startViewTransition(f) { const p = Promise.resolve(f && f()); return { finished: p, ready: p, updateCallbackDone: p, skipTransition() {} }; }
}
define(Document.prototype, ParentNode); define(Document.prototype, byQuery);
addHandlers(Document.prototype, [...EVENTS, 'readystatechange', 'visibilitychange', 'DOMContentLoaded']);
class HTMLDocument extends Document {}
Object.defineProperty(Document.prototype, 'adoptedStyleSheets', adopted);
Document.prototype.fonts = Object.assign(new EventTarget(), { ready: Promise.resolve(), load: () => Promise.resolve([]), check: () => true, add() {} });
let ready = 'loading';

class TreeWalker {
  constructor(root, what, filter) { this.root = this.currentNode = root; this.whatToShow = what ?? 0xffffffff; this.filter = filter; }
  accepts(n) {
    if (!(this.whatToShow & (1 << (n.nodeType - 1)))) return 3;
    const f = this.filter; return !f ? 1 : typeof f === 'function' ? f(n) : f.acceptNode(n);
  }
  nextNode() {
    let n = this.currentNode, skip = false;
    for (;;) {
      let next = !skip && n.firstChild;
      while (!next && n !== this.root) { next = n.nextSibling; if (!next) n = n.parentNode; if (!n) return null; }
      if (!next) return null;
      n = next;
      const a = this.accepts(n);
      if (a === 1) return this.currentNode = n;
      skip = a === 2;
    }
  }
  parentNode() { const p = this.currentNode !== this.root && this.currentNode.parentNode; return p ? this.currentNode = p : null; }
  firstChild() { for (let n = this.currentNode.firstChild; n; n = n.nextSibling) if (this.accepts(n) === 1) return this.currentNode = n; return null; }
  nextSibling() { for (let n = this.currentNode.nextSibling; n; n = n.nextSibling) if (this.accepts(n) === 1) return this.currentNode = n; return null; }
}
// Unlike a walker, an iterator keeps its place when the page removes the node it is on:
// sanitizers do that, and would otherwise stop halfway.
class NodeIterator {
  constructor(root, what, filter) { this.root = root; this.walker = new TreeWalker(root, what, filter); this.whatToShow = this.walker.whatToShow; this.filter = filter; this.seen = []; this.at = 0; }
  get referenceNode() { return this.seen[this.at - 1] || this.root; }
  nextNode() {
    const inside = (n) => this.root.contains(n);
    if (this.at < this.seen.length && inside(this.seen[this.at])) return this.seen[this.at++];
    this.seen.length = this.at;
    let n;
    if (!this.seen.length) n = this.walker.accepts(this.root) === 1 ? this.root : this.walker.nextNode();
    else {
      while (this.seen.length && !inside(this.seen.at(-1))) this.seen.pop();
      this.walker.currentNode = this.seen.at(-1) || this.root;
      n = this.walker.nextNode();
    }
    if (n) this.seen.push(n);
    this.at = this.seen.length;
    return n;
  }
  previousNode() { return this.at > 0 ? this.seen[--this.at] : null; }
  detach() {}
}
class Range {
  constructor() { this.startContainer = this.endContainer = document; this.startOffset = this.endOffset = 0; this.collapsed = true; this.commonAncestorContainer = document; }
  setStart(n, o) { this.startContainer = this.commonAncestorContainer = n; this.startOffset = o; }
  setEnd(n, o) { this.endContainer = n; this.endOffset = o; }
  selectNode(n) { this.setStart(n.parentNode, 0); this.node = n; } selectNodeContents(n) { this.setStart(n, 0); this.setEnd(n, n.childNodes.length); this.collapsed = !n.hasChildNodes(); }
  setStartBefore(n) { this.setStart(n.parentNode, 0); } setEndAfter(n) { this.setEnd(n.parentNode, 0); }
  collapse() {} detach() {} cloneRange() { return Object.assign(new Range(), this); }
  createContextualFragment(html) { const f = wrap(h.fragment(ID(document.body), String(html))); f.querySelectorAll('script').forEach((x) => fresh.add(x)); return f; }
  // To the nearest element: positions within a line of text are not tracked.
  getBoundingClientRect() { const n = this.node || this.startContainer; const el = n.nodeType === 1 ? n : n.parentElement; return el ? box(el) : new DOMRect(); }
  getClientRects() { const b = this.getBoundingClientRect(); return b.width ? [b] : []; }
  toString() { return ''; }
}
const selection = { range: null, get rangeCount() { return this.range ? 1 : 0; }, get isCollapsed() { return !this.range || !!this.range.collapsed; }, anchorNode: null, focusNode: null, type: 'None', removeAllRanges() { this.range = null; }, empty() { this.range = null; }, addRange(r) { this.range = r; }, selectAllChildren(n) { this.range = new Range(); this.range.selectNodeContents(n); }, getRangeAt() { return this.range || new Range(); }, collapse() { this.range = null; }, toString: () => '' };
class DOMParser {
  parseFromString(s, type) {
    const root = wrap(h.parseDocument(String(s)));
    const doc = Object.create(HTMLDocument.prototype);
    doc[NID] = ID(root); cache[ID(root)] = doc;
    return doc;
  }
}
class XMLSerializer { serializeToString(n) { return h.outer(ID(n)); } }

class SVGAnimatedString { get [Symbol.toStringTag]() { return 'SVGAnimatedString'; } }
expose({ SVGAnimatedString, Node, NodeList, HTMLCollection, MutationObserver, CharacterData, Text, Comment, DocumentType, DocumentFragment, ShadowRoot, DOMTokenList, CSSStyleDeclaration, CSSStyleSheet, Attr, Element, HTMLElement, SVGElement, SVGSVGElement: SVGElement, HTMLUnknownElement, Document, HTMLDocument, TreeWalker, NodeIterator, Range, DOMParser, XMLSerializer, DOMRect, DOMRectReadOnly: DOMRect,
  NodeFilter: { FILTER_ACCEPT: 1, FILTER_REJECT: 2, FILTER_SKIP: 3, SHOW_ALL: 0xffffffff, SHOW_ELEMENT: 1, SHOW_TEXT: 4, SHOW_COMMENT: 128 } });
expose({ document: wrap(0) });
const document = G.document;
Object.defineProperty(document, 'currentScript', { value: null, writable: true });
expose({
  Image: function Image(w, hh) { const i = document.createElement('img'); if (w) i.width = w; if (hh) i.height = hh; return i; },
  Audio: function Audio(src) { const a = document.createElement('audio'); if (src) a.src = src; return a; },
  Option: function Option(t, v, d, s) { const o = document.createElement('option'); if (t !== undefined) o.text = t; if (v !== undefined) o.value = v; o.defaultSelected = !!d; if (s) o.selected = true; return o; },
});
G.Image.prototype = img.prototype;

const waiting = new Map();
expose({ customElements: {
  define(name, C, o) {
    if (registry.has(name)) throw new DOMException(`'${name}' has already been defined`, 'NotSupportedError');
    const def = { name, C, watch: Array.from(C.observedAttributes || []) };
    registry.set(name, def); byClass.set(C, def);
    for (const el of wrapAll(h.customs(0))) if (el.localName === name && upgrade(el)) react(el, 'connectedCallback');
    const w = waiting.get(name); if (w) { w.resolve(C); waiting.delete(name); }
  },
  get(name) { const d = registry.get(name); return d && d.C; },
  getName(C) { const d = byClass.get(C); return d ? d.name : null; },
  whenDefined(name) {
    if (registry.has(name)) return Promise.resolve(registry.get(name).C);
    if (!waiting.has(name)) { let resolve; const p = new Promise((r) => { resolve = r; }); waiting.set(name, { p, resolve }); }
    return waiting.get(name).p;
  },
  upgrade(n) { customsIn(ID(n)).forEach(upgrade); },
} });

// ------------------------------------------------------------------- URLs
class URLSearchParams {
  constructor(init = '') {
    const list = [];
    Object.defineProperty(this, 'list', { value: list }); Object.defineProperty(this, 'owner', { value: null, writable: true });
    const dec = (s) => { s = s.replace(/\+/g, ' '); try { return decodeURIComponent(s); } catch (_) { return s; } };
    if (init && typeof init === 'object') { for (const [k, v] of init[Symbol.iterator] ? init : Object.entries(init)) list.push([String(k), String(v)]); } else for (const p of String(init).replace(/^\?/, '').split('&')) if (p) { const i = p.indexOf('='); list.push(i < 0 ? [dec(p), ''] : [dec(p.slice(0, i)), dec(p.slice(i + 1))]); }
  }
  sync() { if (this.owner) this.owner.search = this.toString(); }
  get size() { return this.list.length; }
  get(k) { const e = this.list.find((x) => x[0] === String(k)); return e ? e[1] : null; }
  getAll(k) { return this.list.filter((x) => x[0] === String(k)).map((x) => x[1]); }
  has(k) { return this.list.some((x) => x[0] === String(k)); }
  append(k, v) { this.list.push([String(k), String(v)]); this.sync(); }
  set(k, v) { const e = this.list.find((x) => x[0] === String(k)); if (!e) return this.append(k, v); e[1] = String(v); const keep = this.list.filter((x) => x === e || x[0] !== e[0]); this.list.splice(0, Infinity, ...keep); this.sync(); }
  delete(k) { const keep = this.list.filter((x) => x[0] !== String(k)); this.list.splice(0, Infinity, ...keep); this.sync(); }
  sort() { this.list.sort((a, b) => a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0); this.sync(); }
  forEach(f, t) { this.list.forEach(([k, v]) => f.call(t, v, k, this)); }
  keys() { return this.list.map((x) => x[0])[Symbol.iterator](); }
  values() { return this.list.map((x) => x[1])[Symbol.iterator](); }
  entries() { return this.list.map((x) => [...x])[Symbol.iterator](); }
  [Symbol.iterator]() { return this.entries(); }
  toString() { const e = (s) => encodeURIComponent(s).replace(/%20/g, '+').replace(/[!'()~]/g, (c) => '%' + c.charCodeAt(0).toString(16).toUpperCase()); return this.list.map(([k, v]) => `${e(k)}=${e(v)}`).join('&'); }
}
const PARTS = Symbol();
class URL {
  constructor(u, base) {
    let p;
    try { p = h.parseUrl(String(u), base === undefined ? '' : String(base)); } catch (e) { throw new TypeError(`Invalid URL: ${u}`); }
    Object.defineProperty(this, PARTS, { value: JSON.parse(p), writable: true });
  }
  static canParse(u, b) { try { new URL(u, b); return true; } catch (_) { return false; } }
  static parse(u, b) { try { return new URL(u, b); } catch (_) { return null; } }
  static createObjectURL() { return `blob:${location.origin}/${crypto.randomUUID()}`; }
  static revokeObjectURL() {}
  get searchParams() { return lazy(this, 'params', () => { const s = new URLSearchParams(this.search); s.owner = this; return s; }); }
  toString() { return this.href; } toJSON() { return this.href; }
}
['href', 'protocol', 'host', 'hostname', 'port', 'pathname', 'search', 'hash', 'origin', 'username', 'password'].forEach((k) => Object.defineProperty(URL.prototype, k, {
  enumerable: true, configurable: true,
  get() { return this[PARTS][k]; },
  set: k === 'origin' ? undefined : function (v) {
    try { this[PARTS] = JSON.parse(k === 'href' ? h.parseUrl(String(v), '') : h.setUrl(this[PARTS].href, k, String(v))); } catch (e) { if (k === 'href') throw new TypeError(`Invalid URL: ${v}`); }
  },
}));
expose({ URL, URLSearchParams, webkitURL: URL });

const go = (to, replace) => {
  const url = absolute(String(to));
  const old = h.url();
  if (/^javascript:/i.test(url)) return void (0, eval)(decodeURIComponent(url.slice(11)));
  if (url.split('#')[0] === old.split('#')[0] && url.includes('#')) {
    if (url === old) return;
    h.pushUrl(url, !!replace); states.set(url, null);
    setTimeout(() => { G.dispatchEvent(new PopStateEvent('popstate', { state: null })); G.dispatchEvent(new HashChangeEvent('hashchange', { oldURL: old, newURL: url })); });
    return;
  }
  h.navigate(url, 'GET', '', null, !!replace);
};
const location = {};
['protocol', 'host', 'hostname', 'port', 'pathname', 'search', 'hash', 'href', 'origin'].forEach((k) => Object.defineProperty(location, k, {
  enumerable: true,
  get: () => new URL(h.url())[k],
  set: k === 'origin' ? undefined : (v) => { if (k === 'href') return go(v); const u = new URL(h.url()); u[k] = v; go(u.href); },
}));
define(location, { assign: (u) => go(u), replace: (u) => go(u, true), reload: () => h.navigate(h.url(), 'GET', '', null, true), toString: () => h.url(), ancestorOrigins: [] });
Object.defineProperty(G, 'location', { get: () => location, set: (v) => go(v) });
const states = new Map();
let state = null;
const pushState = (replace) => (s, _t, u) => {
  if (u != null) {
    const url = new URL(absolute(String(u)));
    if (url.origin !== location.origin) throw new DOMException('A history state object with that URL cannot be created in a document with this origin.', 'SecurityError');
    h.pushUrl(url.href, replace);
  } else if (!replace) h.pushUrl(h.url(), false);
  state = s === undefined ? null : structuredClone(s);
  states.set(h.historyIndex(), state);
};
const history = {
  get length() { return h.historyLength(); }, get state() { return state; }, scrollRestoration: 'auto',
  pushState: pushState(false), replaceState: pushState(true),
  go(n = 0) { if (n) setTimeout(() => h.traverse(n)); else location.reload(); }, back() { this.go(-1); }, forward() { this.go(1); },
};
class History {}
Object.setPrototypeOf(history, History.prototype);
expose({ history, History });

// ---------------------------------------------------------------- storage
class Storage {
  constructor(area) {
    Object.defineProperty(this, 'area', { value: area, configurable: true });
    return new Proxy(this, {
      get: (t, k) => { if (typeof k === 'symbol' || k in Storage.prototype) { const v = Reflect.get(t, k, t); return typeof v === 'function' ? v.bind(t) : v; } return h.storageGet(area, k); },
      set: (t, k, v) => { t.setItem(k, v); return true; },
      deleteProperty: (t, k) => { t.removeItem(k); return true; },
      has: (t, k) => k in Storage.prototype || h.storageGet(area, String(k)) !== undefined,
      ownKeys: () => h.storageKeys(area),
      getOwnPropertyDescriptor: (_, k) => { const value = typeof k === 'string' ? h.storageGet(area, k) : undefined; return value === undefined ? undefined : { value, enumerable: true, configurable: true, writable: true }; },
    });
  }
  get length() { return h.storageKeys(this.area).length; }
  key(i) { return h.storageKeys(this.area)[i] ?? null; }
  getItem(k) { return h.storageGet(this.area, String(k)) ?? null; }
  setItem(k, v) { h.storageSet(this.area, String(k), String(v)); }
  removeItem(k) { h.storageDel(this.area, String(k)); }
  clear() { h.storageKeys(this.area).forEach((k) => this.removeItem(k)); }
}
expose({ Storage, localStorage: new Storage('local'), sessionStorage: new Storage('session') });

// ------------------------------------------------------- bytes and network
const encode = (s) => new Uint8Array(h.encode(String(s)));
const bytesOf = (v) => v instanceof ArrayBuffer ? new Uint8Array(v) : ArrayBuffer.isView(v) ? new Uint8Array(v.buffer, v.byteOffset, v.byteLength) : encode(v);
const join = (parts) => {
  const all = parts.map((p) => p instanceof Blob ? p[PARTS] : bytesOf(p));
  const out = new Uint8Array(all.reduce((n, a) => n + a.length, 0));
  let at = 0;
  for (const a of all) { out.set(a, at); at += a.length; }
  return out;
};
class TextEncoder { get encoding() { return 'utf-8'; } encode(s = '') { return encode(s); } encodeInto(s, out) { const b = encode(s).subarray(0, out.length); out.set(b); return { read: s.length, written: b.length }; } }
class TextDecoder { constructor(label = 'utf-8') { this.encoding = String(label).toLowerCase(); } decode(b) { return b === undefined ? '' : h.decode(bytesOf(b).slice().buffer, this.encoding); } }
class Blob {
  constructor(parts = [], o = {}) { Object.defineProperty(this, PARTS, { value: join(Array.from(parts)) }); this.type = o.type || ''; }
  get size() { return this[PARTS].length; }
  text() { return Promise.resolve(h.decode(this[PARTS].slice().buffer, '')); }
  arrayBuffer() { return Promise.resolve(this[PARTS].slice().buffer); }
  slice(a, b, type = '') { return new Blob([this[PARTS].slice(a, b)], { type }); }
}
class File extends Blob { constructor(p, name, o = {}) { super(p, o); this.name = String(name); this.lastModified = o.lastModified || Date.now(); } }
class DataTransfer {
  constructor() {
    const files = [], data = new Map();
    const items = { get length() { return files.length + data.size; }, add(v, type) { if (v instanceof File) files.push(v); else data.set(type, String(v)); }, clear() { files.length = 0; data.clear(); } };
    Object.defineProperty(this, 'files', { get: () => fixed(files.slice()) });
    Object.assign(this, { items, dropEffect: 'none', effectAllowed: 'all', getData: (t) => data.get(t) || '', setData: (t, v) => { data.set(t, String(v)); }, clearData: () => data.clear(), setDragImage() {} });
  }
  get types() { return this.files.length ? ['Files'] : []; }
}
class FileReader extends EventTarget {
  read(b, f) { b.arrayBuffer().then((buf) => { this.result = f(buf); this.readyState = 2; this.dispatchEvent(new ProgressEvent('load')); this.dispatchEvent(new ProgressEvent('loadend')); }); }
  readAsText(b) { this.read(b, (x) => h.decode(x, '')); }
  readAsArrayBuffer(b) { this.read(b, (x) => x); }
  readAsDataURL(b) { this.read(b, (x) => `data:${b.type || 'application/octet-stream'};base64,${h.btoa(x)}`); }
}
addHandlers(FileReader.prototype, ['load', 'loadend', 'error']);
class FormData {
  constructor(form, by) {
    Object.defineProperty(this, 'list', { value: [] });
    if (!form) return;
    for (const e of form.elements) {
      if (!e.name || e.disabled || e.closest('fieldset[disabled]')) continue;
      if (e.localName === 'select') { for (const o of e.options) if (o.selected && !o.disabled) this.append(e.name, o.value); } else if (e.localName === 'button' || ['submit', 'image', 'reset', 'button'].includes(e.type)) { if (e === by) this.append(e.name, e.value); } else if (e.type === 'checkbox' || e.type === 'radio') { if (e.checked) this.append(e.name, e.value); } else if (e.type === 'file') this.append(e.name, new File([], '')); else if (e.value !== undefined) this.append(e.name, e.value);
    }
    form.dispatchEvent(Object.assign(new Event('formdata', { bubbles: true }), { formData: this }));
  }
  append(k, v, name) { this.list.push([String(k), v instanceof Blob ? (v instanceof File && !name ? v : new File([v], name || 'blob', { type: v.type })) : String(v)]); }
  set(k, v, n) { this.delete(k); this.append(k, v, n); }
  delete(k) { const keep = this.list.filter((e) => e[0] !== k); this.list.splice(0, Infinity, ...keep); }
  get(k) { const e = this.list.find((x) => x[0] === k); return e ? e[1] : null; }
  getAll(k) { return this.list.filter((x) => x[0] === k).map((x) => x[1]); }
  has(k) { return this.list.some((x) => x[0] === k); }
  forEach(f, t) { this.list.forEach(([k, v]) => f.call(t, v, k, this)); }
  keys() { return this.list.map((x) => x[0])[Symbol.iterator](); } values() { return this.list.map((x) => x[1])[Symbol.iterator](); }
  entries() { return this.list.map((x) => [...x])[Symbol.iterator](); } [Symbol.iterator]() { return this.entries(); }
}
const multipart = (data) => {
  const edge = '----netrai' + Array.from({ length: 4 }, () => Math.random().toString(36).slice(2, 8)).join('');
  const q = (s) => s.replace(/"/g, '%22').replace(/\r?\n/g, '%0D%0A');
  const parts = [];
  for (const [k, v] of data) parts.push(`--${edge}\r\nContent-Disposition: form-data; name="${q(k)}"`, ...(typeof v === 'string' ? ['\r\n\r\n', v] : [`; filename="${q(v.name)}"\r\nContent-Type: ${v.type || 'application/octet-stream'}\r\n\r\n`, v]), '\r\n');
  parts.push(`--${edge}--\r\n`);
  return [join(parts), `multipart/form-data; boundary=${edge}`];
};
class Headers {
  constructor(init) { Object.defineProperty(this, 'map', { value: new Map() }); if (init) for (const [k, v] of init[Symbol.iterator] ? init : Object.entries(init)) this.append(k, v); }
  append(k, v) { k = String(k).toLowerCase(); this.map.set(k, this.map.has(k) ? `${this.map.get(k)}, ${v}` : String(v).trim()); }
  set(k, v) { this.map.set(String(k).toLowerCase(), String(v).trim()); }
  get(k) { return this.map.get(String(k).toLowerCase()) ?? null; }
  has(k) { return this.map.has(String(k).toLowerCase()); }
  delete(k) { this.map.delete(String(k).toLowerCase()); }
  getSetCookie() { return []; }
  forEach(f, t) { this.map.forEach((v, k) => f.call(t, v, k, this)); }
  entries() { return [...this.map].sort((a, b) => a[0] < b[0] ? -1 : 1)[Symbol.iterator](); }
  keys() { return [...this.map.keys()][Symbol.iterator](); } values() { return [...this.map.values()][Symbol.iterator](); }
  [Symbol.iterator]() { return this.entries(); }
}
class AbortSignal extends EventTarget {
  constructor() { super(); this.aborted = false; this.reason = undefined; }
  throwIfAborted() { if (this.aborted) throw this.reason; }
  static abort(r) { const c = new AbortController(); c.abort(r); return c.signal; }
  static timeout(ms) { const c = new AbortController(); setTimeout(() => c.abort(new DOMException('The operation timed out.', 'TimeoutError')), ms); return c.signal; }
  static any(list) { const c = new AbortController(); for (const s of list) { if (s.aborted) c.abort(s.reason); else s.addEventListener('abort', () => c.abort(s.reason)); } return c.signal; }
}
addHandlers(AbortSignal.prototype, ['abort']);
class AbortController {
  constructor() { this.signal = new AbortSignal(); }
  abort(reason = new DOMException('The operation was aborted.', 'AbortError')) { const s = this.signal; if (s.aborted) return; s.aborted = true; s.reason = reason; s.dispatchEvent(new Event('abort')); }
}
// Request bodies: [bytes, default content type]
const payload = (b) => {
  if (b == null) return [new Uint8Array(0), null];
  if (b instanceof URLSearchParams) return [encode(b), 'application/x-www-form-urlencoded;charset=UTF-8'];
  if (b instanceof FormData) return multipart(b);
  if (b instanceof Blob) return [b[PARTS], b.type || null];
  if (b instanceof ArrayBuffer || ArrayBuffer.isView(b)) return [bytesOf(b), null];
  return [encode(b), 'text/plain;charset=UTF-8'];
};
const inflight = new Map();
let nextRequest = 1;
const request = (r) => new Promise((resolve, reject) => {
  const id = nextRequest++;
  inflight.set(id, { resolve, reject });
  h.fetch(id, r.kind || 'fetch', r.method, r.url, r.headers.flat(), r.body || new Uint8Array(0), `${r.mode || 'cors'} ${r.credentials || 'same-origin'}`);
});
class Body {
  take() { if (this.bodyUsed) return Promise.reject(new TypeError('body stream already read')); this.bodyUsed = true; return Promise.resolve(this[PARTS]); }
  text() { return this.take().then((b) => h.decode(b.slice().buffer, '')); }
  json() { return this.text().then(JSON.parse); }
  arrayBuffer() { return this.take().then((b) => b.slice().buffer); }
  bytes() { return this.take().then((b) => b.slice()); }
  blob() { return this.take().then((b) => new Blob([b], { type: this.headers.get('content-type') || '' })); }
  formData() { return this.text().then((t) => { const f = new FormData(); new URLSearchParams(t).forEach((v, k) => f.append(k, v)); return f; }); }
  get body() {
    if (this[PARTS] == null) return null;
    let sent = false;
    const read = () => { if (sent) return Promise.resolve({ done: true, value: undefined }); sent = true; return this.take().then((value) => value.length ? { done: false, value } : { done: true, value: undefined }); };
    return { getReader: () => ({ read, cancel: () => Promise.resolve(), releaseLock() {}, closed: Promise.resolve() }), cancel: () => Promise.resolve(), locked: false, [Symbol.asyncIterator]() { return { next: read, return: () => Promise.resolve({ done: true }) }; } };
  }
}
class Request extends Body {
  constructor(input, o = {}) {
    super();
    const from = input instanceof Request ? input : null;
    this.url = from ? from.url : new URL(String(input), document.baseURI).href;
    this.method = String(o.method || (from ? from.method : 'GET')).replace(/^(get|post|put|delete|head|options|patch)$/i, (m) => m.toUpperCase());
    this.headers = new Headers(o.headers || (from ? from.headers : undefined));
    this.mode = o.mode || (from ? from.mode : 'cors');
    this.credentials = o.credentials || (from ? from.credentials : 'same-origin');
    this.cache = o.cache || 'default'; this.redirect = o.redirect || 'follow'; this.referrer = 'about:client';
    this.signal = o.signal || (from ? from.signal : new AbortSignal());
    this.bodyUsed = false;
    if (o.body != null && /^(GET|HEAD)$/.test(this.method)) throw new TypeError('Request with GET/HEAD method cannot have body.');
    const [bytes, type] = o.body != null ? payload(o.body) : [from ? from[PARTS] : new Uint8Array(0), null];
    Object.defineProperty(this, PARTS, { value: bytes });
    if (type && !this.headers.has('content-type')) this.headers.set('content-type', type);
  }
  clone() { return new Request(this); }
}
class Response extends Body {
  constructor(body = null, o = {}) {
    super();
    const [bytes, type] = payload(body);
    Object.defineProperty(this, PARTS, { value: bytes });
    this.status = o.status ?? 200; this.statusText = o.statusText || ''; this.headers = new Headers(o.headers);
    if (type && !this.headers.has('content-type')) this.headers.set('content-type', type);
    this.url = o.url || ''; this.redirected = !!o.redirected; this.type = o.type || 'default'; this.bodyUsed = false;
  }
  get ok() { return this.status >= 200 && this.status < 300; }
  clone() { return new Response(this[PARTS], this); }
  static json(v, o = {}) { return new Response(JSON.stringify(v), { ...o, headers: { 'content-type': 'application/json', ...o.headers } }); }
  static error() { return new Response(null, { status: 0, type: 'error' }); }
}
const pairs = (list) => { const out = []; for (let i = 0; i < list.length; i += 2) out.push([list[i], list[i + 1]]); return out.filter(([k]) => !/^set-cookie2?$/i.test(k)); };
const fetch = async (input, o) => {
  const r = new Request(input, o);
  r.signal.throwIfAborted();
  if (/^data:/i.test(r.url)) { const [, meta, data] = /^data:([^,]*),(.*)$/s.exec(r.url); const b64 = /;base64$/i.test(meta); return new Response(b64 ? h.atob(data) : decodeURIComponent(data), { headers: { 'content-type': meta.replace(/;base64$/i, '') || 'text/plain' } }); }
  const aborted = new Promise((_, no) => r.signal.addEventListener('abort', () => no(r.signal.reason)));
  let res;
  try { res = await Promise.race([request({ url: r.url, method: r.method, headers: [...r.headers], body: r[PARTS], mode: r.mode, credentials: r.credentials }), aborted]); } catch (e) { if (r.signal.aborted) throw r.signal.reason; h.log('error', `fetch: ${e.message}`); throw new TypeError('Failed to fetch'); }
  return new Response(res.body, { status: res.status, headers: pairs(res.headers), url: res.url, redirected: res.redirected, type: res.status ? 'basic' : 'opaque' });
};
class XMLHttpRequestEventTarget extends EventTarget {}
addHandlers(XMLHttpRequestEventTarget.prototype, ['load', 'loadstart', 'loadend', 'error', 'abort', 'timeout', 'progress']);
class XMLHttpRequest extends XMLHttpRequestEventTarget {
  constructor() { super(); this.readyState = 0; this.status = 0; this.statusText = ''; this.responseType = ''; this.timeout = 0; this.withCredentials = false; this.responseURL = ''; this.upload = new XMLHttpRequestEventTarget(); }
  open(method, url, async = true) { Object.assign(this, { status: 0, sent: false }); this[PARTS] = { method: String(method).toUpperCase(), url: new URL(String(url), document.baseURI).href, async, headers: new Headers(), reply: null }; this.step(1); }
  setRequestHeader(k, v) { this[PARTS].headers.append(k, v); }
  overrideMimeType() {}
  step(n) { this.readyState = n; this.dispatchEvent(new Event('readystatechange')); }
  finish(kind) { this.step(4); this.dispatchEvent(new ProgressEvent(kind)); this.dispatchEvent(new ProgressEvent('loadend')); }
  accept(r) { this[PARTS].reply = r; this.status = r.status; this.responseURL = r.url; }
  send(body) {
    const p = this[PARTS], [bytes, type] = payload(body);
    if (type && !p.headers.has('content-type')) p.headers.set('content-type', type);
    const r = { url: p.url, method: p.method, headers: [...p.headers], body: bytes, credentials: this.withCredentials ? 'include' : 'same-origin' };
    if (!p.async) { const x = h.fetchSync(r.method, r.url, r.headers.flat(), r.body, r.credentials); this.accept(x); return this.finish('load'); }
    this.dispatchEvent(new ProgressEvent('loadstart'));
    let over = false;
    if (this.timeout) setTimeout(() => { if (!over) { over = true; this.finish('timeout'); } }, this.timeout);
    p.cancel = () => { if (!over) { over = true; this.finish('abort'); } };
    request(r).then((x) => { if (over) return; over = true; this.accept(x); this.step(2); this.step(3); this.finish('load'); }, (e) => { if (over) return; over = true; h.log('error', `XMLHttpRequest: ${e.message}`); this.finish('error'); });
  }
  abort() { const p = this[PARTS]; if (p && p.cancel) p.cancel(); }
  get responseText() { const r = this[PARTS] && this[PARTS].reply; return r ? h.decode(r.body, '') : ''; }
  get response() {
    const r = this[PARTS] && this[PARTS].reply;
    if (!r) return this.responseType && this.responseType !== 'text' ? null : '';
    switch (this.responseType) {
      case 'json': try { return JSON.parse(this.responseText); } catch (_) { return null; }
      case 'arraybuffer': return r.body;
      case 'blob': return new Blob([r.body], { type: this.getResponseHeader('content-type') || '' });
      case 'document': return new DOMParser().parseFromString(this.responseText, 'text/html');
      default: return this.responseText;
    }
  }
  get responseXML() { return null; }
  getResponseHeader(k) { const r = this[PARTS] && this[PARTS].reply; return r ? new Headers(pairs(r.headers)).get(k) : null; }
  getAllResponseHeaders() { const r = this[PARTS] && this[PARTS].reply; return r ? pairs(r.headers).map(([k, v]) => `${k.toLowerCase()}: ${v}\r\n`).join('') : ''; }
}
addHandlers(XMLHttpRequest.prototype, ['readystatechange']);
['UNSENT', 'OPENED', 'HEADERS_RECEIVED', 'LOADING', 'DONE'].forEach((k, i) => { XMLHttpRequest[k] = i; XMLHttpRequest.prototype[k] = i; });
// Live sockets are not supported: report a clean failure so pages can fall back.
const refused = (name) => {
  const C = { [name]: class extends EventTarget {
    constructor(url) { super(); this.url = String(url); this.readyState = 0; h.log('warn', `${name} is not supported: ${url}`); setTimeout(() => { this.readyState = 3; this.dispatchEvent(new Event('error')); this.dispatchEvent(new G.CloseEvent('close')); }); }
    send() { throw new DOMException('Still in CONNECTING state.', 'InvalidStateError'); } close() { this.readyState = 3; }
  } }[name];
  ['CONNECTING', 'OPEN', 'CLOSING', 'CLOSED'].forEach((k, i) => { C[k] = i; });
  addHandlers(C.prototype, ['open', 'message', 'error', 'close']);
  expose({ [name]: C });
};
refused('WebSocket'); refused('EventSource');
expose({ TextEncoder, TextDecoder, Blob, File, DataTransfer, FileReader, FormData, Headers, AbortSignal, AbortController, Request, Response, fetch, XMLHttpRequest, XMLHttpRequestEventTarget,
  btoa(s) { s = String(s); const b = new Uint8Array(s.length); for (let i = 0; i < s.length; i++) { const c = s.charCodeAt(i); if (c > 255) throw new DOMException('The string contains characters outside of the Latin1 range.', 'InvalidCharacterError'); b[i] = c; } return h.btoa(b.buffer); },
  atob(s) { let out = ''; try { for (const c of new Uint8Array(h.atob(String(s).replace(/\s/g, '')))) out += String.fromCharCode(c); } catch (_) { throw new DOMException('The string to be decoded is not correctly encoded.', 'InvalidCharacterError'); } return out; } });

// ----------------------------------------------------------- odds and ends
const clone = (v, seen) => {
  if (typeof v === 'function' || typeof v === 'symbol') throw new DOMException(`${String(v)} could not be cloned.`, 'DataCloneError');
  if (v === null || typeof v !== 'object') return v;
  if (seen.has(v)) return seen.get(v);
  const keep = (x) => { seen.set(v, x); return x; };
  if (v instanceof RealDate) return keep(new RealDate(v.getTime()));
  if (v instanceof RegExp) return keep(new RegExp(v.source, v.flags));
  if (v instanceof ArrayBuffer) return keep(v.slice(0));
  if (ArrayBuffer.isView(v)) return keep(v.slice ? v.slice() : new DataView(v.buffer.slice(0)));
  if (v instanceof Map) { const m = keep(new Map()); v.forEach((x, k) => m.set(clone(k, seen), clone(x, seen))); return m; }
  if (v instanceof Set) { const s = keep(new Set()); v.forEach((x) => s.add(clone(x, seen))); return s; }
  if (v instanceof Error) return keep(Object.assign(new v.constructor(v.message), { stack: v.stack }));
  if (v instanceof Blob) return keep(v);
  if (v instanceof Node) throw new DOMException('Node could not be cloned.', 'DataCloneError');
  const out = keep(Array.isArray(v) ? [] : {});
  for (const k of Object.keys(v)) out[k] = clone(v[k], seen);
  return out;
};
class MessagePort extends EventTarget {
  postMessage(data) { const to = this.other; data = structuredClone(data); setTimeout(() => to.dispatchEvent(new MessageEvent('message', { data }))); }
  start() {} close() {}
}
addHandlers(MessagePort.prototype, ['message']);
class MessageChannel { constructor() { this.port1 = new MessagePort(); this.port2 = new MessagePort(); define(this.port1, { other: this.port2 }); define(this.port2, { other: this.port1 }); } }
class BroadcastChannel extends EventTarget { constructor(name) { super(); this.name = name; } postMessage() {} close() {} }
const seen = (extra) => class {
  constructor(fn) { this.fn = fn; this.root = null; this.rootMargin = ''; this.thresholds = [0]; }
  observe(target) { setTimeout(() => guard(this.fn, this, [{ target, contentRect: box(target), ...extra(target) }], this)); }
  unobserve() {} disconnect() {} takeRecords() { return []; }
};
// With no viewport, everything counts as on screen, which also triggers lazy loading.
class IntersectionObserverEntry { get intersectionRatio() { return 1; } get isIntersecting() { return true; } }
class ResizeObserverEntry {}
const Everywhere = seen((t) => ({ isIntersecting: true, intersectionRatio: 1, boundingClientRect: box(t), intersectionRect: box(t), rootBounds: null, time: performance.now() }));
// A client that scrolls about is told what is really on screen.
const sights = new Set();
class IntersectionObserver extends Everywhere {
  constructor(fn, o = {}) {
    super(fn);
    this.rootMargin = o.rootMargin || '0px';
    this.thresholds = [].concat(o.threshold ?? 0);
    Object.defineProperty(this, 'watched', { value: new Map() });
  }
  observe(target) {
    if (!hooks.console) return super.observe(target);
    this.watched.set(target, undefined);
    sights.add(this);
    setTimeout(() => this.look());
  }
  unobserve(target) { this.watched.delete(target); }
  disconnect() { this.watched.clear(); sights.delete(this); }
  look() {
    const [w, height] = h.view(), m = this.rootMargin.trim().split(/\s+/);
    const by = (i, of) => { const s = m[i] ?? m[i - 2] ?? m[0]; return s.endsWith('%') ? parseFloat(s) * of / 100 : parseFloat(s) || 0; };
    const root = new DOMRect(-by(3, w), -by(0, height), w + by(1, w) + by(3, w), height + by(0, height) + by(2, height));
    const list = [];
    for (const [target, before] of this.watched) {
      const b = box(target);
      const x = Math.max(b.left, root.left), y = Math.max(b.top, root.top), right = Math.min(b.right, root.right), bottom = Math.min(b.bottom, root.bottom);
      const on = target.isConnected && right >= x && bottom >= y && (b.width || b.height || !!h.rect(ID(target)));
      const area = b.width * b.height, ratio = on ? (area ? Math.min(1, (right - x) * (bottom - y) / area) : 1) : 0;
      const now = on ? 1 + this.thresholds.filter((t) => t > 0 && ratio >= t).length : 0;
      if (now === before) continue;
      this.watched.set(target, now);
      list.push({ target, isIntersecting: !!on, intersectionRatio: ratio, boundingClientRect: b, intersectionRect: on ? new DOMRect(x, y, right - x, bottom - y) : new DOMRect(), rootBounds: root, time: performance.now() });
    }
    if (list.length) guard(this.fn, this, list, this);
  }
}
const look = () => sights.forEach((o) => o.look());
const ResizeObserver = seen((t) => { const s = [{ inlineSize: 100, blockSize: 20 }]; return { borderBoxSize: s, contentBoxSize: s }; });
class PerformanceObserver { observe() {} disconnect() {} takeRecords() { return []; } }
PerformanceObserver.supportedEntryTypes = [];
const performance = Object.assign(new EventTarget(), { timeOrigin: origin0, now: () => h.now() - origin0, mark: (name) => ({ name, startTime: h.now() - origin0 }), measure: (name) => ({ name, duration: 0 }), clearMarks() {}, clearMeasures() {}, getEntries: () => [], getEntriesByType: () => [], getEntriesByName: () => [], toJSON: () => ({}), timing: { navigationStart: origin0 }, navigation: { type: 0 } });
const print = (v, depth = 0) => {
  if (typeof v === 'string') return depth ? JSON.stringify(v) : v;
  if (v instanceof Error) return `${v.name}: ${v.message}${String(v.stack || '').split('\n').slice(0, 4).map((l) => '\n' + l).join('').trimEnd()}`;
  if (v instanceof Node) return v.nodeType === 1 ? h.outer(ID(v)).slice(0, 300) : v.nodeName;
  if (typeof v === 'function') return `[function ${v.name}]`;
  if (v && typeof v === 'object') { try { return JSON.stringify(v).slice(0, 2000); } catch (_) { return String(v); } }
  return String(v);
};
const console = {};
['log', 'info', 'warn', 'error', 'debug'].forEach((k) => { console[k] = (...a) => { if (hooks.console) hooks.console(k, a); h.log(k, a.map((x) => print(x)).join(' ')); }; });
['trace', 'group', 'groupCollapsed', 'groupEnd', 'time', 'timeEnd', 'timeLog', 'count', 'table', 'dir', 'clear', 'profile', 'profileEnd'].forEach((k) => { console[k] = () => {}; });
console.assert = (ok, ...a) => { if (!ok) console.error('Assertion failed:', ...a); };
const crypto = {
  getRandomValues(a) { new Uint8Array(a.buffer, a.byteOffset, a.byteLength).set(new Uint8Array(h.random(a.byteLength))); return a; },
  randomUUID() { const b = crypto.getRandomValues(new Uint8Array(16)); b[6] = b[6] & 15 | 64; b[8] = b[8] & 63 | 128; const x = Array.from(b, (n) => n.toString(16).padStart(2, '0')).join(''); return [x.slice(0, 8), x.slice(8, 12), x.slice(12, 16), x.slice(16, 20), x.slice(20)].join('-'); },
};
const navigator = { userAgent: h.userAgent(), appName: 'Netscape', appVersion: '5.0', product: 'Gecko', platform: 'Netrai', vendor: '', language: 'en-US', languages: ['en-US', 'en'], onLine: true, cookieEnabled: true, hardwareConcurrency: 4, maxTouchPoints: 0, webdriver: true, doNotTrack: null, plugins: [], mimeTypes: [], sendBeacon(u, b) { fetch(u, { method: 'POST', body: b, mode: 'no-cors' }).catch(() => {}); return true; }, clipboard: { writeText: () => Promise.resolve(), readText: () => Promise.resolve('') }, permissions: { query: () => Promise.resolve({ state: 'denied', addEventListener() {} }) } };
const CSS = { supports: () => true, escape: (s) => String(s).replace(/^-?\d|[^\w\u0080-\uffff-]/g, (c, i) => i === 0 && /\d/.test(c) ? c.replace(/\d/, (d) => `\\3${d} `) : '\\' + c) };
const computed = (el) => {
  const id = ID(el), read = (k) => h.css(id, k) || '';
  const own = { getPropertyValue: (k) => read(String(k)), getPropertyPriority: () => '', length: 0, item: () => '', cssText: '' };
  return new Proxy(own, { get: (t, k) => k in t || typeof k === 'symbol' ? t[k] : read(kebab(k)), set: () => true });
};
const scrollWindow = (x, y) => {
  const was = h.scroll().join();
  h.scrollTo(Number(x) || 0, Number(y) || 0);
  if (h.scroll().join() !== was) setTimeout(() => { document.dispatchEvent(new Event('scroll', { bubbles: true })); look(); });
};
const scrollArgs = (x, y) => typeof x === 'object' && x ? [x.left, x.top] : [x, y];
const scroll = (...a) => { const [x, y] = scrollArgs(...a), s = h.scroll(); scrollWindow(x ?? s[0], y ?? s[1]); };
expose({
  get innerWidth() { return h.view()[0]; }, get innerHeight() { return h.view()[1]; }, get outerWidth() { return h.view()[0]; }, get outerHeight() { return h.view()[1]; }, get devicePixelRatio() { return h.view()[2]; },
  get scrollX() { return h.scroll()[0]; }, get scrollY() { return h.scroll()[1]; }, get pageXOffset() { return h.scroll()[0]; }, get pageYOffset() { return h.scroll()[1]; },
  scroll, scrollTo: scroll, scrollBy(...a) { const [x, y] = scrollArgs(...a), s = h.scroll(); scrollWindow(s[0] + (Number(x) || 0), s[1] + (Number(y) || 0)); },
  structuredClone: (v) => clone(v, new Map()), MessagePort, MessageChannel, BroadcastChannel, IntersectionObserverEntry, ResizeObserverEntry, IntersectionObserver, ResizeObserver, PerformanceObserver, performance, console, crypto, navigator, CSS,
  visualViewport: Object.assign(Object.create(new EventTarget(), {
    width: { get: () => h.view()[0] }, height: { get: () => h.view()[1] }, pageLeft: { get: () => h.scroll()[0] }, pageTop: { get: () => h.scroll()[1] },
  }), { offsetLeft: 0, offsetTop: 0, scale: 1, onresize: null, onscroll: null }),
  matchMedia: (media) => Object.assign(new EventTarget(), { media, matches: h.media(String(media)), addListener() {}, removeListener() {}, onchange: null }),
  getComputedStyle: (el) => h.geometry() ? computed(el) : styleProxy(() => { const own = el.getAttribute('style') || ''; return h.hidden(ID(el)) ? 'display: none; ' + own : 'display: block; visibility: visible; opacity: 1; position: static; ' + own; }, () => {}),
  getSelection: () => selection,
  screenX: 0, screenY: 0,
  screen: { get width() { return h.view()[0]; }, get height() { return h.view()[1]; }, get availWidth() { return h.view()[0]; }, get availHeight() { return h.view()[1]; }, colorDepth: 24, pixelDepth: 24, orientation: { type: 'landscape-primary', angle: 0, addEventListener() {} } },
  focus() {}, blur() {}, stop() {}, print() {},
  alert(m) { if (h.ask('alert', String(m ?? ''), '') === undefined) h.log('dialog', `alert: ${m}`); },
  confirm(m) { const said = h.ask('confirm', String(m ?? ''), ''); if (said !== undefined) return said !== null; const yes = h.accept(); h.log('dialog', `confirm: ${m} (answered ${yes ? 'OK' : 'Cancel'})`); return yes; },
  prompt(m, d = '') { const said = h.ask('prompt', String(m ?? ''), String(d)); if (said !== undefined) return said; const v = h.accept() ? String(d) : null; h.log('dialog', `prompt: ${m} (answered ${v === null ? 'Cancel' : JSON.stringify(v)})`); return v; },
  open(u) { if (hooks.popup) hooks.popup(u ? absolute(String(u)) : 'about:blank'); else if (u) go(u); return null; }, close() {},
  postMessage(data) { data = structuredClone(data); setTimeout(() => G.dispatchEvent(new MessageEvent('message', { data, origin: location.origin, source: G }))); },
  reportError: report, origin: location.origin, isSecureContext: location.protocol === 'https:', name: '', closed: false, opener: null, frameElement: null, length: 0, event: undefined,
});
if (typeof Intl === 'undefined') {
  // The engine ships without Intl; cover the uses that would otherwise crash pages.
  const base = { resolvedOptions: () => ({ locale: 'en-US', timeZone: 'UTC' }) };
  const group = (n, o = {}) => {
    const max = o.maximumFractionDigits ?? Math.max(o.minimumFractionDigits ?? 0, o.style === 'currency' ? 2 : o.style === 'percent' ? 0 : 3);
    const min = o.minimumFractionDigits ?? (o.style === 'currency' ? Math.min(2, max) : 0);
    let s = Math.abs(o.style === 'percent' ? n * 100 : n).toFixed(max);
    if (s.includes('.')) while (s.endsWith('0') && s.split('.')[1].length > min) s = s.slice(0, -1);
    s = s.replace(/\.$/, '');
    if (o.useGrouping !== false) s = s.replace(/^\d+/, (d) => d.replace(/\B(?=(\d{3})+$)/g, ','));
    const sign = { USD: '$', EUR: '€', GBP: '£', JPY: '¥', INR: '₹' }[o.currency] || (o.currency ? o.currency + ' ' : '');
    return (n < 0 ? '-' : '') + (o.style === 'currency' ? sign : '') + s + (o.style === 'percent' ? '%' : '');
  };
  const make = (f) => { const C = function (l, o) { const self = { ...base, format: (v, w) => f(v, o || {}, w), formatToParts: (v) => [{ type: 'literal', value: f(v, o || {}) }] }; return self; }; C.supportedLocalesOf = () => ['en-US']; return C; };
  const WEEKDAYS = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];
  const MONTHS = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'];
  const pad = (n, how) => how === '2-digit' ? String(n % 100).padStart(2, '0') : String(n);
  // American English in UTC, as [type, text] pairs.
  const dateParts = (v, o, fallback = 'date') => {
    const d = v === undefined ? new Date() : new Date(v);
    if (isNaN(d)) throw new RangeError('Invalid time value');
    const styles = { full: { weekday: 'long', month: 'long' }, long: { month: 'long' }, medium: { month: 'short' }, short: { month: 'numeric', year: '2-digit' } };
    if (o.dateStyle) o = { ...o, year: 'numeric', day: 'numeric', ...styles[o.dateStyle] };
    if (o.timeStyle) o = { ...o, hour: 'numeric', minute: '2-digit', second: o.timeStyle === 'short' ? undefined : '2-digit', timeZoneName: /full|long/.test(o.timeStyle) ? 'short' : undefined };
    if (!['weekday', 'year', 'month', 'day', 'hour', 'minute', 'second'].some((k) => o[k])) {
      if (fallback !== 'time') o = { ...o, year: 'numeric', month: 'numeric', day: 'numeric' };
      if (fallback !== 'date') o = { ...o, hour: 'numeric', minute: '2-digit', second: '2-digit' };
    }
    const out = [], lit = (s) => out.length && out.push(['literal', s]);
    const words = /long|short|narrow/.test(o.month), cut = (s, how) => how === 'long' ? s : s.slice(0, how === 'narrow' ? 1 : 3);
    if (o.weekday) out.push(['weekday', cut(WEEKDAYS[d.getUTCDay()], o.weekday)]);
    if (o.month) { lit(', '); out.push(['month', words ? cut(MONTHS[d.getUTCMonth()], o.month) : pad(d.getUTCMonth() + 1, o.month)]); }
    if (o.day) { lit(o.month ? words ? ' ' : '/' : ' '); out.push(['day', pad(d.getUTCDate(), o.day)]); }
    if (o.year) { lit(!words ? '/' : o.day ? ', ' : ' '); out.push(['year', pad(d.getUTCFullYear(), o.year)]); }
    if (o.hour || o.minute || o.second) {
      const h24 = o.hour12 === false || o.hourCycle === 'h23', hours = d.getUTCHours();
      lit(', ');
      if (o.hour) out.push(['hour', pad(h24 ? hours : hours % 12 || 12, h24 ? '2-digit' : o.hour)]);
      if (o.minute) { if (o.hour) lit(':'); out.push(['minute', pad(d.getUTCMinutes(), '2-digit')]); }
      if (o.second) { if (o.hour || o.minute) lit(':'); out.push(['second', pad(d.getUTCSeconds(), '2-digit')]); }
      if (o.hour && !h24) { lit(' '); out.push(['dayPeriod', hours < 12 ? 'AM' : 'PM']); }
      if (o.timeZoneName) { lit(' '); out.push(['timeZoneName', 'UTC']); }
    }
    return out;
  };
  const date = (v, o, fallback) => dateParts(v, o || {}, fallback).map((p) => p[1]).join('');
  const DateTimeFormat = function (l, o = {}) {
    return { resolvedOptions: () => ({ ...base.resolvedOptions(), calendar: 'gregory', numberingSystem: 'latn', ...o, timeZone: 'UTC' }), format: (v) => date(v, o),
      formatToParts: (v) => dateParts(v, o).map(([type, value]) => ({ type, value })), formatRange: (a, b) => `${date(a, o)} – ${date(b, o)}` };
  };
  DateTimeFormat.supportedLocalesOf = () => ['en-US'];
  const compare = (a, b) => { const x = String(a).toLowerCase(), y = String(b).toLowerCase(); return x < y ? -1 : x > y ? 1 : a < b ? 1 : a > b ? -1 : 0; };
  expose({ Intl: {
    NumberFormat: make((v, o) => group(Number(v), o)), DateTimeFormat,
    RelativeTimeFormat: make((v, _, u) => v < 0 ? `${-v} ${String(u).replace(/s$/, '')}${v === -1 ? '' : 's'} ago` : `in ${v} ${String(u).replace(/s$/, '')}${v === 1 ? '' : 's'}`),
    ListFormat: make((v) => [...v].join(', ')),
    PluralRules: function () { return { ...base, select: (n) => n === 1 ? 'one' : 'other' }; },
    Collator: function () { return { ...base, compare }; },
  } });
  define(Number.prototype, { toLocaleString(_, o) { return group(Number(this), o); } });
  define(Date.prototype, { toLocaleDateString(_, o) { return date(this, o); }, toLocaleTimeString(_, o) { return date(this, o, 'time'); }, toLocaleString(_, o) { return date(this, o, 'both'); } });
}
const windowProto = Object.create(EventTarget.prototype);
define(windowProto, { constructor: function Window() {} });
Object.setPrototypeOf(G, windowProto);
// Elements with an id are reachable as globals, unless something else has the name.
for (const id of h.ids()) if (!(id in G)) Object.defineProperty(windowProto, id, {
  configurable: true,
  get: () => document.getElementById(id) || undefined,
  set: (value) => Object.defineProperty(G, id, { value, writable: true, configurable: true, enumerable: true }),
});
addHandlers(G, [...EVENTS, ...WINDOW_EVENTS]);
['addEventListener', 'removeEventListener', 'dispatchEvent'].forEach((k) => expose({ [k]: EventTarget.prototype[k].bind(G) }));
expose({ window: G, self: G, top: G, parent: G, frames: G, Window: G.constructor });

// ----------------------------------------------------- hooks for the host
const user = (o) => ({ bubbles: true, cancelable: true, composed: true, view: G, ...o });
const press = (el, key) => {
  const code = { Enter: 13, Escape: 27, Tab: 9, Backspace: 8, ArrowUp: 38, ArrowDown: 40, ArrowLeft: 37, ArrowRight: 39, ' ': 32 }[key] || (key.length === 1 ? key.toUpperCase().charCodeAt(0) : 0);
  const o = user({ key, code: key.length === 1 && /[a-z]/i.test(key) ? 'Key' + key.toUpperCase() : key === ' ' ? 'Space' : key, keyCode: code, which: code });
  let ok = el.dispatchEvent(new KeyboardEvent('keydown', o));
  if (ok && (key.length === 1 || key === 'Enter')) ok = el.dispatchEvent(new KeyboardEvent('keypress', o));
  if (ok) {
    const typing = el.matches('textarea,input:not([type=checkbox]):not([type=radio]):not([type=submit]):not([type=button])');
    if (key === 'Enter' && el.localName === 'input' && el.form) { const by = Array.from(el.form.elements).find((e) => e.type === 'submit' && !e.disabled); if (by) by.click(); else submit(el.form, null); } else if (typing && key === 'Enter' && el.localName === 'textarea') type(el, el.value + '\n', '\n');
    else if (typing && key.length === 1) type(el, el.value + key, key); else if (typing && key === 'Backspace') type(el, el.value.slice(0, -1), null);
    else if (!typing && (key === 'Enter' || key === ' ') && el.matches('a[href],button,summary,input')) el.click();
  }
  el.dispatchEvent(new KeyboardEvent('keyup', o));
};
const type = (el, value, data, inputType = 'insertText') => {
  if (!el.dispatchEvent(new InputEvent('beforeinput', user({ data, inputType })))) return;
  if (el.isContentEditable && !('value' in el)) el.textContent = value; else {
    // Go through the prototype setter: frameworks shadow `value` on the instance.
    Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), 'value').set.call(el, value);
  }
  el.dispatchEvent(new InputEvent('input', user({ cancelable: false, data, inputType })));
};
return {
  // Switch on the client's half of the DevTools protocol.
  attach(source) { this.cdp = (0, eval)(source)({ h, G, ID, wrap, type, activate, user, made, selection, hooks, File, HTML }); },
  styles() { document.querySelectorAll('link').forEach(loadSheet); },
  tick() { const t = due(); if (!t || t.at > h.peek()) return false; if (t.every) t.at = h.peek() + t.every; else timers.delete(t.id); guard(t.fn, G, ...t.args); return true; },
  next() { const t = due(); return t ? t.at : -1; },
  later() { const t = [...timers.values()].filter((t) => !t.every && t.ms >= 1000).map((t) => t.at - h.peek()); return t.length ? Math.min(...t) : -1; },
  fetched(id, r, err) { const p = inflight.get(id); if (!p) return; inflight.delete(id); if (r) p.resolve(r); else p.reject(new Error(err)); },
  run(id, code, url) { evalIn(wrap(id), code, url); },
  loaded(id, ok) { wrap(id).dispatchEvent(new Event(ok ? 'load' : 'error')); },
  report,
  ready(s) {
    ready = s;
    if (hooks.load) setTimeout(() => hooks.load(s === 'complete' ? 'load' : 'DOMContentLoaded'));
    document.dispatchEvent(new Event('readystatechange'));
    if (s === 'interactive') document.dispatchEvent(new Event('DOMContentLoaded', { bubbles: true }));
    if (s === 'complete') { G.dispatchEvent(new Event('load')); G.dispatchEvent(new G.PageTransitionEvent('pageshow')); }
  },
  popstate(index) { state = states.get(index) ?? null; G.dispatchEvent(new PopStateEvent('popstate', { state })); },
  click(id) {
    const el = wrap(id), down = user({ button: 0, buttons: 1, detail: 1 }), up = user({ button: 0, detail: 1 });
    if (el.disabled) throw new Error('that control is disabled');
    el.dispatchEvent(new PointerEvent('pointerover', up)); el.dispatchEvent(new MouseEvent('mouseover', up)); el.dispatchEvent(new MouseEvent('mouseenter', { ...up, bubbles: false }));
    el.dispatchEvent(new PointerEvent('pointerdown', down));
    if (el.dispatchEvent(new MouseEvent('mousedown', down))) { const f = el.closest('a[href],button,input,select,textarea,summary,[tabindex],[contenteditable]'); if (f && f.focus) f.focus(); }
    el.dispatchEvent(new PointerEvent('pointerup', up)); el.dispatchEvent(new MouseEvent('mouseup', up));
    if (el.localName !== 'option') return activate(el, new PointerEvent('click', up));
    el.selected = true; const s = el.closest('select'); s.dispatchEvent(new Event('input', { bubbles: true })); s.dispatchEvent(new Event('change', { bubbles: true }));
  },
  fill(id, value) {
    const el = wrap(id);
    if (el.disabled || el.readOnly) throw new Error('that field is not editable');
    if (el.focus) el.focus();
    if (el.localName === 'select') {
      const o = Array.from(el.options).find((x) => x.value === value) || Array.from(el.options).find((x) => x.text.toLowerCase() === value.trim().toLowerCase());
      if (!o) throw new Error(`no option ${JSON.stringify(value)}; choose from ${Array.from(el.options, (x) => JSON.stringify(x.text)).join(', ')}`);
      o.selected = true;
      el.dispatchEvent(new Event('input', { bubbles: true }));
    } else if (el.type === 'checkbox' || el.type === 'radio') {
      const want = !/^(false|off|no|0|)$/i.test(value);
      if (el.checked !== want) el.click();
      return;
    } else if (el.matches('input,textarea') || el.isContentEditable) type(el, value, value);
    else throw new Error('that element does not take text');
    el.dispatchEvent(new Event('change', { bubbles: true }));
  },
  press(id, key) { const el = id < 0 ? document.activeElement : wrap(id); if (id >= 0 && el.focus) el.focus(); press(el, key); },
  show(v) { if (typeof v === 'string') return v; if (v instanceof Node) return v.nodeType === 1 ? v.outerHTML : v.textContent; if (v instanceof NodeList) v = Array.from(v, (n) => n.outerHTML); if (typeof v === 'function') return String(v); if (v instanceof Error) return `${v.name}: ${v.message}`; const s = JSON.stringify(v, null, 2); return s === undefined ? String(v) : s; },
};
})
