(() => {
  if (window.latchApi) return;

  let nextId = 1;
  const pending = new Map();
  const listeners = new Map();

  function invoke(channel, ...args) {
    const id = nextId++;
    return new Promise((resolve, reject) => {
      pending.set(id, { resolve, reject });
      try {
        window.ipc.postMessage(JSON.stringify({ id, channel, args }));
      } catch (err) {
        pending.delete(id);
        reject(err);
      }
    });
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
    if (fnName === '__latchResolve') {
      window.__latchResolve(joined);
    } else if (fnName === '__latchEmit') {
      window.__latchEmit(joined);
    }
  };

  // Called from Rust via evaluate_script with a JSON-encoded payload string
  window.__latchResolve = function (rawJson) {
    let msg;
    try {
      msg = typeof rawJson === 'string' ? JSON.parse(rawJson) : rawJson;
    } catch (_err) {
      return;
    }
    const entry = pending.get(msg.id);
    if (!entry) return;
    pending.delete(msg.id);
    if (msg.ok) {
      entry.resolve(msg.result);
    } else {
      entry.reject(new Error(msg.error || 'IPC call failed'));
    }
  };

  window.__latchEmit = function (rawJson) {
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

  window.latchApi = {
    setZoomFactor: (factor) => {
      const clamped = Math.min(1.35, Math.max(0.8, Number(factor) || 1));
      invoke('latch:set-zoom-factor', clamped).catch(() => {});
      return clamped;
    },
    windowMinimize: () => invoke('latch:window-minimize'),
    windowToggleMaximize: () => invoke('latch:window-toggle-maximize'),
    windowClose: () => invoke('latch:window-close'),
    windowStartDrag: () => invoke('latch:window-start-drag'),
    windowStartResize: (direction) => invoke('latch:window-start-resize', direction),
    windowGetState: () => invoke('latch:window-get-state'),
    listInstances: () => invoke('latch:list'),
    pickFolder: () => invoke('latch:pick-folder'),
    pickFolders: () => invoke('latch:pick-folders'),
    addInstance: (opts) => invoke('latch:add-instance', opts),
    renameInstance: (id, name) => invoke('latch:rename-instance', { id, name }),
    startInstance: (id) => invoke('latch:start-instance', id),
    stopInstance: (id) => invoke('latch:stop-instance', id),
    restartTunnel: (id) => invoke('latch:restart-tunnel', id),
    deleteInstance: (id) => invoke('latch:delete-instance', id),
    copyText: (text) => invoke('latch:copy-text', text),
    openFolder: (folderPath) => invoke('latch:open-folder', folderPath),
    openTerminal: (folderPath) => invoke('latch:open-terminal', folderPath),
    openVscode: (targetPath) => invoke('latch:open-vscode', targetPath),
    answerApproval: (id, approvalId, approved, alwaysAllowPrefix = '') =>
      invoke('latch:answer-approval', { id, approvalId, approved, alwaysAllowPrefix }),
    removeAllowedCommand: (id, prefix) => invoke('latch:remove-allowed-command', { id, prefix }),
    setApprovalMode: (id, mode) => invoke('latch:set-approval-mode', { id, mode }),
    setTunnelProvider: (id, provider) => invoke('latch:set-tunnel-provider', { id, provider }),
    checkTailscale: () => invoke('latch:check-tailscale'),
    pickTailscaleExe: () => invoke('latch:pick-tailscale-exe'),
    openExternal: (url) => invoke('latch:open-external', url),
    revertFile: (id, filePath) => invoke('latch:revert-file', { id, filePath }),
    clearLogs: (id) => invoke('latch:clear-logs', id),
    deleteHistoryEntry: (id, entryId) => invoke('latch:delete-history-entry', { id, entryId }),
    clearHistory: (id) => invoke('latch:clear-history', id),
    addFolderToInstance: (id, folderPath) => invoke('latch:add-folder-to-instance', { id, folderPath }),
    removeFolderFromInstance: (id, folderPath) => invoke('latch:remove-folder-from-instance', { id, folderPath }),
    setFolderEnabled: (id, folderPath, enabled) => invoke('latch:set-folder-enabled', { id, folderPath, enabled }),
    setActiveFolder: (id, folderPath) => invoke('latch:set-active-folder', { id, folderPath }),
    rollbackConversation: (id, conversationId, toStepIndex = 0) =>
      invoke('latch:rollback-conversation', { id, conversationId, toStepIndex }),
    deleteConversation: (id, conversationId) => invoke('latch:delete-conversation', { id, conversationId }),
    pinConversation: (id, conversationId, pinned) => invoke('latch:pin-conversation', { id, conversationId, pinned }),
    regenerateAuthToken: (id) => invoke('latch:regenerate-auth-token', id),
    getRotationReminder: () => invoke('latch:get-rotation-reminder'),
    snoozeRotationReminder: (disable = false) => invoke('latch:snooze-rotation-reminder', Boolean(disable)),
    rotateTailscaleHostname: (customHostname = '') => invoke('latch:rotate-tailscale-hostname', customHostname),
    performRotation: (opts = {}) => invoke('latch:perform-rotation', opts),
    getStepDiff: (conversationId, stepId, instId = '') =>
      invoke('latch:get-step-diff', { conversationId, stepId, instId }),
    revertSingleStep: (id, conversationId, stepId) => invoke('latch:revert-single-step', { id, conversationId, stepId }),
    bulkArchiveConversations: (id, convIds) => invoke('latch:bulk-archive-conversations', { id, convIds }),
    bulkDeleteConversations: (id, convIds, checkpointRefs = []) =>
      invoke('latch:bulk-delete-conversations', { id, convIds, checkpointRefs }),
    bulkRestoreArchived: (archiveIds, targetInstanceId, addFolder = true) =>
      invoke('latch:bulk-restore-archived', { archiveIds, targetInstanceId, addFolder }),
    bulkDeleteArchived: (archiveIds) => invoke('latch:bulk-delete-archived', archiveIds),
    getWorkspaceIntel: (folderPath) => invoke('latch:get-workspace-intel', folderPath),
    saveRuleFile: (folderPath, fileName, content) => invoke('latch:save-rule-file', { folderPath, fileName, content }),
    readSkillDetail: (folderPath, skillId) => invoke('latch:read-skill-detail', { folderPath, skillId }),
    saveInstanceInstruction: (id, item) => invoke('latch:save-instance-instruction', { id, item }),
    toggleInstanceInstruction: (id, instructionId, enabled) =>
      invoke('latch:toggle-instance-instruction', { id, instructionId, enabled }),
    deleteInstanceInstruction: (id, instructionId) => invoke('latch:delete-instance-instruction', { id, instructionId }),
    bulkSetIntelEnabled: (id, payload) =>
      invoke('latch:bulk-set-intel-enabled', { id, ...(payload || {}) }),
    bulkDeleteInstructions: (id, instructionIds) => invoke('latch:bulk-delete-instructions', { id, instructionIds }),
    createConversation: (id, title, folder) => invoke('latch:create-conversation', { id, title, folder }),
    renameConversation: (id, conversationId, title) => invoke('latch:rename-conversation', { id, conversationId, title }),
    archiveConversation: (id, conversationId) => invoke('latch:archive-conversation', { id, conversationId }),
    listArchivedConversations: () => invoke('latch:list-archived-conversations'),
    restoreArchivedConversation: (archiveId, targetInstanceId, addFolder = true) =>
      invoke('latch:restore-archived-conversation', { archiveId, targetInstanceId, addFolder }),
    deleteArchivedConversation: (archiveId) => invoke('latch:delete-archived-conversation', archiveId),
    getCheckpointDetail: (folderPath, checkpointId) => invoke('latch:get-checkpoint-detail', { folderPath, checkpointId }),
    saveConversationContext: (payload) => invoke('latch:save-conversation-context', payload),
    deleteCheckpoint: (id, folderPath, checkpointId) => invoke('latch:delete-checkpoint', { id, folderPath, checkpointId }),
    resetContextMeter: (id, conversationId = '') => invoke('latch:reset-context-meter', { id, conversationId }),
    pickBrandIcon: () => invoke('latch:pick-brand-icon'),
    stopCommand: (id, cmdId) => invoke('latch:stop-command', { id, cmdId }),
    clearExitedCommands: (id, folder = '') => invoke('latch:clear-exited-commands', folder ? { id, folder } : id),
    getCommandOutput: (id, cmdId) => invoke('latch:get-command-output', { id, cmdId }),
    getSettings: () => invoke('latch:get-settings'),
    updateSettings: (patch, applyModeToExisting = false) =>
      invoke('latch:update-settings', { patch, applyModeToExisting }),
    getLanStatus: () => invoke('latch:get-lan-status'),
    setLanPassword: (password) => invoke('latch:set-lan-password', password),
    revokeLanSessions: () => invoke('latch:revoke-lan-sessions'),
    systemPower: (action) => invoke('latch:system-power', action),
    testExternalMcp: (config) => invoke('latch:test-external-mcp', config),
    authorizeExternalMcp: (config) => invoke('latch:authorize-external-mcp', config),
    disconnectExternalMcpOAuth: (url) => invoke('latch:disconnect-external-mcp-oauth', url),
    getExternalMcpOAuthStatus: (url) => invoke('latch:get-external-mcp-oauth-status', url),
    getExternalMcpOAuthStatuses: (urls) => invoke('latch:get-external-mcp-oauth-statuses', urls),
    getChromeExtensionInfo: () => invoke('latch:get-chrome-extension-info'),
    syncChromeExtension: () => invoke('latch:sync-chrome-extension'),
    openBrowserExtensions: (browserId = '') => invoke('latch:open-browser-extensions', browserId),
    getNotifierStatus: () => invoke('latch:get-notifier-status'),
    testDesktopToast: (opts = {}) => invoke('latch:test-desktop-toast', opts),

    onInstanceUpdated: (cb) => subscribe('latch:instance-updated', cb),
    onInstanceLog: (cb) => subscribe('latch:instance-log', cb),
    onCommandOutput: (cb) => subscribe('latch:instance-cmd-output', cb),
    onInstanceDeleted: (cb) => subscribe('latch:instance-deleted', cb),
    onArchiveUpdated: (cb) => subscribe('latch:archive-updated', cb),
    onLinkRegenerated: (cb) => subscribe('latch:link-regenerated', cb),
    onGlobalStatus: (cb) => subscribe('latch:global-status', cb),
    onFocusInstance: (cb) => subscribe('latch:focus-instance', cb),
    onWindowState: (cb) => subscribe('latch:window-state', cb)
  };
})();
