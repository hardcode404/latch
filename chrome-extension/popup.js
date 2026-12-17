/* Latch Chat Notifier — Popup Controller */
'use strict';

const LATCH_NOTIFIER_URL = 'http://127.0.0.1:3789';
const EXPECTED_WORKER_VERSION = 15;
const VALID_PRESETS = ['marimba', 'cadence', 'kalimba', 'ripple', 'bowl'];
const LEGACY_PRESET_MAP = {
  antigravity: 'marimba',
  soft: 'marimba',
  resolve: 'cadence',
  pulse: 'kalimba',
  chime: 'bowl'
};

const el = (id) => document.getElementById(id);

let isWorkerStale = false;
let directDesktopReachable = false;

function normalizePreset(raw, fallback) {
  const key = String(raw || '').trim().toLowerCase();
  const mapped = LEGACY_PRESET_MAP[key] || key;
  return VALID_PRESETS.includes(mapped) ? mapped : fallback;
}

function formatRelativeTime(ts) {
  if (!ts) return '';
  const diffSec = Math.max(0, Math.floor((Date.now() - ts) / 1000));
  if (diffSec < 60) return `${diffSec}s ago`;
  const diffMin = Math.floor(diffSec / 60);
  if (diffMin < 60) return `${diffMin}m ago`;
  const diffHr = Math.floor(diffMin / 60);
  return `${diffHr}h ago`;
}

function updateStatsLabel(stats) {
  const target = el('statsText');
  const resetBtn = el('btnResetStats');
  if (!target) return;
  if (!stats || !stats.alertCount) {
    target.textContent = 'Watching Gemini, Claude & ChatGPT';
    if (resetBtn) resetBtn.classList.add('hidden');
    return;
  }
  const rel = formatRelativeTime(stats.lastAlertAt);
  target.textContent = `${stats.alertCount} today · ${rel || 'just now'}`;
  if (resetBtn) resetBtn.classList.remove('hidden');
}

async function probeDesktopDirect() {
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), 1400);
  try {
    const res = await fetch(`${LATCH_NOTIFIER_URL}/health`, {
      method: 'GET',
      cache: 'no-store',
      referrerPolicy: 'no-referrer',
      signal: ctrl.signal
    });
    if (!res.ok) return { connected: false, error: `HTTP ${res.status}` };
    const data = await res.json();
    return { connected: Boolean(data && data.ok), ...data };
  } catch (err) {
    return { connected: false, error: String((err && err.message) || err || 'Network error') };
  } finally {
    clearTimeout(timer);
  }
}

async function hasLoopbackHostPermission() {
  try {
    if (!chrome.permissions || !chrome.permissions.contains) return true;
    return await chrome.permissions.contains({ origins: ['http://127.0.0.1/*'] });
  } catch (_err) {
    return true;
  }
}

