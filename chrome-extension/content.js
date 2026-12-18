/* Latch Chat Notifier — Read-only DOM watcher for Gemini, Claude & ChatGPT approval prompts & completion */
(() => {
  'use strict';

  // Clean up any previous content-script instance after extension reload + auto re-injection
  if (typeof window.__latchNotifierCleanup === 'function') {
    try {
      window.__latchNotifierCleanup();
    } catch (_err) {}
  }

  const STRONG_APPROVAL_RE = /^(yes,?\s+)?(always\s+allow|allow\s+always|always\s+approve|allow\s+once|allow\s+this\s+(time|once|tool|action|request|command)|allow\s+for\s+this\s+(chat|conversation|session|thread)|allow\s+in\s+this\s+(chat|conversation|session|thread)|allow\s+all(\s+tools?)?)\b/i;

  const PAIRED_ALLOW_RE = /^(yes,?\s+)?(allow|approve|permit|grant|accept|run\s+tool|run\s+action)(\s+(once|now|tool|action|request|this|all|[a-z0-9_.:-]{1,28}))?$/i;

  const CONTEXTUAL_CONFIRM_RE = /^(confirm|confirm\s+action|allow\s+action|continue|proceed|run|execute)(\s+(tool|action|command))?$/i;

  const PAIRED_DENY_RE = /^(deny|decline|cancel|reject|don'?t\s+allow|do\s+not\s+allow|never\s+allow|block|disallow|refuse|abort|skip|no,?\s*thanks?)\b/i;

  const TOOL_APPROVAL_CONTEXT_RE = /\b(tool|mcp|connector|action|permission|allow|external|server|latch|plugin|integration|wants to|requesting|run|execute|access)\b/i;

  const STRIP_LINE_RE = /^(always\s+allow.*|allow\s+always|always\s+approve|allow\s+once|allow\s+this\s+time|allow\s+for\s+this\s+(chat|conversation|session)|allow\s+in\s+this\s+(chat|conversation|session)|allow|approve|approve\s+once|allow\s+tool|run\s+tool|confirm|confirm\s+action|allow\s+action|deny|decline|cancel|reject|don'?t\s+allow|do\s+not\s+allow|never\s+allow|block|disallow|close|dismiss|learn\s+more|details)$/i;

  const STOP_PHRASE_RE = /^(stop\s+(response|generating|streaming|answering|task|agent|working|execution|run)|pause\s+(task|agent|response|generation|working)|cancel\s+(task|agent|run|execution))\b/i;

  const BUTTON_SELECTOR = [
    'button',
    '[role="button"]',
    'input[type="button"]',
    'input[type="submit"]',
    '[mat-button]',
    '[mat-flat-button]',
    '[mat-raised-button]',
    '[mat-stroked-button]',
    '[mat-tonal-button]',
    'mat-chip-option',
    '[role="menuitem"]'
  ].join(', ');

  const STREAMING_INDICATOR_SELECTOR = [
    '[data-is-streaming="true"]',
    '.response-streaming'
  ].join(', ');

  const SPINNER_BUSY_SELECTOR = [
    'mat-progress-spinner',
    'mat-spinner',
    'mat-progress-bar',
    '[role="progressbar"]',
    '.avatar_spinner_animation',
    '.thinking-progress',
    '[data-testid*="spinner"]',
    '[data-testid*="streaming"]',
    '[data-test-id*="spinner"]'
  ].join(', ');

  const BUSY_SELECTOR = [
    '[aria-busy="true"]',
    SPINNER_BUSY_SELECTOR
  ].join(', ');

  const IGNORED_BUSY_SELECTOR = [
    '.hotline-card-live-region',
    '[class*="hotline-card"]',
    '[class*="hotline"]',
    '[class*="live-region"]'
  ].join(', ');

  const VALID_ARIA_BUSY_TOKEN_RE = /\b(stream(ing)?|generat(e|ing)|think(ing)?|spinner|progress|loading|pending|tool[-_]?call|model[-_]?response|assistant)\b/i;

  const ASSISTANT_RESPONSE_SELECTOR = [
    'model-response',
    'message-content',
    '[data-message-author-role="assistant"]',
    '[data-testid*="conversation-turn"]',
    '.font-claude-message',
    '.font-claude-response',
    '[data-is-streaming]'
  ].join(', ');

  const CHAT_WORK_SCOPE_SELECTOR = [
    'main',
    '[role="main"]',
    'chat-window',
    'infinite-scroller',
    'model-response',
    'message-content',
    '[class*="conversation"]',
    '[class*="response"]',
    '[class*="task"]',
    '[class*="agent"]',
    '[class*="tool"]'
  ].join(', ');

  const ICON_NODE_SELECTOR = [
    'svg',
    'mat-icon',
    'google-icon',
    '.google-symbols',
    '.material-icons',
    '.material-icons-outlined',
    '.material-icons-round',
    '.material-symbols-outlined',
    '.material-symbols-rounded',
    '.material-symbols-sharp',
    '[aria-hidden="true"]',
    '.cdk-visually-hidden',
    '.sr-only',
    'script',
    'style'
  ].join(', ');

  const ICON_LIGATURE_RE = /\b(arrow_drop_down|keyboard_arrow_down|expand_more|expand_less|chevron_right|chevron_left|check_circle|verified_user|play_arrow|more_vert|more_horiz)\b/gi;

  // Tracks currently visible prompt containers -> last notified signature so reused DOM nodes still re-trigger
  const activePromptSignatures = new Map();
  let hasActivePrompt = false;

  let lastScanAt = 0;
  let lastContentMutationAt = 0;
  let microtaskScheduled = false;
  let scanTimer = null;
  let settleTimer = null;
  let disposed = false;

  // Keep aligned with SETTLE_MS / QUIET_MS in notifier-state.js
  const SETTLE_MS = 3200;
  const QUIET_MS = 2400;

  // Working (streaming / task-mode / busy) state mirrored straight to the unthrottled background service worker

  let lastSeenRouteKey = `${location.pathname || ''}`;
  const watcherId = crypto.randomUUID();
  const watcherStartedAt = Date.now();
  let sequence = 0;
  let turnId = null;
  let sawStreaming = false;
  let phase = 'idle';
  let stoppedAt = 0;
  let lastSnapshot = null;
  let lastAckKey = '';
  let sending = false;
  let lastSentAt = 0;
  let lastSendError = '';
  let pageHidden = false;
  let freezeLockStatus = 'not-acquired';
  let lastFullScanAt = 0;
  let cachedButtons = [];
  let structureDirty = true;

  function isNewChatLandingPath(pathname, platform) {
    const clean = String(pathname || '/').replace(/\/+$/, '') || '/';
    if (platform === 'Gemini') {
      return clean === '/' || clean === '/app' || /^\/u\/\d+\/app$/i.test(clean);
    }
    if (platform === 'Claude') {
      return clean === '/' || clean === '/new';
    }
    if (platform === 'ChatGPT') {
      return clean === '/';
    }
    return false;
  }

  function hasAnyAssistantResponseNode() {
    if (!document.body) return false;
    try {
      return Boolean(document.body.querySelector(ASSISTANT_RESPONSE_SELECTOR));
    } catch (_err) {
      return true;
    }
  }

  function handleRouteTransitionIfNeeded(platform, now) {
    const currentKey = `${location.pathname || ''}`;
    if (currentKey === lastSeenRouteKey) return false;

    const prevKey = lastSeenRouteKey;
    lastSeenRouteKey = currentKey;

    // Creating a new conversation from the landing screen (e.g. /app -> /app/<id>) while actively
    // streaming the first reply should NOT reset the in-progress turn.
    const movedFromLandingToChat =
      isNewChatLandingPath(prevKey, platform) && !isNewChatLandingPath(currentKey, platform);
    if (movedFromLandingToChat && turnId) return false;
    turnId = null;
    sawStreaming = false;
    phase = 'idle';
    stoppedAt = 0;
    activePromptSignatures.clear();
    hasActivePrompt = false;
    lastContentMutationAt = 0;
    structureDirty = true;
    return true;
  }

  function detectPlatform() {
    const host = (location.hostname || '').toLowerCase();
    if (host.includes('gemini.google.com')) return 'Gemini';
    if (host.includes('claude.ai')) return 'Claude';
    if (host.includes('chatgpt.com') || host.includes('chat.openai.com')) return 'ChatGPT';
    return 'AI Chat';
  }

  function normalizeText(raw) {
    return String(raw || '')
      .replace(/[\u2018\u2019]/g, '\'')
      .replace(/\s*\((enter|esc|escape|⌘↵|ctrl\+enter)\)\s*$/i, '')
      .replace(/[⌘⏎↵⇧⌥⌃]/g, ' ')
      .replace(/\s+/g, ' ')
      .trim()
      .toLowerCase();
  }

  function extractVisibleTextWithoutIcons(el) {
    if (!el) return '';
    if (el.tagName === 'INPUT') {
      return normalizeText(el.value || '');
    }

    const parts = [];
    const stack = [el];
    while (stack.length > 0) {
      const node = stack.pop();
      if (!node) continue;
      if (node.nodeType === Node.TEXT_NODE) {
        if (node.nodeValue && node.nodeValue.trim()) {
          parts.push(node.nodeValue);
        }
        continue;
      }
      if (node.nodeType !== Node.ELEMENT_NODE) continue;
      if (node !== el && typeof node.matches === 'function' && node.matches(ICON_NODE_SELECTOR)) {
        continue;
      }
      const children = node.childNodes;
      for (let i = children.length - 1; i >= 0; i--) {
        stack.push(children[i]);
      }
    }

    const joined = normalizeText(parts.join(' '));
    if (joined) return joined;

    const fallback = normalizeText((el.innerText || el.textContent || '').replace(ICON_LIGATURE_RE, ' '));
    return fallback;
  }

  function getButtonCandidateLabels(el) {
    const labels = [];
    const clean = extractVisibleTextWithoutIcons(el);
    if (clean) labels.push(clean);

    const aria = normalizeText(el.getAttribute && el.getAttribute('aria-label'));
    if (aria && !labels.includes(aria)) labels.push(aria);

    const title = normalizeText(el.getAttribute && el.getAttribute('title'));
    if (title && !labels.includes(title)) labels.push(title);

    return labels;
  }

  function hasVisibleGeometry(el, style) {
    const rect = el.getBoundingClientRect();
    if (rect.width >= 4 && rect.height >= 4) return true;
    if (el.offsetWidth >= 4 && el.offsetHeight >= 4) return true;

    const rects = el.getClientRects ? el.getClientRects() : null;
    if (rects && rects.length > 0) {
      for (const r of rects) {
        if (r.width >= 4 && r.height >= 4) return true;
      }
    }

    if (style && (style.display === 'contents' || el.children.length > 0)) {
      for (const child of el.children) {
        const cr = child.getBoundingClientRect();
        if (cr.width >= 4 && cr.height >= 4) return true;
      }
    }
    return false;
  }

  function isHiddenByAncestors(el) {
    let cur = el;
    let inDialogOverlay = false;
    while (cur && cur.nodeType === Node.ELEMENT_NODE && cur !== document.documentElement) {
      if (cur.hasAttribute('hidden') || cur.hasAttribute('inert')) {
        return true;
      }
      const role = cur.getAttribute('role') || '';
      const cls = typeof cur.className === 'string' ? cur.className : '';
      if (role === 'dialog' || role === 'alertdialog' || cls.includes('cdk-overlay-pane')) {
        inDialogOverlay = true;
      }
      if (cur.getAttribute('aria-hidden') === 'true' && !inDialogOverlay) {
        return true;
      }
      const st = window.getComputedStyle(cur);
      if (!st || st.display === 'none' || st.visibility === 'hidden' || st.visibility === 'collapse') {
        return true;
      }
      // In inactive/minimized tabs Chromium pauses enter animations at opacity:0 until focused,
      // so only reject opacity:0 when the document is actually visible.
      if (!document.hidden && parseFloat(st.opacity) === 0) {
        const hasAnim = st.animationName && st.animationName !== 'none';
        const hasTrans = st.transitionDuration && st.transitionDuration !== '0s';
        if (!hasAnim && !hasTrans) return true;
      }
      cur = cur.parentElement;
    }
    return false;
  }

  function isElementVisible(el, { ignoreDisabled = false } = {}) {
    if (!el || !el.isConnected) return false;
    if (!ignoreDisabled && (el.disabled || (el.getAttribute && el.getAttribute('aria-disabled') === 'true'))) {
      return false;
    }
    if (el.getAttribute && el.getAttribute('aria-hidden') === 'true') return false;
    if (typeof el.closest === 'function' && el.closest('[hidden], [inert]')) return false;

    const style = window.getComputedStyle(el);
    if (!style || style.display === 'none' || style.visibility === 'hidden' || style.visibility === 'collapse') {
      return false;
    }

    // In background tabs or minimized Chrome windows, Chromium may defer layout boxes (0x0 rects),
    // so validate via ancestor CSS visibility instead of rejecting on geometry alone.
    // Still skip elements explicitly collapsed to 0px via CSS so idle spinners never stick.
    if (document.hidden) {
      if (style.display !== 'contents' && (style.width === '0px' || style.height === '0px')) {
        return false;
      }
      return !isHiddenByAncestors(el);
    }

    if (isHiddenByAncestors(el)) return false;

    return hasVisibleGeometry(el, style);
  }

  function collectButtons(root, out = [], seen = new Set()) {
    if (!root || !root.querySelectorAll) return out;
    const candidates = root.querySelectorAll(BUTTON_SELECTOR);
    for (const btn of candidates) {
      if (!seen.has(btn)) {
        seen.add(btn);
        out.push(btn);
      }
    }
    const allNodes = root.querySelectorAll('*');
    for (const node of allNodes) {
      if (node.shadowRoot) {
        collectButtons(node.shadowRoot, out, seen);
      }
    }
    return out;
  }

  function findPromptContainer(btn) {
    let best = btn.parentElement || btn;
    let cur = btn.parentElement;
    for (let depth = 0; depth < 9 && cur && cur !== document.body && cur !== document.documentElement; depth++) {
      const role = (cur.getAttribute && cur.getAttribute('role')) || '';
      const tag = (cur.tagName || '').toLowerCase();
      const testId = ((cur.getAttribute && cur.getAttribute('data-testid')) || '').toLowerCase();
      const className = typeof cur.className === 'string' ? cur.className.toLowerCase() : '';
      if (
        role === 'dialog' ||
        role === 'alertdialog' ||
        tag.includes('dialog') ||
        tag.includes('consent') ||
        tag.includes('approval') ||
        tag.includes('permission') ||
        tag.includes('confirmation') ||
        tag.includes('tool-call') ||
        tag.includes('tool_call') ||
        tag.includes('mcp') ||
        testId.includes('tool') ||
        testId.includes('approval') ||
        testId.includes('permission') ||
        testId.includes('confirm') ||
        className.includes('approval') ||
        className.includes('permission') ||
        className.includes('consent') ||
        className.includes('confirmation')
      ) {
        best = cur;
        break;
      }

      const btnCount = cur.querySelectorAll ? cur.querySelectorAll(BUTTON_SELECTOR).length : 0;
      const txtLen = String(cur.innerText || cur.textContent || '').trim().length;
      if (btnCount >= 2 && btnCount <= 10 && txtLen <= 1200) {
        best = cur;
      } else if (txtLen > 20 && txtLen <= 900 && btnCount <= 8) {
        best = cur;
      }
      cur = cur.parentElement;
    }
    return best;
  }

  function hasSiblingDenyOrStrongButton(btn, container) {
    const scopes = [];
    if (container) scopes.push(container);
    let cur = btn.parentElement;
    for (let depth = 0; depth < 5 && cur && cur !== document.body && cur !== document.documentElement; depth++) {
      if (!scopes.includes(cur)) scopes.push(cur);
      cur = cur.parentElement;
    }

    for (const scope of scopes) {
      if (!scope || !scope.querySelectorAll) continue;
      const buttons = scope.querySelectorAll(BUTTON_SELECTOR);
      if (buttons.length > 14) continue;
      for (const other of buttons) {
        if (other === btn || !isElementVisible(other)) continue;
        const otherLabels = getButtonCandidateLabels(other);
        for (const lbl of otherLabels) {
          if (!lbl || lbl.length > 64) continue;
          if (PAIRED_DENY_RE.test(lbl) || STRONG_APPROVAL_RE.test(lbl)) {
            return true;
          }
        }
      }
    }
    return false;
  }

  function extractSnippet(container) {
    if (!container) return '';
    const raw = String(container.innerText || container.textContent || '');
    const lines = raw
      .split(/\r?\n/)
      .map((line) => line.replace(ICON_LIGATURE_RE, ' ').replace(/\s+/g, ' ').trim())
      .filter((line) => {
        if (!line || line.length < 2) return false;
        const norm = normalizeText(line);
        return !STRIP_LINE_RE.test(norm);
      });

    const joined = lines.slice(0, 3).join(' · ');
    if (joined.length > 150) {
      return joined.slice(0, 147).trimEnd() + '...';
    }
    return joined;
  }

  function classifyButtonApproval(btn) {
    const labels = getButtonCandidateLabels(btn);
    for (const label of labels) {
      if (!label || label.length > 64) continue;

      if (STRONG_APPROVAL_RE.test(label)) {
        const container = findPromptContainer(btn);
        return { btn, container, matchedLabel: label, priority: 3 };
      }

      if (PAIRED_ALLOW_RE.test(label)) {
        const container = findPromptContainer(btn);
        if (hasSiblingDenyOrStrongButton(btn, container)) {
          return { btn, container, matchedLabel: label, priority: 2 };
        }
      }

      if (CONTEXTUAL_CONFIRM_RE.test(label)) {
        const container = findPromptContainer(btn);
        if (
          hasSiblingDenyOrStrongButton(btn, container) &&
          TOOL_APPROVAL_CONTEXT_RE.test(String((container && (container.innerText || container.textContent)) || ''))
        ) {
          return { btn, container, matchedLabel: label, priority: 1 };
        }
      }
    }
    return null;
  }

  function findActiveApprovalPrompts(buttons) {
    const byContainer = new Map();
    for (const btn of buttons) {
      if (!isElementVisible(btn)) continue;
      const hit = classifyButtonApproval(btn);
      if (!hit) continue;
      const key = hit.container || hit.btn;
      const prev = byContainer.get(key);
      if (!prev || hit.priority > prev.priority) {
        byContainer.set(key, hit);
      }
    }
    return Array.from(byContainer.values());
  }

  function detectStreamingButton(buttons, platform) {
    for (const btn of buttons) {
      if (!isElementVisible(btn)) continue;

      const testId = normalizeText(btn.getAttribute && btn.getAttribute('data-testid'));
      if (testId === 'stop-button' || testId === 'stop-streaming-button' || testId === 'pause-task-button' || testId === 'stop-task-button') {
        return true;
      }

      const aria = normalizeText(btn.getAttribute && btn.getAttribute('aria-label'));
      const title = normalizeText(btn.getAttribute && btn.getAttribute('title'));
      const text = extractVisibleTextWithoutIcons(btn);
      const cls = typeof btn.className === 'string' ? btn.className.toLowerCase() : '';

      for (const lbl of [aria, title, text]) {
        if (lbl && STOP_PHRASE_RE.test(lbl)) {
          return true;
        }
      }

      // Gemini send-button transforms into a stop button (class="send-button stop" / .stop-icon / fonticon="stop")
      if (platform === 'Gemini') {
        const isSendBtn = cls.includes('send-button') || Boolean(btn.closest && btn.closest('.send-button-container, .input-area-container'));
        if (isSendBtn) {
          if (
            cls.includes('stop') ||
            aria === 'stop' ||
            title === 'stop' ||
            Boolean(btn.querySelector && btn.querySelector('.stop-icon, [fonticon="stop"], [data-mat-icon-name="stop"]'))
          ) {
            return true;
          }
        }
      }

      // Composer / task-control "Stop" or "Pause" buttons (excluding audio/video players)
      if ((aria === 'stop' || title === 'stop' || aria === 'pause' || title === 'pause') &&
          !(btn.closest && btn.closest('audio, video, [class*="audio"], [class*="player"], [class*="tts"]'))) {
        if (btn.closest && btn.closest('form, fieldset, [class*="composer"], [class*="input-area"], [class*="prompt"], [class*="task"], [class*="agent"]')) {
          return true;
        }
      }
    }
    return false;
  }

  function isCompletedProgressBar(el) {
    const mode = normalizeText(el.getAttribute && el.getAttribute('mode'));
    const valNowRaw = el.getAttribute && el.getAttribute('aria-valuenow');
    const valMaxRaw = el.getAttribute && el.getAttribute('aria-valuemax');
    if (valNowRaw !== null && valNowRaw !== '') {
      const valNow = Number(valNowRaw);
      const valMax = valMaxRaw !== null && valMaxRaw !== '' ? Number(valMaxRaw) : 100;
      if (Number.isFinite(valNow) && Number.isFinite(valMax) && valMax > 0 && valNow >= valMax) {
        return true;
      }
      // Determinate static progress bar (e.g. quota meter) outside indeterminate mode
      if (mode === 'determinate' && valNow <= 0) return true;
    }
    return false;
  }

  function detectStrongStreamingDom() {
    if (!document.body) return false;
    const nodes = document.body.querySelectorAll(STREAMING_INDICATOR_SELECTOR);
    for (const el of nodes) {
      if (el.closest && el.closest('nav, aside, [role="navigation"], mat-sidenav, .sidenav')) continue;
      if (!isElementVisible(el, { ignoreDisabled: true })) continue;
      return true;
    }
    return false;
  }

  function isRelevantAriaBusyElement(el) {
    if (!el || el.getAttribute('aria-busy') !== 'true') return false;
    if (el.closest && el.closest(IGNORED_BUSY_SELECTOR)) return false;
    if (el.matches && el.matches(ASSISTANT_RESPONSE_SELECTOR)) return true;
    const tag = String(el.tagName || '').toLowerCase();
    const cls = typeof el.className === 'string' ? el.className : '';
    const testId = String((el.getAttribute && (el.getAttribute('data-testid') || el.getAttribute('data-test-id'))) || '');
    return VALID_ARIA_BUSY_TOKEN_RE.test(`${tag} ${cls} ${testId}`);
  }

  function describeBusyElement(el) {
    const tag = String(el.tagName || 'el').toLowerCase();
    const cls = typeof el.className === 'string'
      ? el.className.trim().split(/\s+/).filter(Boolean).slice(0, 2).join('.')
      : '';
    const suffix = el.getAttribute && el.getAttribute('aria-busy') === 'true' ? '[aria-busy]' : '';
    return (cls ? `${tag}.${cls}` : tag) + suffix;
  }

  function detectBusyWorkReason() {
    if (!document.body) return '';
    const nodes = document.body.querySelectorAll(BUSY_SELECTOR);
    for (const el of nodes) {
      // Ignore sidebar / nav chrome / unrelated live-region cards / hidden off-screen spinners
      if (el.closest && el.closest('nav, aside, [role="navigation"], mat-sidenav, .sidenav')) continue;
      if (el.closest && el.closest(IGNORED_BUSY_SELECTOR)) continue;
      if (el.closest && !el.closest(CHAT_WORK_SCOPE_SELECTOR)) continue;
      const isSpinner = Boolean(el.matches && el.matches(SPINNER_BUSY_SELECTOR));
      if (!isSpinner && !isRelevantAriaBusyElement(el)) continue;
      if (!isElementVisible(el, { ignoreDisabled: true })) continue;
      if (el.matches && el.matches('mat-progress-bar, [role="progressbar"]') && isCompletedProgressBar(el)) {
        continue;
      }
      return describeBusyElement(el);
    }
    return '';
  }

  function inspectPageState() {
    const platform = detectPlatform();
    if (structureDirty || Date.now() - lastFullScanAt > 15000) {
      cachedButtons = document.body ? collectButtons(document.body) : [];
      structureDirty = false;
      lastFullScanAt = Date.now();
    }
    const buttons = cachedButtons.filter(btn => btn.isConnected);
    const approvals = findActiveApprovalPrompts(buttons);
    const hasStopBtn = detectStreamingButton(buttons, platform);
    const hasStreamingDom = !hasStopBtn && detectStrongStreamingDom();
    const streaming = hasStopBtn || hasStreamingDom;
    // Generic spinners/progressbars only KEEP an active turn alive (e.g. Task Mode pauses),
    // never START a turn on their own (so opening/switching conversations never triggers Finished).
    const busyReason = !streaming ? detectBusyWorkReason() : '';
    const busy = Boolean(busyReason);
    const workingReason = hasStopBtn ? 'stop-btn' : hasStreamingDom ? 'streaming-dom' : (turnId && busy ? busyReason : '');
    const working = streaming || (Boolean(turnId) && busy);
    const now = Date.now();
    const quietMs = lastContentMutationAt > 0 ? Math.max(0, now - lastContentMutationAt) : 99999;
    const isEmptyLanding = isNewChatLandingPath(location.pathname, platform) && !hasAnyAssistantResponseNode();
    return {
      platform,
      approvals,
      hasActiveApproval: approvals.length > 0,
      streaming,
      busy,
      working,
      workingReason,
      isEmptyLanding,
      quietMs,
      title: document.title || platform,
      tabFocused: !document.hidden && document.hasFocus(),
      timestamp: now
    };
  }

  function snapshotKey(s) {
    const quietMs = Number(s.quietMs) || 0;
    const elapsedMs = s.stoppedAt > 0 ? Math.max(0, s.timestamp - s.stoppedAt) : 0;
    const settleBucket = s.phase === 'settling'
      ? [
          elapsedMs >= SETTLE_MS ? 1 : 0,
          quietMs >= QUIET_MS ? 1 : 0,
          Math.min(4, Math.floor(quietMs / 800))
        ]
      : null;
    return JSON.stringify([s.route, s.turnId, s.phase, s.stoppedAt, settleBucket, s.approvals.map(a => a.id), s.freezeLock, s.tabFocused]);
  }

  function publishSnapshot(snapshot) {
    if (disposed || sending) return;
    const key = snapshotKey(snapshot);
    if (key === lastAckKey && Date.now() - lastSentAt < 10000) return;
    sending = true;
    lastSentAt = Date.now();
    try {
      chrome.runtime.sendMessage({ type: 'WATCH_STATE', snapshot }, res => {
        sending = false;
        const error = chrome.runtime.lastError;
        if (!error && res && res.ok) {
          lastAckKey = key;
          lastSendError = '';
        } else {
          lastSendError = error ? 'message-failed' : 'not-acknowledged';
        }
        if (lastSnapshot && snapshotKey(lastSnapshot) !== key) publishSnapshot(lastSnapshot);
      });
    } catch (_err) {
      sending = false;
      lastSendError = 'context-unavailable';
    }
  }

  function scanDom(publish = true) {
    if (disposed || !document.body || pageHidden) return null;
    handleRouteTransitionIfNeeded(detectPlatform(), Date.now());
    if (scanTimer) { clearTimeout(scanTimer); scanTimer = null; }
    if (settleTimer) { clearTimeout(settleTimer); settleTimer = null; }
    const state = inspectPageState();
    const now = state.timestamp;
    lastScanAt = now;
    const current = new Set(state.approvals.map(match => match.container || match.btn));
    const usedIds = new Set();
    const previousEntries = [...activePromptSignatures.entries()];
    const approvals = [];
    for (const match of state.approvals) {
      const key = match.container || match.btn;
      const snippet = extractSnippet(match.container);
      const signature = match.matchedLabel + '::' + snippet;
      let entry = activePromptSignatures.get(key);
      if (!entry || entry.signature !== signature) {
        const replacement = previousEntries.find(([oldKey, old]) => !current.has(oldKey) && !usedIds.has(old.id) && old.signature === signature);
        entry = replacement ? replacement[1] : { id: crypto.randomUUID(), signature, snippet, label: match.matchedLabel };
        activePromptSignatures.set(key, entry);
      }
      usedIds.add(entry.id);
      approvals.push(entry);
    }
    for (const key of activePromptSignatures.keys()) if (!current.has(key)) activePromptSignatures.delete(key);
    hasActivePrompt = approvals.length > 0;

    if (state.streaming) {
      if (!turnId || phase === 'finished') { turnId = crypto.randomUUID(); sawStreaming = false; }
      sawStreaming = true;
    }
    if (hasActivePrompt) {
      if (!turnId || phase === 'finished') { turnId = crypto.randomUUID(); sawStreaming = state.streaming; }
      phase = 'approval';
      stoppedAt = 0;
    } else if (state.streaming || (turnId && phase !== 'finished' && state.busy)) {
      phase = 'working';
      stoppedAt = 0;
    } else if (turnId && sawStreaming && phase !== 'finished') {
      if (phase !== 'settling') stoppedAt = now;
      phase = 'settling';
    } else if (phase !== 'finished') {
      phase = 'idle';
      turnId = null;
      stoppedAt = 0;
      sawStreaming = false;
    }
    lastSnapshot = {
      watcherId, watcherStartedAt, seq: ++sequence, route: location.pathname,
      turnId, phase, stoppedAt, sawStreaming, approvals,
      platform: state.platform, title: state.title, tabFocused: state.tabFocused,
      timestamp: now, quietMs: state.quietMs, freezeLock: freezeLockStatus, lastSendError,
      workingReason: phase === 'working' ? state.workingReason : ''
    };
    if (publish) publishSnapshot(lastSnapshot);
    if (phase === 'settling' && sawStreaming && turnId && stoppedAt > 0 && !hasActivePrompt) {
      const remainingSettle = Math.max(0, SETTLE_MS - (now - stoppedAt));
      const remainingQuiet = Math.max(0, QUIET_MS - state.quietMs);
      const waitMs = Math.max(remainingSettle, remainingQuiet);
      if (waitMs > 0) {
        settleTimer = setTimeout(() => { settleTimer = null; scanDom(); }, waitMs + 80);
      }
    }
    return lastSnapshot;
  }

  function isContentMutationTarget(node) {
    const el = node && node.nodeType === Node.ELEMENT_NODE ? node : (node && node.parentElement);
    if (!el || !el.closest) return false;
    // Ignore user typing inside composer inputs or unrelated sidebars/tooltips
    if (el.closest('textarea, input, [contenteditable="true"], nav, aside, [role="navigation"], mat-sidenav, .cdk-overlay-container')) {
      return false;
    }
    return Boolean(el.closest(CHAT_WORK_SCOPE_SELECTOR));
  }

  function scheduleScan(mutations) {
    if (disposed) return;
    const now = Date.now();

    if (Array.isArray(mutations)) {
      const structureChanged = mutations.some(m => (m.type === 'childList' &&
        [...m.addedNodes, ...m.removedNodes].some(n => n.nodeType === Node.ELEMENT_NODE)) ||
        (m.type === 'attributes' && ['role','type'].includes(m.attributeName)));
      if (structureChanged) structureDirty = true;
      for (const m of mutations) {
        if (m.type === 'characterData' || (m.type === 'childList' && (m.addedNodes.length > 0 || m.removedNodes.length > 0))) {
          if (isContentMutationTarget(m.target)) {
            lastContentMutationAt = now;
            break;
          }
        }
      }
      // Streaming text alone updates the quiet clock; periodic scans reconcile controls.
      if (!structureChanged && !mutations.some(m => m.type === 'attributes' ||
          ((m.target.nodeType === Node.ELEMENT_NODE ? m.target : m.target.parentElement)?.closest(BUTTON_SELECTOR)))) return;
    }

    // In background/minimized tabs Chrome aggressively throttles setTimeout (1s–60s),
    // so always coalesce via microtask while document.hidden is true instead of falling back to setTimeout.
    if (document.hidden || now - lastScanAt >= 100) {
      if (!microtaskScheduled) {
        microtaskScheduled = true;
        Promise.resolve().then(() => {
          microtaskScheduled = false;
          scanDom();
        });
      }
      return;
    }
    if (scanTimer) return;
    scanTimer = setTimeout(() => { scanTimer = null; scanDom(); }, 140);
  }

  function flushBackgroundPageFrames() {
    if (!document.hidden) return;
    try {
      window.dispatchEvent(new Event('__vb_flush_raf'));
    } catch (_err) {}
  }

  const onRuntimeMessage = (msg, _sender, sendResponse) => {
    if (disposed || !msg || typeof msg !== 'object') return false;
    if (msg.type === 'PING_SCAN' || msg.type === 'VERIFY_RESPONSE_DONE') {
      flushBackgroundPageFrames();
      const snapshot = scanDom(false);
      sendResponse({ ok: Boolean(snapshot), snapshot });
      return false;
    }
    if (msg.type === 'TURN_FINISHED') {
      if (turnId === msg.turnId && phase === 'settling') {
        phase = 'finished';
        sawStreaming = false;
        if (settleTimer) { clearTimeout(settleTimer); settleTimer = null; }
      }
      sendResponse({ ok: true });
      return false;
    }
    return false;
  };

  if (chrome && chrome.runtime && chrome.runtime.onMessage) {
    chrome.runtime.onMessage.addListener(onRuntimeMessage);
  }

  const observer = new MutationObserver(scheduleScan);
  observer.observe(document.documentElement || document.body, {
    childList: true,
    characterData: true,
    subtree: true,
    attributes: true,
    attributeFilter: [
      'role',
      'type',
      'aria-hidden',
      'aria-disabled',
      'aria-label',
      'aria-busy',
      'aria-valuenow',
      'data-testid',
      'data-is-streaming',
      'title',
      'fonticon',
      'disabled',
      'class',
      'style',
      'hidden',
      'inert'
    ]
  });

  const onFocus = () => { scheduleScan(); };

  document.addEventListener('animationend', scheduleScan, true);
  document.addEventListener('transitionend', scheduleScan, true);
  window.addEventListener('focus', onFocus);
  document.addEventListener('visibilitychange', scheduleScan);

  const sweepInterval = setInterval(() => scanDom(), 5000);

  // Lightweight per-tab Web Lock: opts open AI chat tabs out of Chromium's 5-minute Page Freezing
  // without extra permissions, background ports, or audio hacks (released on pagehide/cleanup).
  let releaseFreezeLock = null;
  let lockController = null;
  function acquireAntiFreezeWebLock() {
    if (disposed || pageHidden || releaseFreezeLock || lockController) return;
    if (!navigator.locks || typeof navigator.locks.request !== 'function') { freezeLockStatus = 'unsupported'; return; }
    const controller = new AbortController();
    lockController = controller;
    freezeLockStatus = 'pending';
    try { navigator.locks.request('latch-chat-notifier-keepalive-' + watcherId,
      { mode: 'exclusive', signal: controller.signal }, () => new Promise(resolve => {
        if (disposed || pageHidden || lockController !== controller) { resolve(); return; }
        releaseFreezeLock = resolve;
        freezeLockStatus = 'acquired';
      })).catch(() => {
        if (lockController === controller) freezeLockStatus = 'unavailable';
      }).finally(() => {
        if (lockController === controller) { lockController = null; releaseFreezeLock = null; }
      }); } catch (_err) { lockController = null; freezeLockStatus = 'unavailable'; }
  }
  function releaseAntiFreezeWebLock() {
    const controller = lockController;
    lockController = null;
    if (controller) controller.abort();
    if (releaseFreezeLock) releaseFreezeLock();
    releaseFreezeLock = null;
    freezeLockStatus = 'released';
  }
  const onPageHide = () => { pageHidden = true; releaseAntiFreezeWebLock(); };
  const onPageShow = () => { pageHidden = false; acquireAntiFreezeWebLock(); scheduleScan(); };

  window.addEventListener('pagehide', onPageHide);
  window.addEventListener('pageshow', onPageShow);
  acquireAntiFreezeWebLock();

  window.__latchNotifierCleanup = () => {
    disposed = true;
    observer.disconnect();
    clearInterval(sweepInterval);
    if (scanTimer) clearTimeout(scanTimer);
    if (settleTimer) clearTimeout(settleTimer);
    releaseAntiFreezeWebLock();
    document.removeEventListener('animationend', scheduleScan, true);
    document.removeEventListener('transitionend', scheduleScan, true);
    window.removeEventListener('focus', onFocus);
    document.removeEventListener('visibilitychange', scheduleScan);
    window.removeEventListener('pagehide', onPageHide);
    window.removeEventListener('pageshow', onPageShow);
    if (chrome && chrome.runtime && chrome.runtime.onMessage) {
      try {
        chrome.runtime.onMessage.removeListener(onRuntimeMessage);
      } catch (_err) {}
    }
  };

  // Initial pass
  scheduleScan();
})();
