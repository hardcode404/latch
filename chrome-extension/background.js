/* Latch Chat Notifier — MV3 Service Worker (Latch Desktop Toast primary + Chrome fallback) */
'use strict';

const LATCH_NOTIFIER_URL = 'http://127.0.0.1:3789';
const WORKER_PROTOCOL_VERSION = 18;
importScripts('notifier-state.js');
const ACTIVE_POLL_INTERVAL_MS = 2000;
const KEEPALIVE_ALARM_NAME = 'latch-poll-chat-tabs';
const SESSION_TOASTS_KEY = 'latchActiveToasts';
const SUPPORTED_CHAT_URL_PATTERNS = [
  'https://gemini.google.com/*',
  'https://claude.ai/*',
  'https://chatgpt.com/*',
  'https://chat.openai.com/*'
];

const VALID_PRESETS = ['marimba', 'cadence', 'kalimba', 'ripple', 'bowl'];

function normalizePreset(raw, fallback = 'marimba') {
  const key = String(raw || '').trim().toLowerCase();
  return VALID_PRESETS.includes(key) ? key : fallback;
}

const DEFAULT_SETTINGS = {
  enabled: true,
  notifyDesktop: true,
  soundEnabled: true,
  volume: 0.65,
  soundPreset: 'marimba',
  doneSoundPreset: 'cadence',
  onlyWhenUnfocused: false,
  notifyResponseDone: true,
  cooldownSec: 3
};

const OFFSCREEN_PATH = 'offscreen.html';
const memoryNotifTargets = new Map();
// Map<tabId, { id, kind, target }>
const activeTabToasts = new Map();
const activeToastListeners = new Set();
const lastWindowNormalState = new Map();
const watchQueues = new Map();
const watchStates = new Map();
const scanInFlight = new Set();
const scanFailures = new Map();
const injectionInFlight = new Set();
const WATCH_KEY = 'vbWatch:';
const DIAG_KEY = 'vbNotifierDiagnostics';
let diagTail = Promise.resolve();
let toastTail = Promise.resolve();
function diagnostic(type, tabId, detail = '') {
  const item = { at: Date.now(), type, tabId: tabId || null, detail: String(detail).slice(0, 100) };
  diagTail = diagTail.catch(() => {}).then(async () => {
    const stored = await chrome.storage.local.get(DIAG_KEY);
    const entries = Array.isArray(stored[DIAG_KEY]) ? stored[DIAG_KEY] : [];
    await chrome.storage.local.set({ [DIAG_KEY]: [...entries.slice(-99), item] });
  });
  return diagTail.catch(() => {});
}
function enqueueTab(tabId, task) {
  const next = (watchQueues.get(tabId) || Promise.resolve()).catch(() => {}).then(task);
  watchQueues.set(tabId, next);
  next.finally(() => { if (watchQueues.get(tabId) === next) watchQueues.delete(tabId); }).catch(() => {});
  return next;
}
async function readWatch(tabId) {
  if (watchStates.has(tabId)) return watchStates.get(tabId);
  const key = WATCH_KEY + tabId;
  const data = await chrome.storage.session.get(key);
  const state = data[key] || null;
  watchStates.set(tabId, state);
  return state;
}
async function writeWatch(tabId, state) {
  await chrome.storage.session.set({ [WATCH_KEY + tabId]: state });
  watchStates.set(tabId, state);
}
async function processSnapshot(tab, snapshot) {
  if (!tab || !tab.id || !snapshot) return { ok: false };
  return enqueueTab(tab.id, async () => {
    const tabId = tab.id;
    await restoreActiveToastListeners();
    const previous = await readWatch(tabId);
    const state = VBNotifierState.reconcile(previous, snapshot);
    if (!state) return { ok: true, stale: true };
    await writeWatch(tabId, state);
    if (!previous || previous.phase !== state.phase || previous.turnId !== state.turnId) {
      diagnostic('state', tabId, state.phase + (state.workingReason ? ' (' + state.workingReason + ')' : ''));
    }
    if (snapshot.lastSendError && (!previous || previous.lastSendError !== snapshot.lastSendError)) {
      diagnostic('watcher-message-error', tabId, snapshot.lastSendError);
    }
    const scopeChanged = previous && (previous.watcherId !== state.watcherId ||
      (previous.route !== state.route && !VBNotifierState.isPreservedTurnAcrossRoute(previous, state)));
    if (scopeChanged) await dismissLatchToastForTab(tabId);
    else {
      await dismissLatchToastForTab(tabId, entry =>
        (entry.kind === 'approval' && !state.activeIds.includes(entry.eventId)) ||
        (entry.kind === 'done' && (state.phase === 'working' || state.phase === 'approval' || (previous && !previous.tabFocused && state.tabFocused))));
    }
    const settings = await getSettings();
    await setPendingBadge(tabId, settings.enabled && state.activeIds.length > 0);
    for (const event of Object.values(state.events)) {
      if (event.status !== 'pending' || event.nextAt > Date.now()) continue;
      if (Date.now() - state.timestamp > 10000) break;
      // Preserve the event before making an external request; event IDs are idempotency keys.
      diagnostic(event.attempts ? 'retry' : 'detected', tabId, event.kind);
      const platform = state.platform || 'AI Chat';
      const title = cleanChatTitle(state.title, platform);
      let result;
      try {
        result = await triggerAlert({
          eventId: event.id, kind: event.kind, platform,
          title: platform + (event.kind === 'done' ? ' Finished' : ' Approval Needed'),
          message: event.kind === 'done' ? title + ' finished generating its response.' :
            (event.snippet ? title + ': ' + event.snippet : title + ' is waiting for your approval.'),
          sender: { tab }, tabFocused: state.tabFocused
        });
      } catch (_err) { result = { ok: false, error: 'delivery-exception' }; }
      state.events[event.id] = VBNotifierState.completeAttempt(event, result);
      await writeWatch(tabId, state);
      const outcome = state.events[event.id];
      diagnostic(outcome.status, tabId, event.kind + ': ' + outcome.outcome);
    }
    const verified = state.turnId ? state.events['done-' + state.turnId] : null;
    if (verified && verified.status !== 'pending' && state.phase === 'settling') {
      chrome.tabs.sendMessage(tabId, { type: 'TURN_FINISHED', turnId: state.turnId }).catch(() => {});
    }
    return { ok: true };
  });
}
async function getDiagnostics() {
  const session = await chrome.storage.session.get(null);
  const stored = await chrome.storage.local.get(DIAG_KEY);
  const tabs = Object.entries(session).filter(([k,v]) => k.startsWith(WATCH_KEY) && v).map(([k,v]) => ({
    tabId: Number(k.slice(WATCH_KEY.length)), platform: v.platform, phase: v.phase,
    lastScan: v.timestamp, freezeLock: v.freezeLock, error: v.lastSendError,
    workingReason: v.workingReason || '',
    hasTurnOutput: Boolean(v.hasTurnOutput),
    isEmptyLanding: Boolean(v.isEmptyLanding),
    pending: Object.values(v.events || {}).filter(e => e.status === 'pending').length,
    failed: Object.values(v.events || {}).filter(e => e.status === 'failed').length
  }));
  return { tabs, events: (stored[DIAG_KEY] || []).slice(-25).reverse() };
}
let activePollTimer = null;
let pollInFlight = false;