function renderDesktopStatus({ desktop, workerStale, missingHostPerm, directDesktop }) {
  const badge = el('desktopBadge');
  const note = el('fallbackNote');
  const noteText = el('fallbackNoteText');
  const reloadBtn = el('btnReloadExt');
  const retryBtn = el('btnRetryDesktop');
  if (!badge) return;

  if (workerStale || missingHostPerm) {
    badge.textContent = 'Reload Needed';
    badge.style.color = '#f59e0b';
    badge.style.background = 'rgba(245, 158, 11, 0.14)';
    badge.style.borderColor = 'rgba(245, 158, 11, 0.34)';
    badge.title = 'Extension files updated on disk — click Reload Extension to activate the new background worker & permissions';
    if (note && noteText) {
      noteText.textContent = directDesktop && directDesktop.connected
        ? 'Latch Desktop Toast is running, but Chrome is still using an older background worker. Click Reload Extension to connect and sync sounds.'
        : 'Extension files were updated — click Reload Extension to activate the new background worker and permissions.';
      note.classList.remove('hidden');
    }
    if (reloadBtn) reloadBtn.classList.remove('hidden');
    if (retryBtn) retryBtn.classList.add('hidden');
    return;
  }

  if (desktop && desktop.connected) {
    badge.textContent = 'Latch Toast';
    badge.style.color = '#22c55e';
    badge.style.background = 'rgba(34, 197, 94, 0.12)';
    badge.style.borderColor = 'rgba(34, 197, 94, 0.28)';
    badge.title = `Connected to Latch Desktop Toast on 127.0.0.1:${desktop.port || 3789}`;
    if (note) note.classList.add('hidden');
    if (reloadBtn) reloadBtn.classList.add('hidden');
    if (retryBtn) retryBtn.classList.add('hidden');
    return;
  }

  // Worker is up-to-date, check if direct probe succeeded while worker failed
  if (directDesktop && directDesktop.connected) {
    badge.textContent = 'Reload Needed';
    badge.style.color = '#f59e0b';
    badge.style.background = 'rgba(245, 158, 11, 0.14)';
    badge.style.borderColor = 'rgba(245, 158, 11, 0.34)';
    badge.title = `Popup reached Latch on 127.0.0.1:3789, but worker reported: ${desktop && desktop.error ? desktop.error : 'disconnected'}`;
    if (note && noteText) {
      noteText.textContent = 'Latch Toast is running on 127.0.0.1:3789, but the background worker needs a quick reload to connect.';
      note.classList.remove('hidden');
    }
    if (reloadBtn) reloadBtn.classList.remove('hidden');
    if (retryBtn) retryBtn.classList.remove('hidden');
    return;
  }

  badge.textContent = 'Chrome Fallback';
  badge.style.color = '#f59e0b';
  badge.style.background = 'rgba(245, 158, 11, 0.12)';
  badge.style.borderColor = 'rgba(245, 158, 11, 0.28)';
  const errDetail = (desktop && desktop.error) || (directDesktop && directDesktop.error) || '';
  badge.title = errDetail
    ? `Latch Desktop Toast unreachable (${errDetail}) — using Chrome notifications fallback`
    : 'Latch Desktop Toast server not detected — using Chrome notifications fallback';
  if (note && noteText) {
    noteText.textContent = 'Latch Desktop Toast not detected on 127.0.0.1:3789 — start or restart Latch so toasts bypass Windows/Chrome banners.';
    note.classList.remove('hidden');
  }
  if (reloadBtn) reloadBtn.classList.add('hidden');
  if (retryBtn) retryBtn.classList.remove('hidden');
}

async function savePatch(patch) {
  await chrome.storage.local.set(patch);
}

async function sendDirectTestToast({ kind, preset, volume, soundEnabled }) {
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), 3500);
  try {
    const res = await fetch(`${LATCH_NOTIFIER_URL}/notify`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      cache: 'no-store',
      referrerPolicy: 'no-referrer',
      signal: ctrl.signal,
      body: JSON.stringify({
        kind,
        platform: 'Latch',
        badge: kind === 'done' ? 'Finished' : 'Approval',
        title: kind === 'done' ? 'Test · Response Finished' : 'Test · Approval Needed',
        message: kind === 'done'
          ? 'Preview of your Response Finished desktop toast and sound.'
          : 'Desktop toast & sound are working! Reload the extension to activate live background routing.',
        ctaText: 'Latch Desktop Alert',
        soundEnabled: Boolean(soundEnabled),
        soundPreset: preset,
        volume: Math.round(Math.min(1, Math.max(0.1, Number(volume) || 0.65)) * 100),
        force: true
      })
    });
    if (!res.ok) return { ok: false };
    const data = await res.json();
    return { ok: Boolean(data && data.ok && data.rendered !== false), via: 'latch' };
  } catch (_err) {
    return { ok: false };
  } finally {
    clearTimeout(timer);
  }
}

