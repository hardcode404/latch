/* Node regression tests for Latch Chat Notifier (notifier-state.js + content.js) */
'use strict';

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');

const REPO_ROOT = path.resolve(__dirname, '..');
const EXT_DIR = path.join(REPO_ROOT, 'chrome-extension');
const VBNotifierState = require(path.join(EXT_DIR, 'notifier-state.js'));

function readExt(name) {
  return fs.readFileSync(path.join(EXT_DIR, name), 'utf8');
}

function testVersionParityAndSyntax() {
  const bg = readExt('background.js');
  const popup = readExt('popup.js');
  const content = readExt('content.js');
  const state = readExt('notifier-state.js');

  for (const [name, src] of [
    ['background.js', bg],
    ['popup.js', popup],
    ['content.js', content],
    ['notifier-state.js', state]
  ]) {
    new vm.Script(src, { filename: name });
  }

  const bgVer = Number((bg.match(/WORKER_PROTOCOL_VERSION\s*=\s*(\d+)/) || [])[1]);
  const popupVer = Number((popup.match(/EXPECTED_WORKER_VERSION\s*=\s*(\d+)/) || [])[1]);
  assert.equal(bgVer, 18, 'background.js WORKER_PROTOCOL_VERSION should be 18');
  assert.equal(popupVer, 18, 'popup.js EXPECTED_WORKER_VERSION should be 18');
  assert.equal(bgVer, popupVer, 'worker version must match popup expected version');
}

function baseSnapshot(overrides = {}) {
  const now = overrides.timestamp ?? 10000;
  return {
    watcherId: 'w-1',
    watcherStartedAt: 1000,
    seq: 1,
    route: '/app/chat-1',
    turnId: 't-1',
    phase: 'settling',
    stoppedAt: now - 3500,
    sawStreaming: true,
    hasTurnOutput: true,
    isEmptyLanding: false,
    approvals: [],
    platform: 'Gemini',
    title: 'Test Chat',
    tabFocused: false,
    timestamp: now,
    quietMs: 3000,
    freezeLock: 'acquired',
    lastSendError: '',
    workingReason: '',
    ...overrides
  };
}

function testNotifierStateRules() {
  const now = 20000;

  // 1. Valid settled turn with real output fires done once
  const s1 = VBNotifierState.reconcile(null, baseSnapshot({ timestamp: now, stoppedAt: now - 3200, quietMs: 2400 }), now);
  assert.ok(s1.events['done-t-1'], 'expected done-t-1 event on valid settled turn');
  assert.equal(s1.events['done-t-1'].status, 'pending');

  // Re-reconcile deduplicates existing done event
  const s1Delivered = {
    ...s1,
    events: { 'done-t-1': VBNotifierState.completeAttempt(s1.events['done-t-1'], { ok: true, via: 'latch' }, now) }
  };
  const s2 = VBNotifierState.reconcile(s1Delivered, baseSnapshot({ seq: 2, timestamp: now + 500, stoppedAt: now - 3200, quietMs: 2900 }), now + 500);
  assert.equal(s2.events['done-t-1'].status, 'delivered');

  // 2. Zero-content settling must NOT fire even with huge quietMs
  const noOut = VBNotifierState.reconcile(null, baseSnapshot({ timestamp: now, hasTurnOutput: false, quietMs: 99999 }), now);
  assert.equal(Object.keys(noOut.events).length, 0, 'zero-output turn must not emit done');

  // 3. Missing hasTurnOutput field must NOT fire
  const missingOut = VBNotifierState.reconcile(null, baseSnapshot({ timestamp: now, hasTurnOutput: undefined, quietMs: 99999 }), now);
  assert.equal(Object.keys(missingOut.events).length, 0, 'missing hasTurnOutput must not emit done');

  // 4. Empty landing page must NOT fire even if sawStreaming + hasTurnOutput
  const empty = VBNotifierState.reconcile(null, baseSnapshot({ timestamp: now, isEmptyLanding: true, route: '/app' }), now);
  assert.equal(Object.keys(empty.events).length, 0, 'empty landing must not emit done');

  // 5. Non-finite or zero quietMs must NOT fire
  const badQuiet = VBNotifierState.reconcile(null, baseSnapshot({ timestamp: now, quietMs: NaN }), now);
  assert.equal(Object.keys(badQuiet.events).length, 0, 'NaN quietMs must not emit done');
  const zeroQuiet = VBNotifierState.reconcile(null, baseSnapshot({ timestamp: now, quietMs: 0 }), now);
  assert.equal(Object.keys(zeroQuiet.events).length, 0, 'zero quietMs must not emit done');

  // 6. Route preservation helper: working/approval preserve, settling/idle/finished do NOT
  const prevWorking = VBNotifierState.reconcile(null, baseSnapshot({
    seq: 1, route: '/app', phase: 'working', stoppedAt: 0, quietMs: 0, hasTurnOutput: false, timestamp: now
  }), now);
  const nextChat = baseSnapshot({ seq: 2, route: '/app/abc123', phase: 'settling', stoppedAt: now + 1000, timestamp: now + 4500, quietMs: 3000 });
  assert.equal(VBNotifierState.isPreservedTurnAcrossRoute(prevWorking, nextChat), true);
  const prevApproval = { ...prevWorking, phase: 'approval' };
  assert.equal(VBNotifierState.isPreservedTurnAcrossRoute(prevApproval, nextChat), true);
  const prevSettling = { ...prevWorking, phase: 'settling' };
  assert.equal(VBNotifierState.isPreservedTurnAcrossRoute(prevSettling, nextChat), false);
  const prevIdle = { ...prevWorking, phase: 'idle' };
  assert.equal(VBNotifierState.isPreservedTurnAcrossRoute(prevIdle, nextChat), false);

  // Settling on /app -> /gems drops scope and previous events
  const prevWithApproval = {
    ...prevSettling,
    events: { 'appr-1': { id: 'appr-1', kind: 'approval', status: 'delivered', attempts: 1, nextAt: now } }
  };
  const menuSnap = baseSnapshot({
    seq: 2, route: '/gems/view', turnId: 't-1', phase: 'settling', stoppedAt: now - 3500, timestamp: now + 500, quietMs: 3500
  });
  assert.equal(VBNotifierState.isPreservedTurnAcrossRoute(prevWithApproval, menuSnap), false);
}