function persistActiveTabToasts() {
  const serialized = Object.fromEntries(activeTabToasts);
  toastTail = toastTail.catch(() => {}).then(() => chrome.storage.session.set({ [SESSION_TOASTS_KEY]: serialized }));
  return toastTail.catch(() => {});
}
let toastRestore = null;
function restoreActiveToastListeners() {
  if (toastRestore) return toastRestore;
  toastRestore = (async () => {
    const stored = await chrome.storage.session.get(SESSION_TOASTS_KEY);
    for (const entry of Object.values(stored[SESSION_TOASTS_KEY] || {})) {
      if (!entry || !entry.id || !entry.target || !entry.target.tabId) continue;
      try { await chrome.tabs.get(entry.target.tabId); } catch (_err) { continue; }
      if (!activeTabToasts.has(entry.id)) activeTabToasts.set(entry.id, entry);
      if (entry.via !== 'chrome') listenForLatchToastClick(entry.id, entry.target);
    }
  })().catch(() => {});
  return toastRestore;
}

function stopActiveTabPolling() {
  if (activePollTimer) {
    clearInterval(activePollTimer);
    activePollTimer = null;
  }
}

function ensureActiveTabPolling() {
  if (activePollTimer) return;
  activePollTimer = setInterval(() => {
    pollOpenChatTabs().catch(() => {});
  }, ACTIVE_POLL_INTERVAL_MS);
}

function ensureKeepaliveAlarm() {
  try {
    if (!chrome.alarms || !chrome.alarms.create) return;
    chrome.alarms.get(KEEPALIVE_ALARM_NAME, (existing) => {
      void chrome.runtime.lastError;
      if (!existing) {
        chrome.alarms.create(KEEPALIVE_ALARM_NAME, { periodInMinutes: 0.5 });
      }
    });
  } catch (_err) {}
}

function protectChatTabFromDiscard(tab) {
  if (!tab || !tab.id || tab.autoDiscardable === false) return;
  try {
    if (chrome.tabs && chrome.tabs.update) {
      chrome.tabs.update(tab.id, { autoDiscardable: false }).catch(() => {});
    }
  } catch (_err) {}
}

