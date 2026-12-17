/* Latch Chat Notifier — Background rAF & Idle Flush Shim (MAIN world, read-only)
 * Chromium freezes window.requestAnimationFrame and requestIdleCallback in inactive tabs and
 * minimized windows. Modern SPA chat UIs (Gemini/Angular, Claude, ChatGPT) batch streaming renders
 * and tool-approval cards through rAF, which delays DOM updates until the user clicks the tab.
 *
 * When the tab is visible: passes straight through to native APIs with zero overhead.
 * When document.hidden is true: gently flushes queued callbacks (~2 Hz + on unthrottled extension
 * PING_SCAN pulses) so approval prompts and response finishes render in the background DOM on time.
 */
(() => {
  'use strict';

  if (window.__vbBgRafInstalled) return;
  window.__vbBgRafInstalled = true;

  const nativeRaf = typeof window.requestAnimationFrame === 'function'
    ? window.requestAnimationFrame.bind(window)
    : null;
  const nativeCancelRaf = typeof window.cancelAnimationFrame === 'function'
    ? window.cancelAnimationFrame.bind(window)
    : null;

  const nativeRic = typeof window.requestIdleCallback === 'function'
    ? window.requestIdleCallback.bind(window)
    : null;
  const nativeCancelRic = typeof window.cancelIdleCallback === 'function'
    ? window.cancelIdleCallback.bind(window)
    : null;

  // High ID space so synthetic IDs never collide with native browser handle IDs
  let nextSyntheticId = 100000000;
  const pendingRaf = new Map();
  const pendingRic = new Map();

  let flushTimer = null;
  let flushing = false;
  let lastFlushAt = 0;

  function clearFlushTimer() {
    if (flushTimer) {
      clearTimeout(flushTimer);
      flushTimer = null;
    }
  }

  function flushQueues() {
    clearFlushTimer();
    if (flushing || !document.hidden) return;
    if (pendingRaf.size === 0 && pendingRic.size === 0) return;

    flushing = true;
    lastFlushAt = Date.now();

    // Snapshot current batch only so callbacks re-scheduled inside a callback wait for the next tick
    const rafBatch = Array.from(pendingRaf.entries());


    const ricBatch = Array.from(pendingRic.entries());


    const ts = typeof performance !== 'undefined' && typeof performance.now === 'function'
      ? performance.now()
      : Date.now();

    for (const [id, entry] of rafBatch) {
      if (!pendingRaf.delete(id)) continue;
      if (entry.nativeId && nativeCancelRaf) {
        try { nativeCancelRaf(entry.nativeId); } catch (_err) {}
      }
      try {
        entry.cb(ts);
      } catch (err) {
        setTimeout(() => { throw err; }, 0);
      }
    }

    for (const [id, entry] of ricBatch) {
      if (!pendingRic.delete(id)) continue;
      if (entry.nativeId && nativeCancelRic) {
        try { nativeCancelRic(entry.nativeId); } catch (_err) {}
      }
      try {
        entry.cb({
          didTimeout: Boolean(entry.timeoutAt && Date.now() >= entry.timeoutAt),
          timeRemaining: () => Math.max(0, 12 - (performance.now() - ts))
        });
      } catch (err) {
        setTimeout(() => { throw err; }, 0);
      }
    }

    flushing = false;

    if (document.hidden && (pendingRaf.size > 0 || pendingRic.size > 0) && !flushTimer) {
      flushTimer = setTimeout(flushQueues, 450);
    }
  }

  function scheduleHiddenFlush() {
    if (!document.hidden || flushTimer) return;
    if (pendingRaf.size === 0 && pendingRic.size === 0) return;
    const elapsed = Date.now() - lastFlushAt;
    const delay = elapsed >= 450 ? 50 : Math.max(50, 450 - elapsed);
    flushTimer = setTimeout(flushQueues, delay);
  }

  if (nativeRaf && nativeCancelRaf) {
    window.requestAnimationFrame = function vbRequestAnimationFrame(cb) {
      if (typeof cb !== 'function') {
        return nativeRaf(cb);
      }

      const id = nextSyntheticId++;
      const entry = { cb, nativeId: 0 };
      pendingRaf.set(id, entry);

      entry.nativeId = nativeRaf((ts) => {
        if (!pendingRaf.has(id)) return;
        pendingRaf.delete(id);
        cb(ts);
      });

      scheduleHiddenFlush();
      return id;
    };

    window.cancelAnimationFrame = function vbCancelAnimationFrame(id) {
      const entry = pendingRaf.get(id);
      if (entry) {
        pendingRaf.delete(id);
        if (entry.nativeId) {
          try { nativeCancelRaf(entry.nativeId); } catch (_err) {}
        }
        return;
      }
      return nativeCancelRaf(id);
    };
  }

  if (nativeRic && nativeCancelRic) {
    window.requestIdleCallback = function vbRequestIdleCallback(cb, opts) {
      if (typeof cb !== 'function') {
        return nativeRic(cb, opts);
      }

      const id = nextSyntheticId++;
      const entry = { cb, nativeId: 0, timeoutAt: opts && Number.isFinite(opts.timeout) ? Date.now() + opts.timeout : 0 };
      pendingRic.set(id, entry);

      entry.nativeId = nativeRic((deadline) => {
        if (!pendingRic.has(id)) return;
        pendingRic.delete(id);
        cb(deadline);
      }, opts);

      scheduleHiddenFlush();
      return id;
    };

    window.cancelIdleCallback = function vbCancelIdleCallback(id) {
      const entry = pendingRic.get(id);
      if (entry) {
        pendingRic.delete(id);
        if (entry.nativeId) {
          try { nativeCancelRic(entry.nativeId); } catch (_err) {}
        }
        return;
      }
      return nativeCancelRic(id);
    };
  }

  document.addEventListener('visibilitychange', () => {
    if (!document.hidden) {
      clearFlushTimer();
    } else {
      scheduleHiddenFlush();
    }
  });

  // Triggered by isolated-world content.js during unthrottled background PING_SCAN IPC
  window.addEventListener('__vb_flush_raf', () => {
    if (document.hidden && (pendingRaf.size > 0 || pendingRic.size > 0)) {
      flushQueues();
    }
  });
})();