// Minimal DOM + Clock harness to exercise chrome-extension/content.js directly
function createHarness({ host = 'gemini.google.com', pathname = '/app', hidden = false, startTime = 100000 } = {}) {
  let now = startTime;
  let nextTimerId = 1;
  let nextUuid = 1;
  const timers = new Map();
  const messages = [];
  const runtimeListeners = [];
  let observerCb = null;

  const NodeConst = { ELEMENT_NODE: 1, TEXT_NODE: 3 };

  function parseSelectorPart(part) {
    const raw = part.trim();
    const res = { tag: null, classes: [], attrs: [] };
    if (!raw) return res;
    let rest = raw;
    const attrRe = /\[([^\]=*~^$|]+)(?:([*~^$|]?=)["']?([^"'\]]*)["']?)?\]/g;
    rest = rest.replace(attrRe, (_, name, op, val) => {
      res.attrs.push({ name: name.toLowerCase(), op: op || null, val: val ?? '' });
      return '';
    });
    const clsRe = /\.([a-zA-Z0-9_-]+)/g;
    rest = rest.replace(clsRe, (_, c) => {
      res.classes.push(c);
      return '';
    });
    const tag = rest.trim().toLowerCase();
    if (tag && tag !== '*') res.tag = tag;
    return res;
  }

  function matchesSimple(el, sel) {
    if (!el || el.nodeType !== 1) return false;
    const p = parseSelectorPart(sel);
    if (p.tag && el.tagName.toLowerCase() !== p.tag) return false;
    for (const c of p.classes) {
      if (!el.classList.contains(c)) return false;
    }
    for (const a of p.attrs) {
      const has = el.attributes.has(a.name);
      if (!a.op) {
        if (!has) return false;
        continue;
      }
      const v = el.attributes.get(a.name) ?? '';
      if (a.op === '=' && v !== a.val) return false;
      if (a.op === '*=' && !v.includes(a.val)) return false;
      if (a.op === '^=' && !v.startsWith(a.val)) return false;
      if (a.op === '$=' && !v.endsWith(a.val)) return false;
    }
    return true;
  }

  function matchesSelectorList(el, list) {
    return String(list || '').split(',').some(s => {
      const t = s.trim();
      return t && matchesSimple(el, t);
    });
  }

  class MockTextNode {
    constructor(value) {
      this.nodeType = 3;
      this.nodeValue = value;
      this.parentElement = null;
      this.childNodes = [];
    }
    get textContent() { return this.nodeValue; }
    set textContent(v) { this.nodeValue = String(v ?? ''); }
    get isConnected() { return Boolean(this.parentElement && this.parentElement.isConnected); }
  }

  class MockElement {
    constructor(tagName, { attrs = {}, text = '', style = {}, rect = { width: 80, height: 32 }, disabled = false } = {}) {
      this.nodeType = 1;
      this.tagName = String(tagName || 'div').toUpperCase();
      this.attributes = new Map();
      for (const [k, v] of Object.entries(attrs)) {
        if (v !== undefined && v !== null) this.attributes.set(k.toLowerCase(), String(v));
      }
      this.children = [];
      this.childNodes = [];
      this.parentElement = null;
      this.disabled = disabled;
      this.shadowRoot = null;
      this.styleObj = {
        display: 'block',
        visibility: 'visible',
        opacity: '1',
        width: rect.width + 'px',
        height: rect.height + 'px',
        animationName: 'none',
        transitionDuration: '0s',
        ...style
      };
      this.rect = rect;
      if (text) this.appendChild(new MockTextNode(text));
    }
    get className() { return this.attributes.get('class') || ''; }
    set className(v) { this.attributes.set('class', String(v || '')); }
    get classList() {
      const self = this;
      return {
        contains(cls) { return self.className.split(/\s+/).includes(cls); },
        add(cls) {
          const set = new Set(self.className.split(/\s+/).filter(Boolean));
          set.add(cls);
          self.className = [...set].join(' ');
        },
        remove(cls) {
          self.className = self.className.split(/\s+/).filter(c => c && c !== cls).join(' ');
        }
      };
    }
    get isConnected() {
      let cur = this;
      while (cur) {
        if (cur === doc.documentElement) return true;
        cur = cur.parentElement;
      }
      return false;
    }
    get offsetWidth() { return this.styleObj.display === 'none' ? 0 : this.rect.width; }
    get offsetHeight() { return this.styleObj.display === 'none' ? 0 : this.rect.height; }
    get innerText() { return this.textContent; }
    get textContent() { return this.childNodes.map(c => c.textContent).join(''); }
    getAttribute(name) {
      const v = this.attributes.get(String(name).toLowerCase());
      return v === undefined ? null : v;
    }
    setAttribute(name, val) { this.attributes.set(String(name).toLowerCase(), String(val)); }
    hasAttribute(name) { return this.attributes.has(String(name).toLowerCase()); }
    removeAttribute(name) { this.attributes.delete(String(name).toLowerCase()); }
    appendChild(child) {
      if (child.parentElement) child.parentElement.removeChild(child);
      child.parentElement = this;
      this.childNodes.push(child);
      if (child.nodeType === 1) this.children.push(child);
      return child;
    }
    removeChild(child) {
      const i = this.childNodes.indexOf(child);
      if (i >= 0) this.childNodes.splice(i, 1);
      const j = this.children.indexOf(child);
      if (j >= 0) this.children.splice(j, 1);
      child.parentElement = null;
      return child;
    }
    remove() {
      if (this.parentElement) this.parentElement.removeChild(this);
    }
    getBoundingClientRect() {
      if (this.styleObj.display === 'none') return { width: 0, height: 0 };
      return this.rect;
    }
    getClientRects() { return this.styleObj.display === 'none' ? [] : [this.rect]; }
    matches(sel) { return matchesSelectorList(this, sel); }
    closest(sel) {
      let cur = this;
      while (cur && cur.nodeType === 1) {
        if (cur.matches(sel)) return cur;
        cur = cur.parentElement;
      }
      return null;
    }
    querySelectorAll(sel) {
      const out = [];
      const walk = (node) => {
        for (const ch of node.children || []) {
          if (ch.matches(sel)) out.push(ch);
          walk(ch);
        }
      };
      walk(this);
      return out;
    }
    querySelector(sel) { return this.querySelectorAll(sel)[0] || null; }
  }

  const html = new MockElement('html');
  const body = new MockElement('body');
  const main = new MockElement('main');
  html.appendChild(body);
  body.appendChild(main);

  const location = { hostname: host, pathname };
  const doc = {
    documentElement: html,
    body,
    title: 'Test Chat - Google Gemini',
    hidden,
    hasFocus: () => !doc.hidden,
    addEventListener: () => {},
    removeEventListener: () => {}
  };

  function setTimer(fn, ms, interval = false) {
    const id = nextTimerId++;
    timers.set(id, { fn, at: now + Math.max(0, Number(ms) || 0), interval: interval ? Math.max(1, Number(ms) || 1) : 0 });
    return id;
  }
  function clearTimer(id) { timers.delete(id); }

  const sandbox = {
    console,
    Date: class FakeDate extends Date {
      constructor(...args) { super(...(args.length ? args : [now])); }
      static now() { return now; }
    },
    Math,
    JSON,
    Map,
    Set,
    Array,
    Object,
    String,
    Number,
    Boolean,
    RegExp,
    Error,
    Promise,
    Node: NodeConst,
    document: doc,
    location,
    navigator: { locks: null },
    crypto: { randomUUID: () => 'uuid-' + (nextUuid++) },
    getComputedStyle: (el) => el.styleObj || { display: 'block', visibility: 'visible', opacity: '1', width: '0px', height: '0px', animationName: 'none', transitionDuration: '0s' },
    MutationObserver: class {
      constructor(cb) { observerCb = cb; }
      observe() {}
      disconnect() {}
    },
    Event: class { constructor(type) { this.type = type; } },
    AbortController: class { constructor() { this.signal = {}; } abort() {} },
    setTimeout: (fn, ms) => setTimer(fn, ms, false),
    clearTimeout: clearTimer,
    setInterval: (fn, ms) => setTimer(fn, ms, true),
    clearInterval: clearTimer,
    addEventListener: () => {},
    removeEventListener: () => {},
    chrome: {
      runtime: {
        lastError: null,
        onMessage: {
          addListener: (fn) => runtimeListeners.push(fn),
          removeListener: (fn) => {
            const idx = runtimeListeners.indexOf(fn);
            if (idx >= 0) runtimeListeners.splice(idx, 1);
          }
        },
        sendMessage: (msg, cb) => {
          messages.push(msg);
          if (cb) cb({ ok: true });
        }
      }
    }
  };
  sandbox.window = sandbox;
  sandbox.globalThis = sandbox;

  const src = readExt('content.js');
  vm.runInNewContext(src, sandbox, { filename: 'content.js' });

  function pingScan() {
    let reply = null;
    for (const fn of runtimeListeners) {
      fn({ type: 'PING_SCAN' }, {}, (r) => { reply = r; });
    }
    return reply && reply.snapshot;
  }

  function mutate(records) {
    if (observerCb) observerCb(records);
  }

  function advanceBy(ms) {
    const target = now + ms;
    while (true) {
      let earliest = null;
      let earliestId = null;
      for (const [id, t] of timers.entries()) {
        if (t.at <= target && (!earliest || t.at < earliest.at)) {
          earliest = t;
          earliestId = id;
        }
      }
      if (!earliest) break;
      now = earliest.at;
      if (earliest.interval) {
        earliest.at = now + earliest.interval;
      } else {
        timers.delete(earliestId);
      }
      earliest.fn();
    }
    now = target;
  }

  return {
    el: (tag, opts) => new MockElement(tag, opts),
    text: (v) => new MockTextNode(v),
    main,
    body,
    doc,
    location,
    messages,
    pingScan,
    mutate,
    advanceBy,
    now: () => now,
    cleanup: () => { if (typeof sandbox.__latchNotifierCleanup === 'function') sandbox.__latchNotifierCleanup(); }
  };
}