function injectWatchersIntoTab(tabId) {
  if (!tabId || injectionInFlight.has(tabId) || !chrome.scripting) return;
  injectionInFlight.add(tabId);
  diagnostic('reinject-watcher', tabId);
  chrome.scripting.executeScript({ target: { tabId }, world: 'MAIN', files: ['keep-alive-raf.js'] })
    .catch(() => {})
    .then(() => chrome.scripting.executeScript({ target: { tabId }, files: ['content.js'] }))
    .catch(() => diagnostic('reinjection-failed', tabId))
    .finally(() => injectionInFlight.delete(tabId));
}

function pollTab(tab) {
  if (scanInFlight.has(tab.id) || watchQueues.has(tab.id)) return;
  scanInFlight.add(tab.id);
  let expired = false;
  const timer = setTimeout(() => {
    expired = true;
    scanInFlight.delete(tab.id);
    const last = scanFailures.get(tab.id) || 0;
    if (Date.now() - last > 30000) { scanFailures.set(tab.id, Date.now()); diagnostic('scan-timeout', tab.id); }
  }, 2500);
  chrome.tabs.sendMessage(tab.id, { type: 'PING_SCAN' }, res => {
    const err = chrome.runtime.lastError;
    if (expired) return;
    clearTimeout(timer);
    scanInFlight.delete(tab.id);
    if (err) {
      if (/receiving end does not exist/i.test(String(err.message || ''))) injectWatchersIntoTab(tab.id);
      return;
    }
    if (res && res.snapshot) {
      scanFailures.delete(tab.id);
      processSnapshot(tab, res.snapshot).catch(() => diagnostic('snapshot-error', tab.id));
    } else if (res && res.ok && !res.snapshot) injectWatchersIntoTab(tab.id);
  });
}

async function pollOpenChatTabs() {
  if (pollInFlight || !chrome.tabs || !chrome.tabs.query) return;
  pollInFlight = true;
  try {
    const settings = await getSettings();
    if (!settings.enabled) {
      stopActiveTabPolling();
      return;
    }

    const tabs = await chrome.tabs.query({ url: SUPPORTED_CHAT_URL_PATTERNS });
    const liveTabs = (tabs || []).filter((t) => t && t.id && !t.discarded);
    if (liveTabs.length === 0) {
      stopActiveTabPolling();
      return;
    }

    ensureActiveTabPolling();
    for (const entry of activeTabToasts.values()) if (entry.via !== 'chrome') listenForLatchToastClick(entry.id, entry.target);

    for (const tab of liveTabs) {
      protectChatTabFromDiscard(tab);
      if (tab.status && tab.status !== 'complete') continue;
      pollTab(tab);
    }
  } catch (_err) {
    // Ignore transient query errors
  } finally {
    pollInFlight = false;
  }
}

async function dismissDoneToastIfTabFocused(tabId, windowId = null) {
  if (!tabId) return;
  try {
    const tab = await chrome.tabs.get(tabId);
    if (!tab.active) return;
    const win = await chrome.windows.get(windowId || tab.windowId);
    if (!win || !win.focused || win.state === 'minimized') return;
    await dismissLatchToastForTab(tabId, entry => entry.kind === 'done');
  } catch (_err) {}
}

async function reinjectContentScriptsIntoOpenTabs() {
  if (!chrome.scripting || !chrome.scripting.executeScript || !chrome.tabs || !chrome.tabs.query) return;
  try {
    const tabs = await chrome.tabs.query({ url: SUPPORTED_CHAT_URL_PATTERNS });
    for (const tab of tabs) {
      if (!tab || !tab.id || tab.discarded) continue;
      protectChatTabFromDiscard(tab);
      injectWatchersIntoTab(tab.id);
    }
  } catch (_err) {}
}

function rememberWindowState(windowId) {
  if (!windowId || !chrome.windows || !chrome.windows.get) return;
  chrome.windows.get(windowId)
    .then((win) => {
      if (win && win.state && win.state !== 'minimized') {
        lastWindowNormalState.set(windowId, win.state);
      }
    })
    .catch(() => {});
}

async function getSettings() {
  const stored = await chrome.storage.local.get(Object.keys(DEFAULT_SETTINGS));
  const merged = { ...DEFAULT_SETTINGS, ...stored };
  merged.soundPreset = normalizePreset(merged.soundPreset, 'marimba');
  merged.doneSoundPreset = normalizePreset(merged.doneSoundPreset, 'cadence');
  return merged;
}

function getLocalDateKey() {
  const d = new Date();
  const yyyy = d.getFullYear();
  const mm = String(d.getMonth() + 1).padStart(2, '0');
  const dd = String(d.getDate()).padStart(2, '0');
  return `${yyyy}-${mm}-${dd}`;
}

