/* Pure, serializable notifier state. Shared by the MV3 worker and Node tests. */
'use strict';
(function (root) {
  const SETTLE_MS = 3200, QUIET_MS = 2400, MAX_ATTEMPTS = 5;
  function isPreservedTurnAcrossRoute(previous, snapshot) {
    if (!previous || !snapshot || previous.watcherId !== snapshot.watcherId) return false;
    if (!snapshot.turnId || previous.turnId !== snapshot.turnId) return false;
    return previous.phase === 'working' || previous.phase === 'approval';
  }
  function reconcile(previous, snapshot, now = Date.now()) {
    if (!snapshot || !snapshot.watcherId || !Number.isInteger(snapshot.seq)) return null;
    if (previous && (snapshot.watcherStartedAt < previous.watcherStartedAt ||
        (snapshot.watcherId === previous.watcherId && snapshot.seq <= previous.seq))) return null;
    const sameWatcher = previous && previous.watcherId === snapshot.watcherId;
    const sameRoute = previous && (previous.route === snapshot.route ||
      isPreservedTurnAcrossRoute(previous, snapshot));
    const sameScope = sameWatcher && sameRoute;
    const events = sameScope ? { ...previous.events } : {};
    const approvals = (snapshot.approvals || []).filter(a => a && a.id);
    const active = new Set(approvals.map(a => a.id));
    const add = (id, kind, snippet = '') => {
      if (!events[id]) events[id] = { id, kind, snippet, status: 'pending', attempts: 0, nextAt: now };
    };
    for (const a of approvals) {
      add(a.id, 'approval', a.snippet);
    }
    for (const [id, event] of Object.entries(events)) {
      if (event.kind === 'approval' && !active.has(id)) delete events[id];
      if (event.kind === 'done' && event.status !== 'pending' && id !== 'done-' + snapshot.turnId) delete events[id];
    }
    const quietMs = Number(snapshot.quietMs);
    const hasTurnOutput = snapshot.hasTurnOutput === true;
    const isEmptyLanding = snapshot.isEmptyLanding === true;
    if (snapshot.phase === 'settling' && snapshot.sawStreaming && hasTurnOutput && !isEmptyLanding &&
        snapshot.turnId && !active.size && snapshot.stoppedAt > 0 &&
        snapshot.timestamp - snapshot.stoppedAt >= SETTLE_MS &&
        Number.isFinite(quietMs) && quietMs >= QUIET_MS && now - snapshot.timestamp < 10000) {
      add('done-' + snapshot.turnId, 'done');
    }
    return { watcherId: snapshot.watcherId, watcherStartedAt: snapshot.watcherStartedAt,
      seq: snapshot.seq, route: snapshot.route, turnId: snapshot.turnId, phase: snapshot.phase,
      timestamp: snapshot.timestamp, freezeLock: snapshot.freezeLock, lastSendError: snapshot.lastSendError,
      workingReason: snapshot.workingReason || '', hasTurnOutput, isEmptyLanding,
      tabFocused: snapshot.tabFocused, platform: snapshot.platform, title: snapshot.title,
      activeIds: [...active], events };
  }
  function completeAttempt(event, result, now = Date.now()) {
    const attempts = event.attempts + 1;
    const status = result && result.ok ? 'delivered' : result && result.skipped ? 'suppressed' :
      attempts >= MAX_ATTEMPTS ? 'failed' : 'pending';
    return { ...event, attempts, status, nextAt: now + Math.min(30000, 1000 * 2 ** attempts),
      outcome: result && (result.via || result.skipped || result.error) || 'delivery-failed' };
  }
  const api = { reconcile, completeAttempt, isPreservedTurnAcrossRoute, SETTLE_MS, QUIET_MS, MAX_ATTEMPTS };
  if (typeof module !== 'undefined' && module.exports) module.exports = api;
  else root.VBNotifierState = api;
})(globalThis);