function feedThroughNotifier(snaps) {
  let prev = null;
  const doneEvents = [];
  for (const s of snaps) {
    const next = VBNotifierState.reconcile(prev, s, s.timestamp);
    if (next) {
      prev = next;
      for (const ev of Object.values(next.events)) {
        if (ev.kind === 'done' && !doneEvents.includes(ev.id)) doneEvents.push(ev.id);
      }
    }
  }
  return { prev, doneEvents };
}

function testContentScenarios() {
  // Scenario 1: Mount hydration flash on existing chat stays idle
  {
    const h = createHarness({ pathname: '/app/chat-1' });
    const resp = h.el('model-response', { text: 'Old reply' });
    const sendWrap = h.el('div', { attrs: { class: 'send-button-container' } });
    const stopBtn = h.el('button', { attrs: { class: 'send-button stop', 'aria-label': 'Stop response' } });
    sendWrap.appendChild(stopBtn);
    h.main.appendChild(resp);
    h.main.appendChild(sendWrap);

    const s1 = h.pingScan();
    assert.equal(s1.phase, 'idle', 'hydration flash during nav grace must stay idle');
    h.advanceBy(300);
    stopBtn.remove();
    const s2 = h.pingScan();
    assert.equal(s2.phase, 'idle', 'after flash clears, phase stays idle');
    h.advanceBy(4000);
    const s3 = h.pingScan();
    assert.equal(feedThroughNotifier([s1, s2, s3]).doneEvents.length, 0);
    h.cleanup();
  }

  // Scenario 2: Gemini class substring ("desktop", "stop-recording") and mic button must NOT trigger stop-btn
  {
    const h = createHarness({ pathname: '/app/chat-1' });
    h.main.appendChild(h.el('model-response', { text: 'Hello' }));
    const area = h.el('div', { attrs: { class: 'input-area-container' } });
    area.appendChild(h.el('button', { attrs: { class: 'send-button desktop-promo', 'aria-label': 'Send' } }));
    area.appendChild(h.el('button', { attrs: { class: 'speech-dictation-mic-button', 'aria-label': 'Stop' } }));
    area.appendChild(h.el('button', { attrs: { class: 'stop-recording', 'aria-label': 'Stop recording' } }));
    h.main.appendChild(area);
    h.advanceBy(1500);
    const s = h.pingScan();
    assert.equal(s.phase, 'idle', 'desktop/mic/recording buttons must not trigger streaming');
    h.cleanup();
  }

  // Scenario 3: Faded-out stop button (opacity: 0 with CSS transition) in visible tab must NOT trigger
  {
    const h = createHarness({ pathname: '/app/chat-1', hidden: false });
    h.main.appendChild(h.el('model-response', { text: 'Done reply' }));
    const wrap = h.el('div', { attrs: { class: 'send-button-container' } });
    wrap.appendChild(h.el('button', {
      attrs: { class: 'send-button stop', 'aria-label': 'Stop response' },
      style: { opacity: '0', transitionDuration: '0.2s' }
    }));
    h.main.appendChild(wrap);
    h.advanceBy(1500);
    const s = h.pingScan();
    assert.equal(s.phase, 'idle', 'opacity:0 stop button with transition must be treated as hidden');
    h.cleanup();
  }

  // Scenario 4: Visible button with hidden .stop-icon must NOT trigger
  {
    const h = createHarness({ pathname: '/app/chat-1', hidden: false });
    h.main.appendChild(h.el('model-response', { text: 'Done reply' }));
    const wrap = h.el('div', { attrs: { class: 'send-button-container' } });
    const btn = h.el('button', { attrs: { class: 'send-button', 'aria-label': 'Send message' } });
    btn.appendChild(h.el('mat-icon', {
      attrs: { class: 'stop-icon', fonticon: 'stop', 'aria-hidden': 'true' },
      style: { display: 'none' }
    }));
    wrap.appendChild(btn);
    h.main.appendChild(wrap);
    h.advanceBy(1500);
    const s = h.pingScan();
    assert.equal(s.phase, 'idle', 'hidden .stop-icon must not trigger streaming');
    h.cleanup();
  }

  // Scenario 5: Post-grace stop-btn lasting 600ms with zero content mutation drops to idle, no done toast
  {
    const h = createHarness({ pathname: '/app/chat-1' });
    h.main.appendChild(h.el('model-response', { text: 'Old reply' }));
    const wrap = h.el('div', { attrs: { class: 'send-button-container' } });
    const stopBtn = h.el('button', { attrs: { class: 'send-button stop', 'aria-label': 'Stop response' } });
    h.main.appendChild(wrap);
    h.advanceBy(1500);

    wrap.appendChild(stopBtn);
    const s1 = h.pingScan();
    assert.equal(s1.phase, 'working');
    assert.equal(s1.hasTurnOutput, false);
    assert.equal(s1.quietMs, 0, 'quietMs must be 0, never 99999, without turn mutations');

    h.advanceBy(600);
    const s2 = h.pingScan();
    assert.equal(s2.sawStreaming, true);
    assert.equal(s2.hasTurnOutput, false);

    stopBtn.remove();
    const s3 = h.pingScan();
    assert.equal(s3.phase, 'settling');
    assert.equal(s3.hasTurnOutput, false);
    h.advanceBy(1600);
    const s4 = h.pingScan();
    assert.equal(s4.phase, 'idle', 'zero-output settling turn must drop back to idle');
    assert.equal(feedThroughNotifier([s1, s2, s3, s4]).doneEvents.length, 0);
    h.cleanup();
  }

  // Scenario 6 & 7: Same-pathname New Chat clears settling turn on /app; route change /app -> /gems clears too
  {
    const h = createHarness({ pathname: '/app' });
    const wrap = h.el('div', { attrs: { class: 'send-button-container' } });
    const stopBtn = h.el('button', { attrs: { class: 'send-button stop', 'aria-label': 'Stop response' } });
    h.main.appendChild(wrap);
    h.advanceBy(1500);

    wrap.appendChild(stopBtn);
    const resp = h.el('model-response');
    const p = h.el('p');
    const txt = h.text('Hi');
    p.appendChild(txt);
    resp.appendChild(p);
    h.main.appendChild(resp);
    h.pingScan();
    h.mutate([{ type: 'childList', target: h.main, addedNodes: [resp], removedNodes: [] }]);
    h.advanceBy(600);
    stopBtn.remove();
    const settlingSnap = h.pingScan();
    assert.equal(settlingSnap.phase, 'settling');
    assert.equal(settlingSnap.hasTurnOutput, true);

    // User clicks New Chat on same pathname /app (assistant node removed)
    resp.remove();
    const afterNewChat = h.pingScan();
    assert.equal(afterNewChat.phase, 'idle', 'clearing /app to empty landing must reset settling turn');
    assert.equal(afterNewChat.turnId, null);
    h.advanceBy(4000);
    const later = h.pingScan();
    assert.equal(feedThroughNotifier([settlingSnap, afterNewChat, later]).doneEvents.length, 0);
    h.cleanup();
  }

  // Scenario 8 & 9: Navigating /app -> /gems or /app -> /app/<existing> while settling resets turnId
  {
    const h = createHarness({ pathname: '/app' });
    const wrap = h.el('div', { attrs: { class: 'send-button-container' } });
    const stopBtn = h.el('button', { attrs: { class: 'send-button stop', 'aria-label': 'Stop response' } });
    h.main.appendChild(wrap);
    h.advanceBy(1500);

    wrap.appendChild(stopBtn);
    const resp = h.el('model-response', { text: 'Answer' });
    h.main.appendChild(resp);
    h.pingScan();
    h.mutate([{ type: 'childList', target: h.main, addedNodes: [resp], removedNodes: [] }]);
    h.advanceBy(600);
    stopBtn.remove();
    const sSettling = h.pingScan();
    assert.equal(sSettling.phase, 'settling');

    h.location.pathname = '/app/existing-chat';
    const sExisting = h.pingScan();
    assert.equal(sExisting.phase, 'idle', 'moving from /app settling to existing chat must reset');
    assert.equal(sExisting.turnId, null);
    h.cleanup();
  }

  // Scenario 10: Real first-turn conversation /app -> /app/<new-id> preserves working turn & fires done
  {
    const h = createHarness({ pathname: '/app' });
    const wrap = h.el('div', { attrs: { class: 'send-button-container' } });
    const stopBtn = h.el('button', { attrs: { class: 'send-button stop', 'aria-label': 'Stop response' } });
    h.main.appendChild(wrap);
    h.advanceBy(1500);

    wrap.appendChild(stopBtn);
    const s1 = h.pingScan();
    assert.equal(s1.phase, 'working');

    h.location.pathname = '/app/new-conv-123';
    const resp = h.el('model-response');
    const p = h.el('p');
    const txt = h.text('Hello world');
    p.appendChild(txt);
    resp.appendChild(p);
    h.main.appendChild(resp);
    const s2 = h.pingScan();
    assert.equal(s2.turnId, s1.turnId, 'working turn must be preserved across /app -> /app/<id>');
    h.mutate([{ type: 'characterData', target: txt, addedNodes: [], removedNodes: [] }]);

    h.advanceBy(500);
    const s3 = h.pingScan();
    assert.equal(s3.sawStreaming, true);
    assert.equal(s3.hasTurnOutput, true);

    stopBtn.remove();
    const s4 = h.pingScan();
    assert.equal(s4.phase, 'settling');

    h.advanceBy(3400);
    const s5 = h.pingScan();
    const { doneEvents } = feedThroughNotifier([s1, s2, s3, s4, s5]);
    assert.deepEqual(doneEvents, ['done-' + s1.turnId]);
    h.cleanup();
  }

  // Scenario 11: Real short foreground reply confirms via confirmTimer even without extra scans
  {
    const h = createHarness({ pathname: '/app/chat-short' });
    const wrap = h.el('div', { attrs: { class: 'send-button-container' } });
    const stopBtn = h.el('button', { attrs: { class: 'send-button stop', 'aria-label': 'Stop response' } });
    h.main.appendChild(wrap);
    h.advanceBy(1500);

    wrap.appendChild(stopBtn);
    const s1 = h.pingScan();
    const resp = h.el('model-response');
    const p = h.el('p');
    const txt = h.text('Yes.');
    p.appendChild(txt);
    resp.appendChild(p);
    h.main.appendChild(resp);
    h.mutate([{ type: 'childList', target: h.main, addedNodes: [resp], removedNodes: [] }]);

    h.advanceBy(600); // confirmTimer fires at +490ms
    const lastWorking = h.messages.filter(m => m.type === 'WATCH_STATE').at(-1).snapshot;
    assert.equal(lastWorking.sawStreaming, true);
    assert.equal(lastWorking.hasTurnOutput, true);

    stopBtn.remove();
    const sStop = h.pingScan();
    h.advanceBy(3400);
    const sDone = h.pingScan();
    assert.deepEqual(feedThroughNotifier([s1, lastWorking, sStop, sDone]).doneEvents, ['done-' + s1.turnId]);
    h.cleanup();
  }

  // Scenario 12: Background tab (hidden=true, 0x0 layout rects, opacity:0) still detects & fires done
  {
    const h = createHarness({ pathname: '/app/chat-bg', hidden: true });
    const wrap = h.el('div', { attrs: { class: 'send-button-container' } });
    const stopBtn = h.el('button', {
      attrs: { class: 'send-button stop', 'aria-label': 'Stop response' },
      style: { opacity: '0', width: '36px', height: '36px' },
      rect: { width: 0, height: 0 }
    });
    h.main.appendChild(wrap);
    h.advanceBy(1500);

    wrap.appendChild(stopBtn);
    const s1 = h.pingScan();
    assert.equal(s1.phase, 'working');
    const resp = h.el('model-response');
    const p = h.el('p');
    const txt = h.text('Background reply');
    p.appendChild(txt);
    resp.appendChild(p);
    h.main.appendChild(resp);
    h.mutate([{ type: 'characterData', target: txt, addedNodes: [], removedNodes: [] }]);

    h.advanceBy(700);
    const s2 = h.pingScan();
    assert.equal(s2.sawStreaming, true);
    assert.equal(s2.hasTurnOutput, true);
    stopBtn.remove();
    const s3 = h.pingScan();
    h.advanceBy(3500);
    const s4 = h.pingScan();
    assert.deepEqual(feedThroughNotifier([s1, s2, s3, s4]).doneEvents, ['done-' + s1.turnId]);
    h.cleanup();
  }

  // Scenario 13: Gemini Gem landing -> chat preserves active turn, landing -> /edit resets
  {
    const h = createHarness({ pathname: '/gem/my-gem' });
    const wrap = h.el('div', { attrs: { class: 'send-button-container' } });
    const stopBtn = h.el('button', { attrs: { class: 'send-button stop', 'aria-label': 'Stop response' } });
    h.main.appendChild(wrap);
    h.advanceBy(1500);
    wrap.appendChild(stopBtn);
    const s1 = h.pingScan();
    h.location.pathname = '/gem/my-gem/conv-42';
    const s2 = h.pingScan();
    assert.equal(s2.turnId, s1.turnId, 'Gem landing -> chat must preserve working turn');

    h.location.pathname = '/gem/my-gem';
    const s3 = h.pingScan();
    assert.equal(s3.phase, 'idle');
    h.advanceBy(1500);
    wrap.appendChild(stopBtn);
    h.pingScan();
    h.location.pathname = '/gem/my-gem/edit';
    const s4 = h.pingScan();
    assert.equal(s4.phase, 'idle', 'Gem landing -> /edit must reset turn');
    h.cleanup();
  }

  // Scenario 14: Approval prompts are still detected immediately during NAV_GRACE_MS
  {
    const h = createHarness({ pathname: '/app/chat-appr' });
    const dialog = h.el('div', { attrs: { role: 'dialog' } });
    dialog.appendChild(h.el('button', { text: 'Always allow' }));
    dialog.appendChild(h.el('button', { text: 'Deny' }));
    h.main.appendChild(dialog);
    const s = h.pingScan();
    assert.equal(s.phase, 'approval', 'approval prompts must not be delayed by nav grace');
    assert.equal(s.approvals.length, 1);
    h.cleanup();
  }

  // Scenario 15: User-query mutation alone must NOT mark hasTurnOutput=true
  {
    const h = createHarness({ pathname: '/app/chat-user' });
    const wrap = h.el('div', { attrs: { class: 'send-button-container' } });
    const stopBtn = h.el('button', { attrs: { class: 'send-button stop', 'aria-label': 'Stop response' } });
    h.main.appendChild(wrap);
    h.advanceBy(1500);
    wrap.appendChild(stopBtn);
    h.pingScan();
    const userQ = h.el('user-query', { text: 'My question' });
    h.main.appendChild(userQ);
    h.mutate([{ type: 'childList', target: h.main, addedNodes: [userQ], removedNodes: [] }]);
    h.advanceBy(600);
    const s = h.pingScan();
    assert.equal(s.hasTurnOutput, false, 'user-query mutation must not count as assistant output');
    assert.equal(s.quietMs, 0);
    h.cleanup();
  }

  // Scenario 16: Single-batch reply inserting stop button + assistant output together still fires done,
  // while an idle assistant mutation prior to a later stop button does NOT carry over.
  {
    const h = createHarness({ pathname: '/app/chat-single-batch' });
    const wrap = h.el('div', { attrs: { class: 'send-button-container' } });
    h.main.appendChild(wrap);
    h.advanceBy(1500);

    // Idle assistant mutation with no stop button must be cleared by the scan
    const oldResp = h.el('model-response', { text: 'Stale reply' });
    h.main.appendChild(oldResp);
    h.mutate([{ type: 'childList', target: h.main, addedNodes: [oldResp], removedNodes: [] }]);
    h.advanceBy(100);
    const idleSnap = h.pingScan();
    assert.equal(idleSnap.phase, 'idle');

    // Now stop button + brand-new assistant response arrive in the same mutation batch
    const stopBtn = h.el('button', { attrs: { class: 'send-button stop', 'aria-label': 'Stop response' } });
    const newResp = h.el('model-response', { text: 'OK.' });
    wrap.appendChild(stopBtn);
    h.main.appendChild(newResp);
    h.mutate([
      { type: 'childList', target: wrap, addedNodes: [stopBtn], removedNodes: [] },
      { type: 'childList', target: h.main, addedNodes: [newResp], removedNodes: [] }
    ]);
    const s1 = h.pingScan();
    assert.equal(s1.phase, 'working');
    assert.equal(s1.hasTurnOutput, true, 'single-batch assistant output must attach to the new turn');
    assert.equal(s1.sawStreaming, true);

    stopBtn.remove();
    const s2 = h.pingScan();
    assert.equal(s2.phase, 'settling');
    h.advanceBy(3400);
    const s3 = h.pingScan();
    assert.deepEqual(feedThroughNotifier([s1, s2, s3]).doneEvents, ['done-' + s1.turnId]);
    h.cleanup();
  }

  // Scenario 17: Stale assistant mutation (>250ms before stop button) must NOT bleed into a later zero-output turn
  {
    const h = createHarness({ pathname: '/app/chat-stale-assistant' });
    const wrap = h.el('div', { attrs: { class: 'send-button-container' } });
    h.main.appendChild(wrap);
    h.advanceBy(1500);

    const stale = h.el('model-response', { text: 'Stale reply' });
    h.main.appendChild(stale);
    h.mutate([{ type: 'childList', target: h.main, addedNodes: [stale], removedNodes: [] }]);
    h.advanceBy(400);

    const stopBtn = h.el('button', { attrs: { class: 'send-button stop', 'aria-label': 'Stop response' } });
    wrap.appendChild(stopBtn);
    h.mutate([{ type: 'childList', target: wrap, addedNodes: [stopBtn], removedNodes: [] }]);
    const s = h.pingScan();
    assert.equal(s.phase, 'working');
    assert.equal(s.hasTurnOutput, false, 'stale assistant mutation (>250ms old) must not bleed into next turn');
    h.cleanup();
  }

  // Scenario 18: Substring-matching ancestors ("dynamic-theme") and composer-level mic flags must NOT
  // block a Gemini stop button (including .input-area-container fallback), while real media/mic
  // control wrappers remain ignored.
  {
    const h = createHarness({ pathname: '/app/chat-dynamic-theme' });
    const themeRoot = h.el('div', { attrs: { class: 'dynamic-theme academic-shell' } });
    const area = h.el('div', { attrs: { class: 'input-area-container has-mic-button' } });
    const sendWrap = h.el('div', { attrs: { class: 'send-button-container voice-enabled' } });
    const mediaWrap = h.el('div', { attrs: { class: 'audio-player-wrapper' } });
    const dictationWrap = h.el('div', { attrs: { class: 'speech-dictation-container' } });
    mediaWrap.appendChild(h.el('button', { attrs: { 'aria-label': 'Stop' } }));
    dictationWrap.appendChild(h.el('button', { attrs: { 'aria-label': 'Stop' } }));
    area.appendChild(dictationWrap);
    area.appendChild(sendWrap);
    themeRoot.appendChild(mediaWrap);
    themeRoot.appendChild(area);
    h.main.appendChild(themeRoot);
    h.advanceBy(1500);

    // Real media/dictation wrappers still stay idle
    assert.equal(h.pingScan().phase, 'idle', 'audio-player and speech-dictation wrappers must remain ignored');

    // Icon-only / "Stop" button inside .send-button-container under dynamic-theme + has-mic-button must trigger
    const stopBtn = h.el('button', { attrs: { class: 'send-button stop', 'aria-label': 'Stop' } });
    sendWrap.appendChild(stopBtn);
    h.mutate([{ type: 'childList', target: sendWrap, addedNodes: [stopBtn], removedNodes: [] }]);
    const s1 = h.pingScan();
    assert.equal(s1.phase, 'working', 'dynamic-theme / has-mic-button ancestors must not block stop button');
    assert.equal(s1.workingReason, 'stop-btn');

    // Button directly inside .input-area-container with stop-btn class token must also trigger
    stopBtn.remove();
    const areaStopBtn = h.el('button', { attrs: { class: 'mdc-icon-button stop-btn', 'aria-label': 'Stop' } });
    area.appendChild(areaStopBtn);
    h.mutate([
      { type: 'childList', target: sendWrap, addedNodes: [], removedNodes: [stopBtn] },
      { type: 'childList', target: area, addedNodes: [areaStopBtn], removedNodes: [] }
    ]);
    const s2 = h.pingScan();
    assert.equal(s2.phase, 'working', 'stop-btn directly inside .input-area-container must trigger');
    h.cleanup();
  }

  // Scenario 19: Non-assistant content mutation earlier in the same idle batch must NOT mask
  // a later assistant response mutation for single-batch attachment.
  {
    const h = createHarness({ pathname: '/app/chat-batch-order' });
    const wrap = h.el('div', { attrs: { class: 'send-button-container' } });
    h.main.appendChild(wrap);
    h.advanceBy(1500);

    const statusChip = h.el('div', { text: 'Status updated' });
    const stopBtn = h.el('button', { attrs: { class: 'send-button stop', 'aria-label': 'Stop response' } });
    const newResp = h.el('model-response', { text: 'Done.' });
    h.main.appendChild(statusChip);
    wrap.appendChild(stopBtn);
    h.main.appendChild(newResp);
    h.mutate([
      { type: 'childList', target: h.main, addedNodes: [statusChip], removedNodes: [] },
      { type: 'childList', target: wrap, addedNodes: [stopBtn], removedNodes: [] },
      { type: 'childList', target: h.main, addedNodes: [newResp], removedNodes: [] }
    ]);
    const s1 = h.pingScan();
    assert.equal(s1.phase, 'working');
    assert.equal(s1.hasTurnOutput, true, 'earlier non-assistant mutation must not mask assistant output in same batch');
    h.cleanup();
  }

  function collectApprovalDeliveries(snaps) {
    let prev = null;
    const delivered = [];
    for (const s of snaps) {
      const next = VBNotifierState.reconcile(prev, s, s.timestamp);
      if (!next) continue;
      for (const [id, ev] of Object.entries(next.events)) {
        if (ev.kind === 'approval' && ev.status === 'pending') {
          delivered.push({ id, snippet: ev.snippet });
          next.events[id] = VBNotifierState.completeAttempt(ev, { ok: true, via: 'latch' }, s.timestamp);
        }
      }
      prev = next;
    }
    return delivered;
  }

  // Scenario 20: Hidden-tab approval -> visible opacity:0 fade-in blink (100ms) -> opacity:1 must keep
  // the same ID and deliver once; permanent disappearance expires after APPROVAL_BLINK_GRACE_MS.
  {
    const h = createHarness({ pathname: '/app/chat-blink', hidden: true });
    h.main.appendChild(h.el('model-response', { text: 'Working...' }));
    const dialog = h.el('div', {
      attrs: { role: 'dialog' },
      style: { opacity: '0', transitionDuration: '0.15s' }
    });
    dialog.appendChild(h.el('div', { text: 'Latch\nLet Gemini use pwsh?\nChoose to let Gemini take action\n' }));
    dialog.appendChild(h.el('button', { text: 'Always allow' }));
    dialog.appendChild(h.el('button', { text: 'Deny' }));
    h.main.appendChild(dialog);

    const s1 = h.pingScan();
    assert.equal(s1.phase, 'approval');
    assert.equal(s1.approvals.length, 1);

    // User focuses tab while enter animation is still at opacity:0
    h.doc.hidden = false;
    h.advanceBy(100);
    const s2 = h.pingScan();
    assert.equal(s2.phase, 'approval', '100ms opacity:0 blink must stay in approval phase during grace');
    assert.equal(s2.approvals[0].id, s1.approvals[0].id, 'approval ID must survive brief opacity:0 blink');

    // Animation finishes fading in 80ms later
    dialog.styleObj.opacity = '1';
    h.advanceBy(80);
    const s3 = h.pingScan();
    assert.equal(s3.phase, 'approval');
    assert.equal(s3.approvals[0].id, s1.approvals[0].id, 'same ID after blink recovers');
    assert.equal(collectApprovalDeliveries([s1, s2, s3]).length, 1, 'only one approval toast delivered across blink');

    // Now user denies and dialog stays gone past the 450ms grace window
    dialog.remove();
    const s4 = h.pingScan();
    assert.equal(s4.phase, 'approval', 'still held immediately after removal without streaming');
    h.advanceBy(520);
    const s5 = h.pingScan();
    assert.notEqual(s5.phase, 'approval', 'approval must clear once blink grace expires');
    assert.equal(s5.approvals.length, 0);
    h.cleanup();
  }

  // Scenario 21: When approval vanishes and streaming resumes (Allow clicked), grace drops immediately
  // so a subsequent identical tool prompt gets a fresh ID.
  {
    const h = createHarness({ pathname: '/app/chat-allow-stream', hidden: false });
    const wrap = h.el('div', { attrs: { class: 'send-button-container' } });
    h.main.appendChild(wrap);
    h.advanceBy(1500);

    const makeDialog = () => {
      const d = h.el('div', { attrs: { role: 'dialog' } });
      d.appendChild(h.el('div', { text: 'Latch\nLet Gemini use write file?\nChoose to let Gemini take action\n' }));
      d.appendChild(h.el('button', { text: 'Always allow' }));
      d.appendChild(h.el('button', { text: 'Deny' }));
      return d;
    };

    const d1 = makeDialog();
    h.main.appendChild(d1);
    h.mutate([{ type: 'childList', target: h.main, addedNodes: [d1], removedNodes: [] }]);
    const s1 = h.pingScan();
    assert.equal(s1.phase, 'approval');

    d1.remove();
    const stopBtn = h.el('button', { attrs: { class: 'send-button stop', 'aria-label': 'Stop response' } });
    wrap.appendChild(stopBtn);
    h.mutate([
      { type: 'childList', target: h.main, addedNodes: [], removedNodes: [d1] },
      { type: 'childList', target: wrap, addedNodes: [stopBtn], removedNodes: [] }
    ]);
    const s2 = h.pingScan();
    assert.equal(s2.phase, 'working', 'resuming streaming must clear vanished approval immediately');
    assert.equal(s2.approvals.length, 0);

    stopBtn.remove();
    const d2 = makeDialog();
    h.main.appendChild(d2);
    h.mutate([
      { type: 'childList', target: wrap, addedNodes: [], removedNodes: [stopBtn] },
      { type: 'childList', target: h.main, addedNodes: [d2], removedNodes: [] }
    ]);
    h.advanceBy(50);
    const s3 = h.pingScan();
    assert.equal(s3.phase, 'approval');
    assert.notEqual(s3.approvals[0].id, s1.approvals[0].id, 'new approval after streaming must get a fresh ID');
    assert.equal(collectApprovalDeliveries([s1, s2, s3]).length, 2);
    h.cleanup();
  }

  // Scenario 22: Expanding details on the same mounted approval card keeps its ID (updating snippet),
  // while reusing the same container for a different tool header mints a new ID.
  {
    const h = createHarness({ pathname: '/app/chat-expand', hidden: false });
    const dialog = h.el('div', { attrs: { role: 'dialog' } });
    const copy = h.el('div', { text: 'Latch\nLet Gemini use write file?\nChoose to let Gemini take action\n' });
    dialog.appendChild(copy);
    dialog.appendChild(h.el('button', { text: 'Always allow' }));
    dialog.appendChild(h.el('button', { text: 'Deny' }));
    h.main.appendChild(dialog);

    const s1 = h.pingScan();
    assert.equal(s1.phase, 'approval');
    assert.ok(s1.approvals[0].snippet.includes('Choose to let Gemini'));

    // Expand details on the same open card (line 3 changes, header lines 1-2 unchanged)
    copy.childNodes[0].textContent = 'Latch\nLet Gemini use write file?\nPath: _dump_folder/app.js\n';
    h.advanceBy(1000);
    const s2 = h.pingScan();
    assert.equal(s2.approvals[0].id, s1.approvals[0].id, 'expanding details on same card must keep approval ID');
    assert.ok(s2.approvals[0].snippet.includes('Path: _dump_folder/app.js'), 'snippet should update in place');

    // Reuse same container for a different tool (line 2 changes)
    copy.childNodes[0].textContent = 'Latch\nLet Gemini use pwsh?\nCommand: npm test\n';
    h.advanceBy(100);
    const s3 = h.pingScan();
    assert.notEqual(s3.approvals[0].id, s1.approvals[0].id, 'different tool header on reused container must mint new ID');
    assert.equal(collectApprovalDeliveries([s1, s2, s3]).length, 2);
    h.cleanup();
  }
}

testVersionParityAndSyntax();
testNotifierStateRules();
testContentScenarios();
console.log('PASS: all notifier state, syntax, version parity, and 22 content.js regression scenarios passed.');