async function getStats() {
  const today = getLocalDateKey();
  const stored = await chrome.storage.local.get(['alertCount', 'alertDate', 'lastAlertAt', 'lastAlertSnippet']);
  if (stored.alertDate && stored.alertDate !== today) {
    await chrome.storage.local.set({
      alertCount: 0,
      alertDate: today,
      lastAlertAt: null,
      lastAlertSnippet: ''
    });
    return { alertCount: 0, alertDate: today, lastAlertAt: null, lastAlertSnippet: '' };
  }
  return {
    alertCount: Number(stored.alertCount) || 0,
    alertDate: stored.alertDate || today,
    lastAlertAt: stored.lastAlertAt || null,
    lastAlertSnippet: stored.lastAlertSnippet || ''
  };
}

async function recordAlertStat(snippet) {
  const today = getLocalDateKey();
  const stats = await getStats();
  await chrome.storage.local.set({
    alertCount: stats.alertCount + 1,
    alertDate: today,
    lastAlertAt: Date.now(),
    lastAlertSnippet: String(snippet || '').slice(0, 120)
  });
}

async function resetStats() {
  const today = getLocalDateKey();
  const fresh = { alertCount: 0, alertDate: today, lastAlertAt: null, lastAlertSnippet: '' };
  await chrome.storage.local.set(fresh);
  return fresh;
}

async function fetchWithTimeout(url, options = {}, timeoutMs = 1500) {
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), timeoutMs);
  try {
    return await fetch(url, {
      cache: 'no-store',
      referrerPolicy: 'no-referrer',
      ...options,
      signal: ctrl.signal
    });
  } finally {
    clearTimeout(timer);
  }
}

async function checkLatchHealth() {
  try {
    const res = await fetchWithTimeout(`${LATCH_NOTIFIER_URL}/health`, { method: 'GET' }, 1500);
    if (!res.ok) return { connected: false, error: `HTTP ${res.status}` };
    const data = await res.json();
    return { connected: Boolean(data && data.ok), ...data };
  } catch (err) {
    const msg = err && err.name === 'AbortError'
      ? 'Timed out reaching 127.0.0.1:3789'
      : String((err && err.message) || err || 'Network error');
    return { connected: false, error: msg };
  }
}

