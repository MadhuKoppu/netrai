// The page's half of the Chrome DevTools Protocol: values, handles and input.
// Receives the internals of prelude.js; returns the function that serves requests.
(function (internals) {
'use strict';
const { h, G, ID, wrap, type, activate, user, made, selection, hooks, File, HTML } = internals;
const run = (0, eval);
const { stringify, parse } = JSON;
const held = new Map();
let nextHandle = 1;
let main = 1; // the page's own context
let settings = { serial: 0, bindings: [] };

const fail = (message, code = -32000) => Object.assign(new Error(message), { code });
const hold = (v) => { const id = `${settings.serial}.${nextHandle++}`; held.set(id, v); return id; };
const get = (id) => { if (!held.has(id)) throw fail('Could not find object with given id'); return held.get(id); };

const TAGS = { Array: 'array', RegExp: 'regexp', Date: 'date', Map: 'map', Set: 'set', WeakMap: 'weakmap', WeakSet: 'weakset', Promise: 'promise', ArrayBuffer: 'arraybuffer', DataView: 'dataview' };
const kind = (v) => {
  if (v instanceof G.Node) return 'node';
  if (v instanceof Error) return 'error';
  if (Array.isArray(v) || v instanceof G.NodeList || v instanceof G.HTMLCollection) return 'array';
  if (ArrayBuffer.isView(v) && !(v instanceof DataView)) return 'typedarray';
  return TAGS[Object.prototype.toString.call(v).slice(8, -1)];
};
const describe = (v, sub) => {
  if (sub === 'error') return `${v.name}: ${v.message}${v.stack ? '\n' + String(v.stack).trimEnd() : ''}`;
  if (sub === 'node' && v.nodeType === 1) return v.localName + (v.id ? '#' + v.id : '') + Array.from(v.classList, (c) => '.' + c).join('');
  if (sub === 'array' || sub === 'typedarray') return `${v.constructor && v.constructor.name || 'Array'}(${v.length})`;
  if (sub === 'regexp' || sub === 'date') return String(v);
  return v.constructor && v.constructor.name || 'Object';
};
const plain = (v) => { const s = stringify(v); return s === undefined ? undefined : parse(s); };
const remote = (v, byValue) => {
  const t = typeof v;
  if (v === null) return { type: 'object', subtype: 'null', value: null };
  if (t === 'undefined') return { type: t };
  if (t === 'string' || t === 'boolean') return { type: t, value: v };
  if (t === 'number') {
    if (Object.is(v, -0) || !Number.isFinite(v)) return { type: t, unserializableValue: Object.is(v, -0) ? '-0' : String(v), description: String(v) };
    return { type: t, value: v, description: String(v) };
  }
  if (t === 'bigint') return { type: t, unserializableValue: `${v}n`, description: `${v}n` };
  if (byValue) return { type: t === 'function' ? t : 'object', value: t === 'symbol' ? undefined : plain(v) };
  if (t === 'symbol') return { type: t, description: String(v), objectId: hold(v) };
  if (t === 'function') return { type: t, className: 'Function', description: String(v), objectId: hold(v) };
  const subtype = kind(v);
  let className = 'Object', description = 'Object';
  try { className = v.constructor && v.constructor.name || 'Object'; description = describe(v, subtype); } catch (_) {}
  return { type: 'object', ...(subtype && { subtype }), className, description, objectId: hold(v) };
};
const thrown = (e) => ({ exceptionId: nextHandle++, text: 'Uncaught', lineNumber: 0, columnNumber: 0, exception: remote(e) });
const SPECIAL = { Infinity, '-Infinity': -Infinity, NaN, '-0': -0 };
const argument = (a) => {
  if ('objectId' in a) return get(a.objectId);
  if (a.unserializableValue === undefined) return a.value;
  return a.unserializableValue in SPECIAL ? SPECIAL[a.unserializableValue] : BigInt(a.unserializableValue.slice(0, -1));
};

// Compiled functions, because clients send the same few again and again.
const compiled = new Map();
const compile = (code) => {
  let f = compiled.get(code);
  if (!f) {
    f = run(`(${code}\n)`);
    if (compiled.size > 500) compiled.clear();
    compiled.set(code, f);
  }
  return f;
};
const finish = (id, p, act) => {
  const ok = (v) => { try { h.reply(id, true, stringify({ result: remote(v, p.returnByValue) })); } catch (e) { h.reply(id, false, stringify({ code: -32000, message: `Object couldn't be returned by value` })); } };
  const bad = (e) => h.reply(id, true, stringify({ result: remote(e), exceptionDetails: thrown(e) }));
  let v;
  try { v = act(); } catch (e) { return bad(e); }
  if (p.awaitPromise && v && typeof v === 'object' && typeof v.then === 'function') v.then(ok, bad); else ok(v);
};

const node = (p) => {
  const n = p.objectId !== undefined ? get(p.objectId) : wrap((p.backendNodeId ?? p.nodeId) - 1);
  if (!(n instanceof G.Node)) throw fail('Object id does not reference a Node');
  return n;
};
const describeNode = (n, depth = 0) => {
  const o = { nodeId: ID(n) + 1, backendNodeId: ID(n) + 1, nodeType: n.nodeType, nodeName: n.nodeName, localName: n.localName || '', nodeValue: n.nodeValue || '', childNodeCount: n.childNodes.length };
  if (n.nodeType === 1) o.attributes = n.getAttributeNames().flatMap((k) => [k, n.getAttribute(k)]);
  if (n.nodeType === 9) { o.documentURL = n.URL; o.baseURL = n.baseURI; }
  if (n instanceof G.ShadowRoot) o.shadowRootType = n.mode || 'open';
  if (depth !== 0) o.children = Array.from(n.childNodes, (c) => describeNode(c, depth - 1));
  return o;
};
const quads = (n) => {
  const el = n.nodeType === 1 ? n : n.parentElement;
  const list = el ? Array.from(el.getClientRects()).filter((r) => r.width > 0 && r.height > 0) : [];
  if (!list.length) throw fail('Node is either not visible or not an HTMLElement');
  return list.map((r) => [r.left, r.top, r.right, r.top, r.right, r.bottom, r.left, r.bottom]);
};

// ----------------------------------------------------------------- mouse
const BUTTON = { left: 0, middle: 1, right: 2, back: 3, forward: 4 };
const keysHeld = (m = 0) => ({ altKey: !!(m & 1), ctrlKey: !!(m & 2), metaKey: !!(m & 4), shiftKey: !!(m & 8) });
let over = null, down = null;
const chain = (n) => { const out = []; for (; n; n = n.parentElement) out.push(n); return out; };
const mouse = (p) => {
  const el = document.elementFromPoint(p.x, p.y);
  const at = { clientX: p.x, clientY: p.y, screenX: p.x, screenY: p.y, pageX: p.x + G.scrollX, pageY: p.y + G.scrollY, offsetX: 0, offsetY: 0, x: p.x, y: p.y, ...keysHeld(p.modifiers), button: BUTTON[p.button] ?? 0, buttons: p.buttons ?? 0, detail: p.clickCount || 0 };
  if (el) { const r = el.getBoundingClientRect(); at.offsetX = p.x - r.left; at.offsetY = p.y - r.top; }
  const fire = (target, name, C = G.MouseEvent, more = {}) => {
    const e = new C(name, user({ ...at, ...more }));
    for (const k of ['offsetX', 'offsetY', 'x', 'y']) Object.defineProperty(e, k, { value: at[k], configurable: true });
    e.isTrusted = true;
    return target.dispatchEvent(e);
  };
  if (over !== el) {
    const was = chain(over), now = chain(el);
    if (over && over.isConnected) {
      fire(over, 'pointerout', G.PointerEvent, { relatedTarget: el }); fire(over, 'mouseout', G.MouseEvent, { relatedTarget: el });
      was.filter((n) => !now.includes(n)).forEach((n) => { fire(n, 'pointerleave', G.PointerEvent, { bubbles: false }); fire(n, 'mouseleave', G.MouseEvent, { bubbles: false }); });
    }
    if (el) {
      fire(el, 'pointerover', G.PointerEvent, { relatedTarget: over }); fire(el, 'mouseover', G.MouseEvent, { relatedTarget: over });
      now.filter((n) => !was.includes(n)).reverse().forEach((n) => { fire(n, 'pointerenter', G.PointerEvent, { bubbles: false }); fire(n, 'mouseenter', G.MouseEvent, { bubbles: false }); });
    }
    over = el;
  }
  if (!el) return;
  if (p.type === 'mouseMoved') { fire(el, 'pointermove', G.PointerEvent); fire(el, 'mousemove'); return; }
  if (p.type === 'mouseWheel') {
    if (fire(el, 'wheel', G.WheelEvent, { deltaX: p.deltaX || 0, deltaY: p.deltaY || 0 })) G.scrollBy(p.deltaX || 0, p.deltaY || 0);
    return;
  }
  if (p.type === 'mousePressed') {
    down = el;
    fire(el, 'pointerdown', G.PointerEvent);
    if (el.closest('button:disabled,input:disabled,select:disabled,textarea:disabled')) return;
    if (fire(el, 'mousedown')) {
      const f = el.closest('a[href],button,input,select,textarea,summary,[tabindex],[contenteditable]');
      if (f) f.focus(); else if (document.activeElement !== document.body) document.activeElement.blur();
    }
    if (at.button === 2) fire(el, 'contextmenu');
    return;
  }
  fire(el, 'pointerup', G.PointerEvent);
  if (el.closest('button:disabled,input:disabled,select:disabled,textarea:disabled')) return;
  fire(el, 'mouseup');
  // A click belongs to whatever holds both ends of it.
  const target = down && chain(down).find((n) => n.contains(el));
  down = null;
  if (!target || !target.isConnected) return;
  if (at.button !== 0) return void fire(target, 'auxclick', G.PointerEvent);
  const e = new G.PointerEvent('click', user(at));
  e.isTrusted = true;
  activate(target, e);
  if (p.clickCount === 2 && target.isConnected) fire(target, 'dblclick');
};

// -------------------------------------------------------------- keyboard
const editable = (el) => el.matches('textarea,input:not([type=checkbox]):not([type=radio]):not([type=submit]):not([type=button]):not([type=file]):not([type=range]):not([type=color]),[contenteditable]') || el.isContentEditable;
const caret = (el) => { const n = el.value.length, a = Math.min(el.selectionStart, n), b = Math.min(el.selectionEnd, n); return [Math.min(a, b), Math.max(a, b)]; };
const setCaret = (el, a, b = a) => { el.selectionStart = a; el.selectionEnd = b; };
const replace = (el, from, to, text, how = 'insertText') => {
  if (el.readOnly || el.disabled) return;
  if (!('value' in el)) return type(el, text, text, how);
  const max = el.maxLength > 0 ? el.maxLength : Infinity;
  const value = el.value.slice(0, from) + text.slice(0, Math.max(0, max - el.value.length + to - from)) + el.value.slice(to);
  type(el, value, how === 'insertText' ? text : null, how);
  setCaret(el, Math.min(from + text.length, el.value.length));
};
const insert = (text) => {
  const el = document.activeElement;
  if (!el || !editable(el)) return;
  if (!('value' in el)) {
    const root = el.closest('[contenteditable]') || el, range = selection.range;
    const whole = range && !range.collapsed && (range.startContainer === root || root.contains(range.startContainer) || (range.node && range.node.contains(root)));
    selection.range = null;
    return type(root, (whole ? '' : root.textContent) + text, text);
  }
  if (el.type !== 'textarea') text = text.replace(/[\r\n]/g, '');
  replace(el, ...caret(el), text);
};
const move = (by) => {
  const list = Array.from(document.querySelectorAll('a[href],button,input,select,textarea,summary,[tabindex],[contenteditable]')).filter((e) => !e.disabled && e.tabIndex >= 0 && e.type !== 'hidden' && !h.hidden(ID(e)));
  const i = list.indexOf(document.activeElement);
  const to = list[i < 0 ? by > 0 ? 0 : list.length - 1 : i + by];
  if (to) { to.focus(); if (to.matches('input') && editable(to)) setCaret(to, 0, to.value.length); } else document.activeElement.blur();
};
const key = (p) => {
  const el = document.activeElement || document.body;
  const o = user({ key: p.key || '', code: p.code || '', keyCode: p.windowsVirtualKeyCode || 0, which: p.windowsVirtualKeyCode || 0, repeat: !!p.autoRepeat, location: p.location || 0, ...keysHeld(p.modifiers) });
  const fire = (name, more) => { const e = new G.KeyboardEvent(name, { ...o, ...more }); e.isTrusted = true; return el.dispatchEvent(e); };
  if (p.type === 'keyUp') return void fire('keyup');
  if (p.type === 'char') return insert(p.text || '');
  if (!fire('keydown')) return;
  const text = p.type === 'keyDown' ? p.text || '' : '';
  if (text) { const c = p.key === 'Enter' ? 13 : text.charCodeAt(0); if (!fire('keypress', { keyCode: c, which: c, charCode: c })) return; }
  const target = document.activeElement || document.body, edits = editable(target), box = edits && 'value' in target;
  const k = p.key, command = o.ctrlKey || o.metaKey;
  if (k === 'Tab') return move(o.shiftKey ? -1 : 1);
  if (k === 'Escape') { const d = Array.from(document.querySelectorAll('dialog[open]')).pop(); if (d && d.dispatchEvent(new G.Event('cancel', { cancelable: true }))) d.close(); return; }
  if (k === 'Enter' && (!edits || target.localName === 'input')) {
    if (target.matches('input') && target.form) {
      const by = Array.from(target.form.elements).find((e) => e.type === 'submit');
      if (by) { if (!by.disabled) by.click(); } else target.form.requestSubmit();
    } else if (target.matches('a[href],button,summary')) target.click();
    return;
  }
  if (!edits) {
    if (k === ' ' && target.matches('button,summary,input[type=checkbox],input[type=radio],input[type=button],input[type=submit]')) target.click();
    else if (target.localName === 'select' && /^Arrow(Up|Down)$/.test(k)) {
      const i = target.selectedIndex + (k === 'ArrowDown' ? 1 : -1);
      if (target.options[i]) { target.selectedIndex = i; target.dispatchEvent(new G.Event('input', { bubbles: true })); target.dispatchEvent(new G.Event('change', { bubbles: true })); }
    }
    return;
  }
  if (command && /^a$/i.test(k) || (p.commands || []).includes('selectAll')) {
    if (box) setCaret(target, 0, target.value.length); else { const r = new G.Range(); r.selectNodeContents(target); selection.addRange(r); }
    return;
  }
  if (command) return;
  if (!box) {
    if (k === 'Backspace' || k === 'Delete') { if (selection.range) { selection.range = null; type(target, '', null, 'deleteContent'); } else if (k === 'Backspace') type(target, target.textContent.slice(0, -1), null, 'deleteContentBackward'); } else if (text) insert(text === '\r' ? '\n' : text);
    return;
  }
  const [a, b] = caret(target), n = target.value.length, some = a !== b;
  if (k === 'Backspace') return some || a > 0 ? replace(target, some ? a : a - 1, b, '', 'deleteContentBackward') : undefined;
  if (k === 'Delete') return some || b < n ? replace(target, a, some ? b : b + 1, '', 'deleteContentForward') : undefined;
  const to = { ArrowLeft: some && !o.shiftKey ? a : a - 1, ArrowRight: some && !o.shiftKey ? b : b + 1, Home: 0, End: n }[k];
  if (to !== undefined) { const c = Math.max(0, Math.min(n, to)); return o.shiftKey ? setCaret(target, Math.min(c, a), Math.max(c, b)) : setCaret(target, c); }
  if (text) insert(text === '\r' ? '\n' : text);
};
// Typed values are only announced as changed once the field is left.
let entered = null;
document.addEventListener('focusin', (e) => { entered = 'value' in e.target ? [e.target, e.target.value] : null; }, true);
document.addEventListener('focusout', (e) => { const was = entered; entered = null; if (was && was[0] === e.target && was[1] !== e.target.value && editable(e.target)) e.target.dispatchEvent(new G.Event('change', { bubbles: true })); }, true);

const methods = {
  'DOM.describeNode': (p) => ({ node: describeNode(node(p), p.depth ?? 0) }),
  'DOM.resolveNode': (p) => ({ object: remote(node(p)) }),
  'DOM.requestNode': (p) => ({ nodeId: ID(node(p)) + 1 }),
  'DOM.getDocument': (p) => ({ root: describeNode(document, p.depth ?? 1) }),
  'DOM.querySelector': (p) => { const n = node(p).querySelector(p.selector); return { nodeId: n ? ID(n) + 1 : 0 }; },
  'DOM.querySelectorAll': (p) => ({ nodeIds: Array.from(node(p).querySelectorAll(p.selector), (n) => ID(n) + 1) }),
  'DOM.getOuterHTML': (p) => { const n = node(p); return { outerHTML: h.outer(ID(n)) }; },
  'DOM.focus': (p) => { node(p).focus(); return {}; },
  'DOM.getContentQuads': (p) => ({ quads: quads(node(p)) }),
  'DOM.getBoxModel': (p) => { const [q] = quads(node(p)); return { model: { content: q, padding: q, border: q, margin: q, width: Math.round(q[2] - q[0]), height: Math.round(q[5] - q[1]) } }; },
  'DOM.scrollIntoViewIfNeeded': (p) => { const n = node(p), el = n.nodeType === 1 ? n : n.parentElement; quads(el); el.scrollIntoViewIfNeeded(); return {}; },
  'DOM.setFileInputFiles': (p) => {
    const el = node(p);
    const list = p.files.map((f) => new File([new Uint8Array(h.atob(f.data))], f.name));
    lazyFiles(el, list);
    el.dispatchEvent(new G.Event('input', { bubbles: true, composed: true })); el.dispatchEvent(new G.Event('change', { bubbles: true }));
    return {};
  },
  'Runtime.getProperties': (p) => {
    const o = get(p.objectId), result = [];
    const listLike = o instanceof G.NodeList || o instanceof G.HTMLCollection;
    const names = listLike ? Array.from(o, (_, i) => String(i)) : Reflect.ownKeys(o);
    for (const k of names) {
      const d = listLike ? { value: o[k], enumerable: true, configurable: true, writable: false } : Object.getOwnPropertyDescriptor(o, k);
      if (!d) continue;
      const r = { name: String(k), enumerable: !!d.enumerable, configurable: !!d.configurable, isOwn: true };
      if ('value' in d) { r.value = remote(d.value); r.writable = !!d.writable; } else { if (d.get) r.get = remote(d.get); if (d.set) r.set = remote(d.set); }
      result.push(r);
    }
    return { result, internalProperties: [] };
  },
  'Runtime.releaseObject': (p) => { held.delete(p.objectId); return {}; },
  'Runtime.releaseObjectGroup': () => ({}),
  'Input.dispatchMouseEvent': (p) => { mouse(p); return {}; },
  'Input.dispatchKeyEvent': (p) => { key(p); return {}; },
  'Input.insertText': (p) => { insert(p.text); return {}; },
};
const lazyFiles = (el, list) => { if (!made.has(el)) made.set(el, {}); made.get(el).files = list; };

const bind = ({ name, context }) => {
  G[name] = (payload) => { h.emit('Runtime.bindingCalled', stringify({ name, payload: String(payload), executionContextId: context || main })); };
};
hooks.console = (level, args) => h.emit('Runtime.consoleAPICalled', stringify({
  type: level === 'warn' ? 'warning' : level, args: args.map((a) => remote(a)), executionContextId: main, timestamp: h.now(), stackTrace: { callFrames: [{ functionName: '', scriptId: '0', url: location.href, lineNumber: 0, columnNumber: 0 }] },
}));
hooks.error = (e) => h.emit('Runtime.exceptionThrown', stringify({ timestamp: h.now(), exceptionDetails: { ...thrown(e), executionContextId: main, url: location.href } }));
hooks.popup = (url) => { h.emit('Netrai.popup', stringify({ url })); return true; };
hooks.load = (name) => h.emit('Netrai.lifecycle', stringify({ name }));

return (id, method, json) => {
  const p = parse(json);
  if (method === 'Runtime.evaluate') return finish(id, p, () => run(p.expression));
  if (method === 'Runtime.callFunctionOn') {
    let f, self, args;
    try { f = compile(p.functionDeclaration); self = p.objectId === undefined ? G : get(p.objectId); args = (p.arguments || []).map(argument); } catch (e) {
      return e.code ? h.reply(id, false, stringify({ code: e.code, message: e.message })) : h.reply(id, true, stringify({ result: remote(e), exceptionDetails: thrown(e) }));
    }
    return finish(id, p, () => f.apply(self, args));
  }
  if (method === 'setup') { settings = p; main = p.main; p.bindings.forEach(bind); return; }
  if (method === 'bind') return bind(p);
  if (method === 'script') { try { run(p.source); } catch (e) { hooks.error(e); } return; }
  try { h.reply(id, true, stringify(methods[method](p))); } catch (e) { h.reply(id, false, stringify({ code: e.code || -32000, message: String(e && e.message || e) })); }
};
})
