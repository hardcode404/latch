(() => {
  if (window.toastApi) return;

  const listeners = new Map();

  function send(payload) {
    try {
      window.ipc.postMessage(JSON.stringify(payload));
    } catch (_err) {}
  }

  function subscribe(channel, cb) {
    if (typeof cb !== 'function') return () => {};
    let set = listeners.get(channel);
    if (!set) {
      set = new Set();
      listeners.set(channel, set);
    }
    set.add(cb);
    return () => {
      const current = listeners.get(channel);
      if (current) current.delete(cb);
    };
  }

  const chunkBuffers = new Map();

  window.__latchChunk = function (chunkId, part) {
    let arr = chunkBuffers.get(chunkId);
    if (!arr) {
      arr = [];
      chunkBuffers.set(chunkId, arr);
    }
    arr.push(String(part || ''));
  };

  window.__latchChunkEnd = function (chunkId, fnName) {
    const arr = chunkBuffers.get(chunkId);
    chunkBuffers.delete(chunkId);
    if (!arr) return;
    const joined = arr.join('');
    if (fnName === '__latchToastEmit') {
      window.__latchToastEmit(joined);
    }
  };

  window.__latchToastEmit = function (rawJson) {
    let evt;
    try {
      evt = typeof rawJson === 'string' ? JSON.parse(rawJson) : rawJson;
    } catch (_err) {
      return;
    }
    const set = listeners.get(evt.channel);
    if (!set) return;
    for (const fn of Array.from(set)) {
      try { fn(evt.payload); } catch (_err) {}
    }
  };

  window.toastApi = {
    onShowToast: (cb) => subscribe('toast:show', cb),
    onDismissToast: (cb) => subscribe('toast:dismiss', cb),
    onSetTheme: (cb) => subscribe('toast:theme', cb),
    clickToast: (id) => send({ channel: 'toast:clicked', id: String(id || '') }),
    dismissToast: (id, reason) => send({ channel: 'toast:closed', id: String(id || ''), reason: String(reason || 'dismissed') }),
    reportHeight: (height) => send({
      channel: 'toast:resize',
      height: Number(height) || 0,
      dpr: Number(window.devicePixelRatio) || 1,
      innerWidth: Number(window.innerWidth) || 0,
      innerHeight: Number(window.innerHeight) || 0
    }),
    reportRendered: (id, soundStatus) => send({
      channel: 'toast:rendered',
      id: String(id || ''),
      soundStatus: String(soundStatus || 'unknown')
    })
  };

  const notifyReady = () => send({ channel: 'toast:ready' });
  if (document.readyState === 'complete' || document.readyState === 'interactive') {
    setTimeout(notifyReady, 0);
  } else {
    window.addEventListener('DOMContentLoaded', () => setTimeout(notifyReady, 0), { once: true });
  }
})();