function detectBrowserProcessName() {
  const ua = typeof navigator !== 'undefined' ? String(navigator.userAgent || '') : '';
  if (/Edg\//i.test(ua)) return 'msedge';
  if (/Brave/i.test(ua)) return 'brave';
  if (/Vivaldi/i.test(ua)) return 'vivaldi';
  if (/OPR\//i.test(ua)) return 'opera';
  return 'chrome';
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

async function focusTabTarget(target) {
  if (!target || !target.tabId) return;
  try {
    let tabId = target.tabId;
    let windowId = target.windowId;
    try {
      const liveTab = await chrome.tabs.get(tabId);
      if (liveTab && liveTab.windowId) {
        windowId = liveTab.windowId;
      }
    } catch (_err) {
      return; // Tab was closed
    }

    // Step 1: Activate the target tab first so Chrome updates the window title before restoring
    await chrome.tabs.update(tabId, { active: true });

    if (windowId) {
      let winState = '';
      try {
        const win = await chrome.windows.get(windowId);
        winState = (win && win.state) || '';
      } catch (_err) {}

      if (winState === 'minimized') {
        const restoreState = lastWindowNormalState.get(windowId) || 'normal';
        const targetState = restoreState === 'maximized' || restoreState === 'fullscreen' ? restoreState : 'normal';
        // Step 2a: Un-minimize first without combining focused:true (Chromium on Windows can drop one)
        await chrome.windows.update(windowId, { state: targetState });
        await sleep(70);
        // Step 2b: Raise & focus the restored window
        await chrome.windows.update(windowId, { focused: true });
      } else {
        await chrome.windows.update(windowId, { focused: true });
      }

      // Brief retry in case Windows was still completing foreground handoff from the overlay
      setTimeout(() => {
        chrome.windows.get(windowId)
          .then(async (win) => {
            if (!win || (win.focused && win.state !== 'minimized')) return;
            if (win.state === 'minimized') {
              const targetState = lastWindowNormalState.get(windowId) === 'maximized' ? 'maximized' : 'normal';
              await chrome.windows.update(windowId, { state: targetState });
              await sleep(60);
            }
            await chrome.windows.update(windowId, { focused: true });
          })
          .catch(() => {});
      }, 180);
    }

    await setPendingBadge(tabId, false);
  } catch (_err) {
    // Tab or window may have been closed
  }
}

function listenForLatchToastClick(toastId, target, errCount = 0, isContinuation = false) {
  if (!toastId || !target || !target.tabId) return;
  if (!isContinuation) {
    if (activeToastListeners.has(toastId)) return;
    activeToastListeners.add(toastId);
  }

  const finishListener = (removeEntry = false) => {
    activeToastListeners.delete(toastId);
    if (removeEntry) {
      const cur = activeTabToasts.get(toastId);
      if (cur && cur.id === toastId) {
        activeTabToasts.delete(toastId);
        persistActiveTabToasts();
      }
    }
  };

  fetch(`${LATCH_NOTIFIER_URL}/events/${encodeURIComponent(toastId)}`, {
    cache: 'no-store',
    referrerPolicy: 'no-referrer'
  })
    .then((res) => { if (!res.ok) throw Error('click-listener HTTP ' + res.status); return res.json(); })
    .then((data) => {
      const cur = activeTabToasts.get(toastId);
      if (!cur || cur.id !== toastId) {
        finishListener(false);
        return;
      }
      if (data && data.reason === 'timeout') {
        // Keep long-polling indefinitely while the minimized pinned header stays alive
        listenForLatchToastClick(toastId, target, 0, true);
        return;
      }
      finishListener(true);
      if (data && data.clicked) {
        focusTabTarget(target);
      }
    })
    .catch(() => {
      const cur = activeTabToasts.get(toastId);
      if (!cur || cur.id !== toastId) {
        finishListener(false);
        return;
      }
      if (errCount < 4) {
        setTimeout(() => {
          const stillCur = activeTabToasts.get(toastId);
          if (stillCur && stillCur.id === toastId) {
            listenForLatchToastClick(toastId, target, errCount + 1, true);
          } else {
            finishListener(false);
          }
        }, Math.min(15000, 1500 * 2 ** errCount));
        return;
      }
      diagnostic('click-listener-retry', target.tabId);
      finishListener(false);
    });
}

async function dismissLatchToastForTab(tabId, predicate = () => true) {
  if (!tabId) return;
  const entries = [...activeTabToasts.values()].filter(e => e.target && e.target.tabId === tabId && predicate(e));
  if (!entries.length) return;
  await Promise.all(entries.map(async entry => {
    try {
      if (entry.via === 'chrome') await chrome.notifications.clear(entry.id);
      else {
        const res = await fetchWithTimeout(LATCH_NOTIFIER_URL + '/dismiss/' + encodeURIComponent(entry.id),
          { method: 'POST' }, 900);
        if (!res.ok) throw Error('dismiss failed');
      }
      activeTabToasts.delete(entry.id);
      activeToastListeners.delete(entry.id);
    } catch (_err) { diagnostic('dismiss-failed', tabId, entry.kind); }
  }));
  await persistActiveTabToasts();
}

function resolveActivePreset(settings, kind, presetOverride) {
  const fallback = kind === 'done' ? 'cadence' : 'marimba';
  if (presetOverride) return normalizePreset(presetOverride, fallback);
  return kind === 'done'
    ? normalizePreset(settings.doneSoundPreset, 'cadence')
    : normalizePreset(settings.soundPreset, 'marimba');
}

async function sendToLatchDesktop({ eventId, kind, platform, title, message, settings, target, force, presetOverride, tabTitle = '' }) {
  const activePreset = resolveActivePreset(settings, kind, presetOverride);
  try {
    const res = await fetchWithTimeout(
      `${LATCH_NOTIFIER_URL}/notify`,
      {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          eventId,
          kind,
          platform,
          badge: platform,
          title,
          message,
          ctaText: target && target.tabId ? `Click to jump to ${platform} tab` : 'Latch Desktop Alert',
          soundEnabled: Boolean(settings.soundEnabled),
          soundPreset: activePreset,
          volume: Math.round(Math.min(1, Math.max(0.1, Number(settings.volume) || 0.65)) * 100),
          pinOnTimeout: true,
          hasTabTarget: Boolean(target && target.tabId),
          browserProcess: detectBrowserProcessName(),
          tabTitle: String(tabTitle || '').slice(0, 120),
          force: Boolean(force)
        })
      },
      3500
    );
    if (!res.ok) return { delivered: false, error: `HTTP ${res.status}` };
    const data = await res.json();
    if (!data || !data.ok || data.rendered === false) return { delivered: false, skipped: data && data.skipped, error: data && data.error };

    if (target && target.tabId && data.id) {
      activeTabToasts.set(data.id, { id: data.id, eventId, kind, target, via: 'latch' });
      await persistActiveTabToasts();
      listenForLatchToastClick(data.id, target);
    }
    if (data.rendered !== true) diagnostic('desktop-ack-basic', target && target.tabId);
    if (data.soundStatus === 'failed') {
      diagnostic('desktop-sound-failed', target && target.tabId);
      if (!(await playFallbackChime(settings, kind, activePreset))) diagnostic('sound-failed', target && target.tabId);
    }
    return { delivered: true, via: 'latch', id: data.id, preset: activePreset };
  } catch (err) {
    return { delivered: false, error: String((err && err.message) || err || 'Network error') };
  }
}

async function saveNotificationTarget(notifId, target) {
  memoryNotifTargets.set(notifId, target);
  try {
    if (chrome.storage && chrome.storage.session) {
      await chrome.storage.session.set({ [`notif:${notifId}`]: target });
    }
  } catch (_err) {}
}

async function readNotificationTarget(notifId) {
  if (memoryNotifTargets.has(notifId)) {
    return memoryNotifTargets.get(notifId);
  }
  try {
    if (chrome.storage && chrome.storage.session) {
      const key = `notif:${notifId}`;
      const res = await chrome.storage.session.get(key);
      return res[key] || null;
    }
  } catch (_err) {
    return null;
  }
  return null;
}

async function removeNotificationTarget(notifId) {
  memoryNotifTargets.delete(notifId);
  try {
    if (chrome.storage && chrome.storage.session) {
      await chrome.storage.session.remove(`notif:${notifId}`);
    }
  } catch (_err) {}
}

let creatingOffscreenPromise = null;

async function ensureOffscreenDocument() {
  const offscreenUrl = chrome.runtime.getURL(OFFSCREEN_PATH);
  if (chrome.runtime.getContexts) {
    const existing = await chrome.runtime.getContexts({
      contextTypes: ['OFFSCREEN_DOCUMENT'],
      documentUrls: [offscreenUrl]
    });
    if (existing && existing.length > 0) return;
  }

  if (creatingOffscreenPromise) {
    await creatingOffscreenPromise;
    return;
  }

  creatingOffscreenPromise = chrome.offscreen
    .createDocument({
      url: OFFSCREEN_PATH,
      reasons: ['AUDIO_PLAYBACK'],
      justification: 'Play fallback audio chime when Latch Desktop is not running.'
    })
    .catch((err) => {
      if (!String((err && err.message) || '').toLowerCase().includes('single offscreen')) {
        throw err;
      }
    })
    .finally(() => {
      creatingOffscreenPromise = null;
    });

  await creatingOffscreenPromise;
}

async function playFallbackChime(settings, kind, presetOverride) {
  if (!settings.soundEnabled) return false;
  const activePreset = resolveActivePreset(settings, kind, presetOverride);
  try {
    await ensureOffscreenDocument();
    const res = await chrome.runtime.sendMessage({
      target: 'offscreen',
      type: 'PLAY_SOUND',
      preset: activePreset,
      volume: Math.min(1, Math.max(0.1, Number(settings.volume) || 0.65)),
      kind: kind || 'approval'
    });
    return Boolean(res && res.ok);
  } catch (_err) { return false; }
}

async function isSenderActivelyFocused(sender, msg) {
  let tab = sender && sender.tab;
  if (!tab) return false;
  try { tab = await chrome.tabs.get(tab.id); } catch (_err) {}
  if (!tab.active) return false;
  if (msg && msg.tabFocused === false) return false;
  try {
    const win = await chrome.windows.get(tab.windowId);
    return Boolean(win && win.focused && win.state !== 'minimized');
  } catch (_err) {
    return Boolean(msg && msg.tabFocused);
  }
}

async function setPendingBadge(tabId, active) {
  try {
    if (active) {
      await chrome.action.setBadgeBackgroundColor({ color: '#F59E0B', tabId });
      await chrome.action.setBadgeText({ text: '!', tabId });
    } else {
      await chrome.action.setBadgeText({ text: '', tabId });
    }
  } catch (_err) {}
}

async function triggerAlert({
  eventId = crypto.randomUUID(),
  kind,
  platform,
  title,
  message,
  sender,
  tabFocused,
  force = false,
  presetOverride = '',
  settingsOverride = null
}) {
  const stored = await getSettings();
  const settings = settingsOverride ? { ...stored, ...settingsOverride } : stored;
  if (!force && !settings.enabled) return { skipped: 'disabled' };
  if (!force && kind === 'done' && !settings.notifyResponseDone) return { skipped: 'done-disabled' };

  if (!force && settings.onlyWhenUnfocused) {
    const focused = await isSenderActivelyFocused(sender, { tabFocused });
    if (focused) return { skipped: 'focused' };
  }

  const tabId = sender && sender.tab ? sender.tab.id : null;
  const windowId = sender && sender.tab ? sender.tab.windowId : null;
  const target = tabId ? { tabId, windowId } : null;

  if (tabId && kind === 'approval') await setPendingBadge(tabId, true);
  if (!settings.notifyDesktop && !settings.soundEnabled && !force) return { skipped: 'no-channels' };

  const activePreset = resolveActivePreset(settings, kind, presetOverride);
  let deliveredVia = 'none';

  // 1. Primary path: Latch Desktop always-on-top overlay toast + Web Audio
  if (settings.notifyDesktop || force) {
    const senderTabTitle = (sender && sender.tab && sender.tab.title) ? sender.tab.title : '';
    const vbRes = await sendToLatchDesktop({
      eventId,
      kind,
      platform: platform || 'AI Chat',
      title,
      message,
      settings,
      target,
      force,
      presetOverride: activePreset,
      tabTitle: senderTabTitle
    });
    if (vbRes.delivered) {
      deliveredVia = 'latch';
    } else diagnostic('desktop-fallback', tabId, vbRes.error || vbRes.skipped || 'unconfirmed');
  }

  // 2. Fallback path (if Latch Desktop is closed): Chrome notification + offscreen sound
  if (deliveredVia !== 'latch') {
    if (settings.notifyDesktop || force) {
      const notifId = 'latch-' + eventId;
      if (target) {
        await saveNotificationTarget(notifId, target);
      }
      try {
        await chrome.notifications.create(notifId, {
          type: 'basic',
          iconUrl: chrome.runtime.getURL('icons/icon128.png'),
          title,
          message,
          priority: kind === 'approval' ? 2 : 1,
          requireInteraction: kind === 'approval',
          silent: true
        });
        deliveredVia = 'chrome';
        if (target) { activeTabToasts.set(notifId, { id: notifId, eventId, kind, target, via: 'chrome' }); await persistActiveTabToasts(); }
      } catch (_err) { diagnostic('chrome-delivery-failed', tabId); }
    }
    const sound = await playFallbackChime(settings, kind, activePreset);
    if (settings.soundEnabled && !sound) diagnostic('sound-failed', tabId);
    if (deliveredVia === 'none' && sound) deliveredVia = 'sound';
  }

  if (deliveredVia === 'none') return { ok: false, error: 'all-channels-failed' };
  if (!force) { try { await recordAlertStat(message); } catch (_err) {} }
  return { ok: true, via: deliveredVia, preset: activePreset, workerVersion: WORKER_PROTOCOL_VERSION };
}

chrome.runtime.onInstalled.addListener(async () => {
  const existing = await chrome.storage.local.get(Object.keys(DEFAULT_SETTINGS));
  const patch = {};
  for (const [k, v] of Object.entries(DEFAULT_SETTINGS)) {
    if (existing[k] === undefined) patch[k] = v;
  }
  if (existing.soundPreset !== undefined) {
    const normalized = normalizePreset(existing.soundPreset, 'marimba');
    if (normalized !== existing.soundPreset) patch.soundPreset = normalized;
  }
  if (existing.doneSoundPreset !== undefined) {
    const normalized = normalizePreset(existing.doneSoundPreset, 'cadence');
    if (normalized !== existing.doneSoundPreset) patch.doneSoundPreset = normalized;
  }
  if (Object.keys(patch).length > 0) {
    await chrome.storage.local.set(patch);
  }
  ensureKeepaliveAlarm();
  await reinjectContentScriptsIntoOpenTabs();
  await restoreActiveToastListeners();
  pollOpenChatTabs().catch(() => {});
});

if (chrome.runtime.onStartup) {
  chrome.runtime.onStartup.addListener(async () => {
    ensureKeepaliveAlarm();
    await reinjectContentScriptsIntoOpenTabs();
    await restoreActiveToastListeners();
    pollOpenChatTabs().catch(() => {});
  });
}

if (chrome.alarms && chrome.alarms.onAlarm) {
  chrome.alarms.onAlarm.addListener((alarm) => {
    if (!alarm || alarm.name !== KEEPALIVE_ALARM_NAME) return;
    restoreActiveToastListeners().catch(() => {});
    pollOpenChatTabs().catch(() => {});
  });
}

if (chrome.tabs && chrome.tabs.onUpdated) {
  chrome.tabs.onUpdated.addListener((_tabId, changeInfo, tab) => {
    if (changeInfo.status !== 'complete' || !tab || !tab.url) return;
    if (/^https:\/\/(gemini\.google\.com|claude\.ai|chatgpt\.com|chat\.openai\.com)\//i.test(tab.url)) {
      protectChatTabFromDiscard(tab);
      ensureKeepaliveAlarm();
      ensureActiveTabPolling();
    }
  });
}

chrome.notifications.onClicked.addListener(async (notifId) => {
  const target = await readNotificationTarget(notifId);
  await focusTabTarget(target);
  await removeNotificationTarget(notifId);
  chrome.notifications.clear(notifId);
  activeTabToasts.delete(notifId);
  persistActiveTabToasts();
});

chrome.notifications.onClosed.addListener((notifId) => {
  removeNotificationTarget(notifId);
  activeTabToasts.delete(notifId);
  persistActiveTabToasts();
});

chrome.tabs.onActivated.addListener(({ tabId, windowId }) => {
  rememberWindowState(windowId);
  dismissDoneToastIfTabFocused(tabId, windowId);
});

chrome.tabs.onRemoved.addListener((tabId) => {
  enqueueTab(tabId, async () => {
    await dismissLatchToastForTab(tabId);
    watchStates.delete(tabId);
    scanFailures.delete(tabId);
    await chrome.storage.session.remove(WATCH_KEY + tabId);
  }).catch(() => {});
});

if (chrome.windows && chrome.windows.onFocusChanged) {
  chrome.windows.onFocusChanged.addListener((windowId) => {
    if (windowId && windowId !== chrome.windows.WINDOW_ID_NONE) {
      rememberWindowState(windowId);
      chrome.tabs.query({ active: true, windowId })
        .then((tabs) => {
          if (tabs && tabs[0] && tabs[0].id) {
            dismissDoneToastIfTabFocused(tabs[0].id, windowId);
          }
        })
        .catch(() => {});
    }
    pollOpenChatTabs().catch(() => {});
  });
}

if (chrome.windows && chrome.windows.onBoundsChanged) {
  chrome.windows.onBoundsChanged.addListener((win) => {
    if (win && win.id && win.state && win.state !== 'minimized') {
      lastWindowNormalState.set(win.id, win.state);
    }
  });
}

if (chrome.windows && chrome.windows.onRemoved) {
  chrome.windows.onRemoved.addListener((windowId) => {
    lastWindowNormalState.delete(windowId);
  });
}

function cleanChatTitle(rawTitle, platform) {
  const cleaned = String(rawTitle || platform || 'AI Chat')
    .replace(/\s*[-–|·]\s*(Google Gemini|Gemini|Claude|ChatGPT)\s*$/i, '')
    .trim();
  return cleaned || platform || 'AI Chat';
}

chrome.runtime.onMessage.addListener((msg, sender, sendResponse) => {
  if (!msg || typeof msg !== 'object') return false;
  if (msg.target === 'offscreen') return false;

  if (msg.type === 'WATCH_STATE') {
    processSnapshot(sender.tab, msg.snapshot).then(sendResponse, () => {
      diagnostic('snapshot-error', sender.tab && sender.tab.id);
      sendResponse({ ok: false });
    });
    return true;
  }
  if (['APPROVAL_DETECTED', 'STREAM_STATE', 'RESPONSE_DONE', 'ROUTE_CHANGED'].includes(msg.type)) {
    if (sender.tab) injectWatchersIntoTab(sender.tab.id);
    sendResponse({ ok: false, error: 'watcher-upgrade-needed' });
    return false;
  }

  if (msg.type === 'TEST_ALERT') {
    (async () => {
      const kind = msg.kind === 'done' ? 'done' : 'approval';
      const settingsOverride = {};
      if (typeof msg.soundEnabled === 'boolean') settingsOverride.soundEnabled = msg.soundEnabled;
      if (typeof msg.notifyDesktop === 'boolean') settingsOverride.notifyDesktop = msg.notifyDesktop;
      if (typeof msg.volume === 'number' && Number.isFinite(msg.volume)) settingsOverride.volume = msg.volume;

      const res = await triggerAlert({
        kind,
        platform: 'Latch',
        title: kind === 'done' ? 'Test · Response Finished' : 'Test · Approval Needed',
        message: kind === 'done'
          ? 'Preview of your Response Finished desktop toast and sound.'
          : 'Desktop toast & sound are working! Click a real alert to jump straight to your Gemini, Claude, or ChatGPT tab.',
        sender: null,
        force: true,
        presetOverride: msg.preset || '',
        settingsOverride
      });
      sendResponse(res);
    })();
    return true;
  }

  if (msg.type === 'GET_STATE') {
    (async () => {
      const [settings, stats, desktop] = await Promise.all([
        getSettings(),
        getStats(),
        checkLatchHealth()
      ]);
      const manifest = chrome.runtime.getManifest ? chrome.runtime.getManifest() : {};
      sendResponse({
        settings,
        stats,
        desktop,
        diagnostics: await getDiagnostics(),
        workerVersion: WORKER_PROTOCOL_VERSION,
        manifestVersion: manifest.version || ''
      });
    })();
    return true;
  }

  if (msg.type === 'RESET_STATS') {
    (async () => {
      const stats = await resetStats();
      sendResponse({ ok: true, stats });
    })();
    return true;
  }

  return false;
});

if (chrome.storage && chrome.storage.onChanged) {
  chrome.storage.onChanged.addListener((changes, areaName) => {
    if (areaName !== 'local' || !changes.enabled) return;
    if (changes.enabled.newValue === false) {
      stopActiveTabPolling();
    } else {
      ensureKeepaliveAlarm();
      pollOpenChatTabs().catch(() => {});
    }
  });
}

// Bootstrap alarm, restore pinned toast click listeners, and kick off open-tab polling on worker wake
ensureKeepaliveAlarm();
restoreActiveToastListeners().then(() => pollOpenChatTabs()).catch(() => {});