async function refreshConnectionState() {
  const [res, hasPerm] = await Promise.all([
    chrome.runtime.sendMessage({ type: 'GET_STATE' }).catch(() => null),
    hasLoopbackHostPermission()
  ]);

  const workerStale = !res || Number(res.workerVersion) < EXPECTED_WORKER_VERSION;
  const missingHostPerm = !hasPerm;
  const desktop = (res && res.desktop) || { connected: false };

  let directDesktop = null;
  if (workerStale || missingHostPerm || !desktop.connected) {
    directDesktop = await probeDesktopDirect();
  }

  isWorkerStale = workerStale || missingHostPerm;
  directDesktopReachable = Boolean((desktop && desktop.connected) || (directDesktop && directDesktop.connected));

  renderDesktopStatus({ desktop, workerStale, missingHostPerm, directDesktop });
  renderDiagnostics(res);
  return res;
}

function renderDiagnostics(res) {
  const summary = el('diagSummary'), events = el('diagEvents');
  if (!summary || !events) return;
  const data = res && res.diagnostics;
  if (!data) { summary.textContent = 'Diagnostics unavailable; reload extension.'; return; }
  const tabs = data.tabs || [];
  summary.textContent = [
    'Extension v' + (res.manifestVersion || '?') + ' / worker ' + res.workerVersion,
    'Desktop: ' + (res.desktop && res.desktop.connected ? 'connected' : 'fallback'),
    'Watchers: ' + tabs.length,
    ...tabs.map(t => (t.platform || 'AI Chat') + ' #' + t.tabId + ': ' + t.phase +
      ' | scan ' + formatRelativeTime(t.lastScan) + ' | lock ' + (t.freezeLock || '?') +
      ' | pending ' + t.pending + ' | failed ' + t.failed + (t.error ? ' | ' + t.error : ''))
  ].join('\n');
  events.replaceChildren();
  for (const event of data.events || []) {
    const row = document.createElement('div');
    row.style.padding = '3px 0';
    row.textContent = new Date(event.at).toLocaleTimeString() + ' ' + event.type +
      (event.tabId ? ' #' + event.tabId : '') + (event.detail ? ' - ' + event.detail : '');
    events.appendChild(row);
  }
}
async function init() {
  const res = await refreshConnectionState();
  const settings = (res && res.settings) || {};
  const stats = (res && res.stats) || {};

  el('chkEnabled').checked = settings.enabled !== false;
  el('chkDesktop').checked = settings.notifyDesktop !== false;
  el('chkSound').checked = settings.soundEnabled !== false;
  el('chkOnlyUnfocused').checked = Boolean(settings.onlyWhenUnfocused);
  el('chkResponseDone').checked = Boolean(settings.notifyResponseDone);

  const volPct = Math.round(Math.min(1, Math.max(0.1, Number(settings.volume) || 0.65)) * 100);
  el('rngVolume').value = String(volPct);
  el('volumeLabel').textContent = `${volPct}%`;

  const approvalPreset = normalizePreset(settings.soundPreset, 'marimba');
  const donePreset = normalizePreset(settings.doneSoundPreset, 'cadence');
  el('selPreset').value = approvalPreset;
  if (el('selDonePreset')) {
    el('selDonePreset').value = donePreset;
  }

  // Persist migrated preset names silently if storage still had legacy values
  const migrationPatch = {};
  if (settings.soundPreset && settings.soundPreset !== approvalPreset) migrationPatch.soundPreset = approvalPreset;
  if (settings.doneSoundPreset && settings.doneSoundPreset !== donePreset) migrationPatch.doneSoundPreset = donePreset;
  if (Object.keys(migrationPatch).length > 0) {
    savePatch(migrationPatch).catch(() => {});
  }

  updateStatsLabel(stats);
  el('btnRefreshDiag')?.addEventListener('click', () => refreshConnectionState().catch(() => {}));
  el('diagnostics')?.addEventListener('toggle', () => { if (el('diagnostics').open) refreshConnectionState().catch(() => {}); });

  el('chkEnabled').addEventListener('change', (e) => savePatch({ enabled: e.target.checked }));
  el('chkDesktop').addEventListener('change', (e) => savePatch({ notifyDesktop: e.target.checked }));
  el('chkSound').addEventListener('change', (e) => savePatch({ soundEnabled: e.target.checked }));
  el('chkOnlyUnfocused').addEventListener('change', (e) => savePatch({ onlyWhenUnfocused: e.target.checked }));
  el('chkResponseDone').addEventListener('change', (e) => savePatch({ notifyResponseDone: e.target.checked }));
  el('selPreset').addEventListener('change', (e) => savePatch({ soundPreset: e.target.value }));
  if (el('selDonePreset')) {
    el('selDonePreset').addEventListener('change', (e) => savePatch({ doneSoundPreset: e.target.value }));
  }

  el('rngVolume').addEventListener('input', (e) => {
    const pct = Number(e.target.value) || 65;
    el('volumeLabel').textContent = `${pct}%`;
    savePatch({ volume: pct / 100 });
  });

  if (el('btnReloadExt')) {
    el('btnReloadExt').addEventListener('click', () => {
      try {
        chrome.runtime.reload();
      } catch (_err) {
        if (chrome.tabs && chrome.tabs.create) {
          chrome.tabs.create({ url: 'chrome://extensions' });
        }
      }
    });
  }

  if (el('btnRetryDesktop')) {
    el('btnRetryDesktop').addEventListener('click', async () => {
      const btn = el('btnRetryDesktop');
      btn.textContent = 'Checking…';
      btn.disabled = true;
      try {
        await refreshConnectionState();
      } finally {
        btn.textContent = 'Retry';
        btn.disabled = false;
      }
    });
  }

  async function runTestButton(btn, kind) {
    const prev = btn.textContent;
    btn.textContent = 'Testing…';
    btn.disabled = true;
    try {
      const preset = kind === 'done'
        ? normalizePreset(el('selDonePreset')?.value, 'cadence')
        : normalizePreset(el('selPreset')?.value, 'marimba');
      const volume = Math.min(1, Math.max(0.1, (Number(el('rngVolume')?.value) || 65) / 100));
      const soundEnabled = el('chkSound') ? el('chkSound').checked : true;
      const notifyDesktop = el('chkDesktop') ? el('chkDesktop').checked : true;

      // Ensure latest selections are persisted before firing test
      await savePatch(kind === 'done'
        ? { doneSoundPreset: preset, volume, soundEnabled, notifyDesktop }
        : { soundPreset: preset, volume, soundEnabled, notifyDesktop }
      );

      let testRes = null;
      if (isWorkerStale && directDesktopReachable) {
        testRes = await sendDirectTestToast({ kind, preset, volume, soundEnabled });
      }
      if (!testRes || !testRes.ok) {
        testRes = await chrome.runtime.sendMessage({
          type: 'TEST_ALERT',
          kind,
          preset,
          volume,
          soundEnabled,
          notifyDesktop
        });
      }
      btn.textContent = !testRes || !testRes.ok ? 'Delivery failed' : testRes.via === 'latch' ? 'Latch OK' : testRes.via === 'sound' ? 'Sound only' : 'Chrome OK';
    } finally {
      setTimeout(() => {
        btn.textContent = prev;
        btn.disabled = false;
      }, 1100);
    }
  }

  el('btnTest').addEventListener('click', () => runTestButton(el('btnTest'), 'approval'));
  if (el('btnTestDone')) {
    el('btnTestDone').addEventListener('click', () => runTestButton(el('btnTestDone'), 'done'));
  }
  if (el('btnResetStats')) {
    el('btnResetStats').addEventListener('click', async () => {
      const resReset = await chrome.runtime.sendMessage({ type: 'RESET_STATS' });
      if (resReset && resReset.stats) {
        updateStatsLabel(resReset.stats);
      }
    });
  }
}

init().catch(() => {});
