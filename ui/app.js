'use strict';

const state = {
  instances: [],
  archived: [],
  settings: {
    brandTitle: 'Latch',
    brandIcon: '',
    effectiveBrandIcon: '../images/latch_logo.svg',
    theme: 'dark',
    uiScale: 100,
    contextBudgetTokens: 512000,
    contextWarnPct: 70,
    contextUrgentPct: 90,
    contextIdleResetMin: 60,
    contextImageTokens: 1000,
    listDirMaxPerFolder: 25,
    extraSkillDirs: [],
    disabledSkills: [],
    disabledRules: [],
    appSystemInstructions: '',
    relaxedToolHints: false
  },
  viewMode: 'instance', // 'instance' | 'archive'
  selectedId: null,
  activeTab: 'conversations', // 'conversations' | 'intel' | 'commands' | 'logs'
  activeSegment: 'all', // 'all' | 'chats' | 'checkpoints'
  folderFilter: 'all', // 'all' | absolute folder path (synced with active folder!)
  convSearch: '',
  archiveSearch: '',
  dismissedEmptyNotice: false,
  showFileActivity: false,
  connExpanded: false,
  endpointRevealed: false,
  showToken: false,
  leftCollapsed: false,
  rightCollapsed: false,
  leftWidth: (() => {
    try { const n = Number(localStorage.getItem('latch_left_width')); return Number.isFinite(n) && n >= 210 && n <= 440 ? n : 252; } catch (e) { return 252; }
  })(),
  rightWidth: (() => {
    try { const n = Number(localStorage.getItem('latch_right_width')); return Number.isFinite(n) && n >= 300 && n <= 760 ? n : 390; } catch (e) { return 390; }
  })(),
  rightTab: 'md', // 'md' | 'changes' | 'plan'
  rightPreview: null, // { kind: 'conv'|'checkpoint'|'rule'|'skill'|'archive', id, data, folder, markdown }
  rightContextEditing: false,
  rightContextDraft: '',
  expandedDiffSteps: new Set(),
  stepDiffCache: new Map(), // `${convId}:${stepId}` -> snapshot
  convSelectMode: false,
  intelSelectMode: false,
  archiveSelectMode: false,
  selectedConvs: new Set(),
  selectedCheckpoints: new Map(), // cpId -> { checkpointId, folderPath }
  selectedInstructions: new Set(),
  selectedRules: new Set(),
  selectedSkills: new Set(),
  selectedArchived: new Set(),
  intelCache: { folder: '', git: null, rules: [], skills: [] },
  logFilter: 'all',
  pendingDeleteId: null,
  pendingRenameInstId: null,
  pendingCreateFolders: [],
  pendingHistoryAction: null,
  convModalMode: null,
  instInstrEditId: null,
  activeCmdLog: null,
  cmdFullOutputCache: new Map(), // `${instId}::${cmdId}` -> full output string
  lastRightSidebarKey: '',
  pendingBrandIcon: '',
  regenNotifications: []
};

let pendingRenderRaf = null;
function scheduleRenderAll() {
  if (pendingRenderRaf !== null) return;
  pendingRenderRaf = window.requestAnimationFrame(() => {
    pendingRenderRaf = null;
    renderAll({ fromScheduled: true });
  });
}

const el = (id) => document.getElementById(id);

function showToast(msg, type = 'success') {
  const container = el('toastContainer');
  if (!container) return;
  const item = document.createElement('div');
  item.className = 'toast-item';
  item.innerHTML = `<span class="toast-dot ${type === 'error' ? 'error' : type === 'info' ? 'info' : ''}"></span><span>${escapeHtml(msg)}</span>`;
  container.appendChild(item);
  setTimeout(() => {
    item.style.opacity = '0';
    item.style.transition = 'opacity 180ms ease';
    setTimeout(() => item.remove(), 200);
  }, 2400);
}

function escapeHtml(str) {
  return String(str || '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

function safeIconSrc(raw) {
  const s = String(raw || '').trim();
  if (/^data:image\/(png|jpeg|jpg|webp|gif|svg\+xml);base64,[A-Za-z0-9+/=\r\n]+$/i.test(s)) {
    return s;
  }
  return '../images/latch_logo.svg';
}

function folderLabel(p) {
  if (!p) return 'Workspace';
  if (String(p).trim().toLowerCase() === 'all') return 'All Folders';
  const parts = String(p).split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] || p;
}

function formatTime(ts) {
  if (!ts) return '';
  return new Date(ts).toLocaleString([], { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' });
}

function formatTokensShort(n) {
  const num = Number(n) || 0;
  if (num >= 1000000) return `${(num / 1000000).toFixed(1)}M`;
  if (num >= 1000) return `${Math.round(num / 1000)}k`;
  return String(num);
}

function maskMcpUrl(url) {
  if (!url) return '';
  return String(url).replace(/([?&]token=)[^&]+/i, '$1••••••••••••');
}

function approvalLabel(mode) {
  if (mode === 'turbo') return 'Turbo · Auto-approve';
  if (mode === 'auto') return 'Auto · Smart undo';
  if (mode === 'review') return 'Review · Prompt all';
  return 'Default · Safe';
}

function opLetter(op) {
  if (op === 'create') return 'A';
  if (op === 'delete') return 'D';
  if (op === 'revert') return 'R';
  return 'M';
}

function getSelectedInstance() {
  return state.instances.find((i) => i.id === state.selectedId) || null;
}

function getCombinedDotClass(inst) {
  if (inst.serverStatus === 'error' || inst.tunnelStatus === 'error') return 'error';
  if (inst.serverStatus === 'online' && inst.tunnelStatus === 'online') return 'online';
  if (inst.serverStatus === 'stopped' && inst.tunnelStatus === 'stopped') return '';
  return 'connecting';
}

function buildResumePrompt(idOrShortId, title) {
  const brand = state.settings.brandTitle || 'Latch';
  const label = title ? ` (${title})` : '';
  return `@${brand} resume_context conversation_id="${idOrShortId}"${label}`;
}

function resolveThemeMode(theme) {
  if (theme === 'light') return 'light';
  if (theme === 'system') {
    return window.matchMedia && window.matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark';
  }
  return 'dark';
}

function applyUiScale(scalePct) {
  const clamped = Math.min(130, Math.max(85, Math.round(Number(scalePct) || 100)));
  const factor = clamped / 100;
  if (typeof window.latchApi?.setZoomFactor === 'function') {
    try {
      window.latchApi.setZoomFactor(factor);
      document.documentElement.style.zoom = '';
      return;
    } catch (e) {}
  }
  document.documentElement.style.zoom = String(factor);
}

function applyBrandingAndTheme() {
  const s = state.settings || {};
  const title = s.brandTitle || 'Latch';
  const iconSrc = safeIconSrc(s.brandIcon || s.effectiveBrandIcon);
  const resolved = resolveThemeMode(s.theme || 'dark');

  document.documentElement.setAttribute('data-theme', resolved);
  document.title = `${title} — MCP Workspace Manager`;
  applyUiScale(s.uiScale ?? 100);

  if (el('brandTitleText')) el('brandTitleText').textContent = title;
  if (el('brandLogoImg')) el('brandLogoImg').src = iconSrc;
  if (el('emptyLogoImg')) el('emptyLogoImg').src = iconSrc;

  if (el('themeIconSun') && el('themeIconMoon')) {
    el('themeIconSun').classList.toggle('hidden', resolved !== 'dark');
    el('themeIconMoon').classList.toggle('hidden', resolved === 'dark');
  }
}

function syncSidebarLayout() {
  const shell = el('appShell');
  if (!shell) return;
  shell.style.setProperty('--left-width', `${state.leftWidth}px`);
  shell.style.setProperty('--right-width', `${state.rightWidth}px`);
  shell.classList.toggle('left-collapsed', state.leftCollapsed);
  shell.classList.toggle('right-collapsed', state.rightCollapsed);
  if (el('btnTitlebarToggleLeft')) {
    el('btnTitlebarToggleLeft').classList.toggle('is-active', !state.leftCollapsed);
  }
  if (el('btnTitlebarToggleRight')) {
    el('btnTitlebarToggleRight').classList.toggle('is-active', !state.rightCollapsed);
  }
}

function initSidebarResizers() {
  const shell = el('appShell');
  const leftHandle = el('leftResizer');
  const rightHandle = el('rightResizer');

  const attachDrag = (handle, side) => {
    if (!handle) return;
    handle.addEventListener('mousedown', (e) => {
      if (e.button !== 0) return;
      e.preventDefault();
      shell.classList.add('resizing');
      handle.classList.add('active');
      const startX = e.clientX;
      const startW = side === 'left' ? state.leftWidth : state.rightWidth;

      const onMove = (ev) => {
        const dx = ev.clientX - startX;
        const winW = window.innerWidth;
        const otherW = side === 'left'
          ? (state.rightCollapsed ? 0 : state.rightWidth)
          : (state.leftCollapsed ? 0 : state.leftWidth);
        if (side === 'left') {
          const maxLeft = Math.min(440, Math.max(210, winW - otherW - 400));
          state.leftWidth = Math.round(Math.min(maxLeft, Math.max(210, startW + dx)));
        } else {
          const maxRight = Math.min(Math.round(winW * 0.55), Math.max(300, winW - otherW - 400));
          state.rightWidth = Math.round(Math.min(maxRight, Math.max(300, startW - dx)));
        }
        syncSidebarLayout();
      };

      const onUp = () => {
        window.removeEventListener('mousemove', onMove);
        window.removeEventListener('mouseup', onUp);
        shell.classList.remove('resizing');
        handle.classList.remove('active');
        try {
          localStorage.setItem('latch_left_width', String(state.leftWidth));
          localStorage.setItem('latch_right_width', String(state.rightWidth));
        } catch (err) {}
      };

      window.addEventListener('mousemove', onMove);
      window.addEventListener('mouseup', onUp);
    });

    handle.addEventListener('dblclick', () => {
      if (side === 'left') state.leftWidth = 252;
      else state.rightWidth = 390;
      syncSidebarLayout();
      try {
        localStorage.setItem('latch_left_width', String(state.leftWidth));
        localStorage.setItem('latch_right_width', String(state.rightWidth));
      } catch (err) {}
      showToast(`Reset ${side} sidebar width`, 'info');
    });
  };

  attachDrag(leftHandle, 'left');
  attachDrag(rightHandle, 'right');
}

function toggleLeftSidebar(force) {
  state.leftCollapsed = typeof force === 'boolean' ? force : !state.leftCollapsed;
  syncSidebarLayout();
}

function toggleRightSidebar(force) {
  const wasCollapsed = state.rightCollapsed;
  state.rightCollapsed = typeof force === 'boolean' ? force : !state.rightCollapsed;
  syncSidebarLayout();
  if (wasCollapsed && !state.rightCollapsed) {
    renderRightSidebar();
  }
}

function closeAllDropdowns() {
  document.querySelectorAll('.dropdown-menu').forEach((m) => m.classList.add('hidden'));
  const ctx = el('folderContextMenu');
  if (ctx) ctx.classList.add('hidden');
}

function getDisabledFoldersSet(inst) {
  const set = new Set();
  if (inst && Array.isArray(inst.disabledFolders)) {
    for (const f of inst.disabledFolders) {
      if (f) set.add(String(f).toLowerCase());
    }
  }
  return set;
}

function getSortedFoldersForInstance(inst) {
  const raw = inst && Array.isArray(inst.folders) && inst.folders.length
    ? inst.folders
    : (inst && inst.projectDir ? [inst.projectDir] : []);
  const disabledSet = getDisabledFoldersSet(inst);
  const activeFolders = [];
  const disabledFolders = [];
  for (const f of raw) {
    if (disabledSet.has(String(f).toLowerCase())) disabledFolders.push(f);
    else activeFolders.push(f);
  }
  return {
    ordered: [...activeFolders, ...disabledFolders],
    activeFolders,
    disabledFolders,
    disabledSet
  };
}

function openFolderContextMenu(inst, folder, trigger) {
  const menu = el('folderContextMenu');
  if (!menu || !inst || !folder) return;
  closeAllDropdowns();

  const { ordered, activeFolders, disabledSet } = getSortedFoldersForInstance(inst);
  const lower = String(folder).toLowerCase();
  const isDisabled = disabledSet.has(lower);
  const isPrimary = String(inst.projectDir || '').toLowerCase() === lower;
  const canDisable = isDisabled || activeFolders.length > 1;
  const canRemove = ordered.length > 1;
  const label = folderLabel(folder);

  menu.innerHTML = `
    <div class="context-menu-header" title="${escapeHtml(folder)}">
      <span class="context-menu-title">${escapeHtml(label)}</span>
      <span class="context-menu-status ${isDisabled ? 'off' : 'on'}">${isDisabled ? 'Disabled' : 'Active'}</span>
    </div>
    <button type="button" class="context-menu-item act-f-conv">
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"></path><line x1="12" y1="8" x2="12" y2="14"></line><line x1="9" y1="11" x2="15" y2="11"></line></svg>
      <span>New Conversation…</span>
    </button>
    <button type="button" class="context-menu-item act-f-rule">
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"></path><polyline points="14 2 14 8 20 8"></polyline><line x1="12" y1="18" x2="12" y2="12"></line><line x1="9" y1="15" x2="15" y2="15"></line></svg>
      <span>Create / Edit Rule…</span>
    </button>
    <button type="button" class="context-menu-item act-f-instr">
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polygon points="12 2 15.09 8.26 22 9.27 17 14.14 18.18 21.02 12 17.77 5.82 21.02 7 14.14 2 9.27 8.91 8.26 12 2"></polygon></svg>
      <span>New Instruction…</span>
    </button>
    <div class="context-menu-sep"></div>
    <button type="button" class="context-menu-item act-f-explorer">
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"></path></svg>
      <span>Open in Explorer</span>
    </button>
    <button type="button" class="context-menu-item act-f-vscode">
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="16 18 22 12 16 6"></polyline><polyline points="8 6 2 12 8 18"></polyline></svg>
      <span>Open in VS Code</span>
    </button>
    <button type="button" class="context-menu-item act-f-term">
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="4 17 10 11 4 5"></polyline><line x1="12" y1="19" x2="20" y2="19"></line></svg>
      <span>Open Terminal Here</span>
    </button>
    <button type="button" class="context-menu-item act-f-copy">
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="9" y="9" width="13" height="13" rx="2" ry="2"></rect><path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1"></path></svg>
      <span>Copy Folder Path</span>
    </button>
    <div class="context-menu-sep"></div>
    <button type="button" class="context-menu-item act-f-primary" ${isPrimary && !isDisabled ? 'disabled title="Already the primary workspace root"' : ''}>
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"></circle><polyline points="9 12 11 14 15 10"></polyline></svg>
      <span>${isPrimary && !isDisabled ? 'Primary Workspace Root' : 'Set as Primary Root'}</span>
    </button>
    <button type="button" class="context-menu-item act-f-toggle ${isDisabled ? 'accent' : ''}" ${canDisable ? '' : 'disabled title="At least one folder must remain active in MCP"'}>
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">${isDisabled ? '<polygon points="5 3 19 12 5 21 5 3"></polygon>' : '<circle cx="12" cy="12" r="9"></circle><line x1="4.93" y1="4.93" x2="19.07" y2="19.07"></line>'}</svg>
      <span>${isDisabled ? 'Enable Folder in MCP' : 'Disable Folder'}</span>
    </button>
    <button type="button" class="context-menu-item danger act-f-remove" ${canRemove ? '' : 'disabled title="An instance must have at least one folder"'}>
      <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="3 6 5 6 21 6"></polyline><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"></path></svg>
      <span>Remove Folder</span>
    </button>
  `;

  menu.onclick = (e) => e.stopPropagation();

  menu.querySelector('.act-f-conv').onclick = () => {
    closeAllDropdowns();
    openConvModal('create', inst, null, folder);
  };
  menu.querySelector('.act-f-rule').onclick = async () => {
    closeAllDropdowns();
    let existing = (state.intelCache.rules || []).find(
      (r) => String(r.projectFolder || '').toLowerCase() === lower
    ) || null;
    if (!existing && typeof window.latchApi.getWorkspaceIntel === 'function') {
      try {
        const intel = await window.latchApi.getWorkspaceIntel(folder);
        if (intel && Array.isArray(intel.rules) && intel.rules.length) {
          existing = intel.rules[0];
        }
      } catch (e) {}
    }
    openRuleEditorModal(existing ? existing.name : 'AGENTS.md', existing ? existing.content : '', folder);
  };
  menu.querySelector('.act-f-instr').onclick = () => {
    closeAllDropdowns();
    openInstInstructionModal(inst, null, folder);
  };
  menu.querySelector('.act-f-explorer').onclick = () => {
    closeAllDropdowns();
    window.latchApi.openFolder(folder);
  };
  menu.querySelector('.act-f-vscode').onclick = () => {
    closeAllDropdowns();
    window.latchApi.openVscode(folder);
  };
  menu.querySelector('.act-f-term').onclick = () => {
    closeAllDropdowns();
    window.latchApi.openTerminal(folder);
  };
  menu.querySelector('.act-f-copy').onclick = async () => {
    closeAllDropdowns();
    await window.latchApi.copyText(folder);
    showToast(`Copied path for "${label}"`);
  };
  menu.querySelector('.act-f-primary').onclick = async () => {
    closeAllDropdowns();
    try {
      await window.latchApi.setActiveFolder(inst.id, folder);
      showToast(`Set "${label}" as primary root`);
    } catch (err) {
      showToast(err.message || 'Failed to set primary folder', 'error');
    }
  };
  menu.querySelector('.act-f-toggle').onclick = async () => {
    closeAllDropdowns();
    try {
      await window.latchApi.setFolderEnabled(inst.id, folder, isDisabled);
      showToast(isDisabled ? `Enabled "${label}" in MCP` : `Disabled "${label}" (excluded from MCP)`, 'info');
    } catch (err) {
      showToast(err.message || 'Failed to update folder state', 'error');
    }
  };
  menu.querySelector('.act-f-remove').onclick = async () => {
    closeAllDropdowns();
    try {
      await window.latchApi.removeFolderFromInstance(inst.id, folder);
      if (state.folderFilter.toLowerCase() === lower) state.folderFilter = 'all';
      showToast(`Removed "${label}"`, 'info');
    } catch (err) {
      showToast(err.message || 'Failed to remove folder', 'error');
    }
  };

  menu.style.visibility = 'hidden';
  menu.classList.remove('hidden');
  const rect = menu.getBoundingClientRect();
  let x = 16;
  let y = 16;
  if (trigger && typeof trigger.getBoundingClientRect === 'function') {
    const ar = trigger.getBoundingClientRect();
    x = ar.left;
    y = ar.bottom + 4;
    if (y + rect.height > window.innerHeight - 8) {
      y = Math.max(8, ar.top - rect.height - 4);
    }
  } else if (trigger && typeof trigger.x === 'number' && typeof trigger.y === 'number') {
    x = trigger.x;
    y = trigger.y;
  }
  const maxX = Math.max(8, window.innerWidth - rect.width - 8);
  const maxY = Math.max(8, window.innerHeight - rect.height - 8);
  menu.style.left = `${Math.max(8, Math.min(x, maxX))}px`;
  menu.style.top = `${Math.max(8, Math.min(y, maxY))}px`;
  menu.style.visibility = '';
}

async function copyMcpUrl(inst) {
  if (!inst || !inst.mcpUrl) {
    showToast('Tunnel URL not ready yet', 'info');
    return;
  }
  await window.latchApi.copyText(inst.mcpUrl);
  showToast(`Copied MCP URL for "${inst.name}"`);
}

function countItemsForFolder(inst, folderPath) {
  const lower = String(folderPath || '').toLowerCase();
  const convs = (Array.isArray(inst.conversations) ? inst.conversations : []).filter((c) => {
    if (!lower) return true;
    const cf = String(c.folder || '').toLowerCase();
    return cf === 'all' || cf === lower;
  });
  return convs.length;
}

function getPinnedIdsSet(inst) {
  const set = new Set();
  if (!inst) return set;
  if (Array.isArray(inst.pinnedConversationIds)) {
    for (const id of inst.pinnedConversationIds) {
      if (id) set.add(String(id));
    }
  }
  if (inst.pinnedConversationId) set.add(String(inst.pinnedConversationId));
  return set;
}

function getViewedFolderPath(inst) {
  if (!inst) return '';
  if (state.folderFilter && state.folderFilter !== 'all') return state.folderFilter;
  return inst.projectDir;
}

// UI Folder Filter Selection: filters Conversations, Rules & Skills in the app WITHOUT changing active MCP folders
async function selectWorkspaceFolder(inst, folder) {
  if (!inst) return;
  state.folderFilter = folder === 'all' ? 'all' : folder;
  clearConvSelections();
  renderAll();
  refreshIntelForCurrentFilter(inst);
}

function getIntelTargetForCurrentFilter(inst) {
  if (!inst) return '';
  if (state.folderFilter === 'all') {
    return getSortedFoldersForInstance(inst).ordered;
  }
  return state.folderFilter || inst.projectDir;
}

async function refreshIntelForCurrentFilter(inst) {
  if (!inst) return;
  await refreshWorkspaceIntel(getIntelTargetForCurrentFilter(inst));
}

async function refreshWorkspaceIntel(folderOrFolders) {
  if (!folderOrFolders || typeof window.latchApi.getWorkspaceIntel !== 'function') return;
  try {
    const intel = await window.latchApi.getWorkspaceIntel(folderOrFolders);
    if (intel) {
      const fallbackFolder = Array.isArray(folderOrFolders)
        ? (folderOrFolders.length > 1 ? 'all' : String(folderOrFolders[0] || ''))
        : String(folderOrFolders || '');
      state.intelCache = {
        folder: typeof intel.folder === 'string' ? intel.folder : (typeof intel.projectDir === 'string' && !Array.isArray(folderOrFolders) ? intel.projectDir : fallbackFolder),
        folders: Array.isArray(intel.folders) ? intel.folders : (Array.isArray(folderOrFolders) ? folderOrFolders : (fallbackFolder ? [fallbackFolder] : [])),
        git: intel.git || null,
        rules: Array.isArray(intel.rules) ? intel.rules : [],
        skills: Array.isArray(intel.skills) ? intel.skills : []
      };
      renderIntelTab();
      const inst = getSelectedInstance();
      if (inst && typeof folderOrFolders === 'string' && String(inst.projectDir || '').toLowerCase() === folderOrFolders.toLowerCase()) {
        renderHeaderGitBadge(state.intelCache.git);
      }
    }
  } catch (e) {}
}

function renderHeaderGitBadge(git) {
  const badge = el('headerGitBadge');
  if (!badge) return;
  if (!git || !git.isRepo) {
    badge.classList.add('hidden');
    return;
  }
  badge.classList.remove('hidden');
  badge.classList.toggle('dirty', git.dirtyCount > 0);
  badge.textContent = git.dirtyCount > 0 ? `${git.branch} · ${git.dirtyCount} modified` : git.branch;
}

// ==========================================
// LEFT SIDEBAR: INSTANCES -> FOLDERS TREE
// ==========================================
function renderSidebar() {
  el('instanceCount').textContent = String(state.instances.length);
  el('archiveCountBadge').textContent = String(state.archived.length);
  el('btnOpenArchive').classList.toggle('active', state.viewMode === 'archive');

  const list = el('instanceList');
  list.innerHTML = '';

  for (const inst of state.instances) {
    const isSelected = state.viewMode === 'instance' && inst.id === state.selectedId;
    const dotClass = getCombinedDotClass(inst);
    const { ordered: folders, activeFolders, disabledFolders, disabledSet } = getSortedFoldersForInstance(inst);
    const totalCount = countItemsForFolder(inst, '');
    const isRunning = inst.serverStatus !== 'stopped' || inst.tunnelStatus !== 'stopped';
    const showDisabledDivider = activeFolders.length > 0 && disabledFolders.length > 0;
    let renderedDisabledDivider = false;

    const card = document.createElement('div');
    card.className = `tree-inst-card ${isSelected ? 'active' : ''}`;

    const foldersHtml = isSelected ? `
      <div class="tree-folders">
        <div class="tree-folder-row ${state.folderFilter === 'all' ? 'active' : ''}">
          <button class="tree-folder-btn" data-folder="all">
            <span class="tree-folder-left">
              <svg class="svg-ic-xs" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><polygon points="12 2 2 7 12 12 22 7 12 2"></polygon><polyline points="2 17 12 22 22 17"></polyline><polyline points="2 12 12 17 22 12"></polyline></svg>
              <span>All Folders</span>
            </span>
            <span class="tree-folder-count">${totalCount}</span>
          </button>
        </div>
        ${folders.map((f) => {
          const isDisabled = disabledSet.has(f.toLowerCase());
          let dividerHtml = '';
          if (showDisabledDivider && isDisabled && !renderedDisabledDivider) {
            renderedDisabledDivider = true;
            dividerHtml = `<div class="tree-folder-divider">Disabled (${disabledFolders.length})</div>`;
          }
          const isSelectedFilter = state.folderFilter.toLowerCase() === f.toLowerCase();
          const fCount = countItemsForFolder(inst, f);
          const git = inst.folderGit && inst.folderGit[f];
          const gitTip = git && git.isRepo ? ` [${git.branch}${git.dirtyCount ? ` *${git.dirtyCount}` : ''}]` : '';
          const stateTip = isDisabled ? 'disabled — excluded from MCP' : 'active in MCP';
          return `${dividerHtml}
            <div class="tree-folder-row ${isSelectedFilter ? 'active' : ''} ${isDisabled ? 'is-disabled' : ''}" data-folder-row="${escapeHtml(f)}">
              <button class="tree-folder-btn" data-folder="${escapeHtml(f)}" title="${escapeHtml(f + gitTip)} (${stateTip} — click to filter, right-click for actions)">
                <span class="tree-folder-left">
                  <span class="active-root-dot" title="${isDisabled ? 'Disabled in MCP' : 'Active simultaneously in MCP'}"></span>
                  <svg class="svg-ic-xs" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"></path></svg>
                  <span>${escapeHtml(folderLabel(f))}</span>
                  ${isDisabled ? '<span class="tree-folder-off-tag">Off</span>' : ''}
                </span>
                <span class="tree-folder-count">${fCount}</span>
              </button>
              <button class="tree-open-btn" data-open="${escapeHtml(f)}" title="Open ${escapeHtml(folderLabel(f))} in Explorer">
                <svg class="svg-ic-xs" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"></path><polyline points="15 3 21 3 21 9"></polyline><line x1="10" y1="14" x2="21" y2="3"></line></svg>
              </button>
              <button class="tree-folder-more-btn" data-folder-menu="${escapeHtml(f)}" title="Folder Actions">
                <svg class="svg-ic-xs" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="1"></circle><circle cx="19" cy="12" r="1"></circle><circle cx="5" cy="12" r="1"></circle></svg>
              </button>
            </div>
          `;
        }).join('')}
        <button class="tree-folder-add" title="Attach another folder to this instance">
          <svg class="svg-ic-xs" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 5v14M5 12h14"></path></svg>
          <span>Attach Folder</span>
        </button>
      </div>
    ` : '';

    card.innerHTML = `
      <div class="tree-inst-row">
        <div class="tree-inst-left">
          <span class="status-dot ${dotClass}"></span>
          <span class="tree-inst-name" title="${escapeHtml(inst.name)}">${escapeHtml(inst.name)}</span>
        </div>
        <div class="tree-inst-right">
          <span class="port-tag">:${inst.port}</span>
          <button class="tree-more-btn" title="Instance Actions">
            <svg class="svg-ic-xs" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="1"></circle><circle cx="19" cy="12" r="1"></circle><circle cx="5" cy="12" r="1"></circle></svg>
          </button>
        </div>
        <div class="dropdown-menu hidden">
          <button class="dropdown-item act-rename">Rename Instance…</button>
          <button class="dropdown-item act-copy" ${inst.mcpUrl ? '' : 'disabled'}>Copy MCP URL</button>
          <button class="dropdown-item act-open">Open Active Folder</button>
          <button class="dropdown-item act-toggle">${isRunning ? 'Stop Instance' : 'Start Instance'}</button>
          <div class="dropdown-sep"></div>
          <button class="dropdown-item danger act-delete">Delete Instance…</button>
        </div>
      </div>
      ${foldersHtml}
    `;

    const row = card.querySelector('.tree-inst-row');
    const menu = card.querySelector('.dropdown-menu');

    row.onclick = () => {
      state.viewMode = 'instance';
      if (state.selectedId !== inst.id) {
        state.selectedId = inst.id;
        state.folderFilter = 'all';
        state.showToken = false;
        state.endpointRevealed = false;
        clearConvSelections();
        refreshIntelForCurrentFilter(inst);
      }
      closeAllDropdowns();
      renderAll();
    };

    card.querySelector('.tree-more-btn').onclick = (e) => {
      e.stopPropagation();
      const wasHidden = menu.classList.contains('hidden');
      closeAllDropdowns();
      if (wasHidden) menu.classList.remove('hidden');
    };
    menu.onclick = (e) => e.stopPropagation();
    menu.querySelector('.act-rename').onclick = () => { closeAllDropdowns(); openRenameInstanceModal(inst); };
    menu.querySelector('.act-copy').onclick = () => { closeAllDropdowns(); copyMcpUrl(inst); };
    menu.querySelector('.act-open').onclick = () => { closeAllDropdowns(); window.latchApi.openFolder(inst.projectDir); };
    menu.querySelector('.act-toggle').onclick = async () => {
      closeAllDropdowns();
      if (isRunning) await window.latchApi.stopInstance(inst.id);
      else await window.latchApi.startInstance(inst.id);
    };
    menu.querySelector('.act-delete').onclick = () => { closeAllDropdowns(); openDeleteModal(inst); };

    card.querySelectorAll('.tree-folder-btn').forEach((btn) => {
      btn.onclick = (e) => {
        e.stopPropagation();
        selectWorkspaceFolder(inst, btn.dataset.folder);
      };
    });
    card.querySelectorAll('.tree-open-btn').forEach((btn) => {
      btn.onclick = (e) => {
        e.stopPropagation();
        window.latchApi.openFolder(btn.dataset.open);
      };
    });
    card.querySelectorAll('.tree-folder-more-btn').forEach((btn) => {
      btn.onclick = (e) => {
        e.stopPropagation();
        openFolderContextMenu(inst, btn.dataset.folderMenu, btn);
      };
    });
    card.querySelectorAll('.tree-folder-row[data-folder-row]').forEach((folderRow) => {
      folderRow.oncontextmenu = (e) => {
        e.preventDefault();
        e.stopPropagation();
        openFolderContextMenu(inst, folderRow.dataset.folderRow, { x: e.clientX, y: e.clientY });
      };
    });
    const addBtn = card.querySelector('.tree-folder-add');
    if (addBtn) {
      addBtn.onclick = async (e) => {
        e.stopPropagation();
        await attachFolderToSelected();
      };
    }

    list.appendChild(card);
  }
}

// ==========================================
// HEADER & COLLAPSIBLE CONNECTION BAR
// ==========================================
function getTargetContextConversation(inst) {
  if (!inst) return null;
  const convs = Array.isArray(inst.conversations) ? inst.conversations : [];
  if (state.rightPreview && state.rightPreview.kind === 'conv' && state.rightPreview.instId === inst.id) {
    const previewed = convs.find((c) => c.id === state.rightPreview.id);
    if (previewed) return previewed;
  }
  const activeId = inst.contextUsage && inst.contextUsage.conversationId;
  if (activeId) {
    const byUsage = convs.find((c) => c.id === activeId);
    if (byUsage) return byUsage;
  }
  return convs[0] || null;
}

function getConvContextStats(inst, conv) {
  const instUsage = (inst && inst.contextUsage) || {};
  const budget = instUsage.budget !== undefined ? instUsage.budget : (state.settings.contextBudgetTokens ?? 512000);
  const warnRatio = instUsage.warnRatio ?? ((state.settings.contextWarnPct || 70) / 100);
  const urgentRatio = instUsage.urgentRatio ?? ((state.settings.contextUrgentPct || 90) / 100);
  const cu = (conv && conv.contextUsage) || null;
  const tokens = cu ? (Number(cu.tokens) || 0) : (!conv ? (Number(instUsage.tokens) || 0) : 0);
  const calls = cu ? (Number(cu.calls) || 0) : (!conv ? (Number(instUsage.calls) || 0) : 0);
  const ratio = budget > 0 ? Math.min(1, tokens / budget) : 0;
  const level = budget > 0 && ratio >= urgentRatio ? 'urgent' : (budget > 0 && ratio >= warnRatio ? 'warn' : '');
  return { tokens, calls, budget, warnRatio, urgentRatio, ratio, level };
}

function renderConvContextChipHtml(inst, conv, includeReset = true) {
  const s = getConvContextStats(inst, conv);
  if (!s.budget && !s.tokens) return '';
  const pctWidth = s.budget > 0 ? Math.max(s.tokens > 0 ? 6 : 0, Math.round(s.ratio * 100)) : 0;
  const text = s.budget ? `${formatTokensShort(s.tokens)} / ${formatTokensShort(s.budget)}` : `${formatTokensShort(s.tokens)} / Off`;
  const resetBtn = includeReset && conv
    ? `<button class="conv-ctx-reset btn-conv-ctx-reset" data-conv-id="${escapeHtml(conv.id)}" title="Reset context counter for this conversation"><svg class="svg-ic-xs" style="width:11px;height:11px;" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"></path><path d="M3 3v5h5"></path></svg></button>`
    : '';
  return `<span class="conv-ctx-chip ${s.level}" title="Estimated MCP tool traffic for this conversation (${s.calls} tool call${s.calls === 1 ? '' : 's'})">${s.budget ? `<span class="conv-ctx-bar"><span class="conv-ctx-bar-fill" style="width:${pctWidth}%"></span></span>` : ''}<span>${escapeHtml(text)}</span>${resetBtn}</span>`;
}

function renderHeaderAndConnection(inst) {
  const { ordered: folders, activeFolders, disabledFolders } = getSortedFoldersForInstance(inst);
  const viewedFolder = getViewedFolderPath(inst);
  el('viewName').textContent = inst.name;
  el('viewPath').textContent = state.folderFilter === 'all' && folders.length > 1
    ? `${activeFolders.length} active folder${activeFolders.length === 1 ? '' : 's'}${disabledFolders.length ? ` (${disabledFolders.length} disabled)` : ''} · ${activeFolders.map((f) => folderLabel(f)).join(', ')}`
    : viewedFolder;

  const viewedLower = String(viewedFolder || '').toLowerCase();
  const cachedFolderLower = String((state.intelCache && state.intelCache.folder) || '').toLowerCase();
  const git = (inst.folderGit && inst.folderGit[viewedFolder]) || (viewedLower && cachedFolderLower === viewedLower ? state.intelCache.git : null);
  renderHeaderGitBadge(git);

  // Live Agent Activity indicator
  const actPill = el('liveActivityPill');
  const act = inst.liveActivity;
  if (act && act.active && (Date.now() - (act.ts || 0) < 120000)) {
    actPill.classList.remove('hidden');
    el('liveActivityText').textContent = act.detail ? `${act.tool}: ${act.detail}` : `Running ${act.tool}…`;
  } else {
    actPill.classList.add('hidden');
  }

  // Status cluster
  const cluster = el('statusCluster');
  const dot = el('statusClusterDot');
  const txt = el('statusClusterText');
  const isRunning = inst.serverStatus !== 'stopped' || inst.tunnelStatus !== 'stopped';
  const dotClass = getCombinedDotClass(inst);

  cluster.className = `status-cluster ${dotClass}`;
  dot.className = `status-dot ${dotClass}`;
  if (inst.serverStatus === 'online' && inst.tunnelStatus === 'online') txt.textContent = 'Server Online · Tunnel Online';
  else if (!isRunning) txt.textContent = 'Server Offline';
  else txt.textContent = `Server: ${inst.serverStatus} · Tunnel: ${inst.tunnelStatus}`;

  el('runBtnLabel').textContent = isRunning ? 'Stop' : 'Start';
  el('runBtnIcon').innerHTML = isRunning
    ? '<rect x="6" y="6" width="12" height="12" rx="2" fill="#f87171"></rect>'
    : '<polygon points="6 4 20 12 6 20 6 4" fill="#10b981"></polygon>';

  const isTailscale = inst.tunnelProvider === 'tailscale';
  el('btnRestartTunnel').disabled = !isRunning;
  el('resyncBtnLabel').textContent = isTailscale ? 'Re-sync' : 'New Link';
  el('btnCopyHeader').disabled = !inst.mcpUrl;
  el('btnCopySummaryUrl').disabled = !inst.mcpUrl;
  el('btnCopyUrlBox').disabled = !inst.mcpUrl;

  // Collapsed summary bar
  el('summaryEndpointUrl').textContent = inst.mcpUrl ? maskMcpUrl(inst.mcpUrl) : (isTailscale ? 'Waiting for Tailscale Funnel URL…' : 'Waiting for Cloudflare tunnel URL…');
  el('summaryPort').textContent = String(inst.port);
  const apBadge = el('summaryApprovalBadge');
  apBadge.className = `summary-badge approval mode-${inst.approvalMode}`;
  el('summaryApprovalText').textContent = approvalLabel(inst.approvalMode);
  el('summaryTunnelText').textContent = isTailscale ? 'Tailscale Funnel' : 'Cloudflare Tunnel';

  // Expanded config panel
  const connBar = document.querySelector('.conn-bar');
  connBar.classList.toggle('open', state.connExpanded);
  el('configureBtnLabel').textContent = state.connExpanded ? 'Hide Config' : 'Configure';

  el('mcpUrlInput').value = inst.mcpUrl ? (state.endpointRevealed ? inst.mcpUrl : maskMcpUrl(inst.mcpUrl)) : '';
  el('btnToggleEndpointMask').title = state.endpointRevealed ? 'Mask Token in URL' : 'Reveal Token in URL';
  if (el('endpointEyeOpen') && el('endpointEyeOff')) {
    el('endpointEyeOpen').classList.toggle('hidden', state.endpointRevealed);
    el('endpointEyeOff').classList.toggle('hidden', !state.endpointRevealed);
  }
  el('metaPort').textContent = String(inst.port);
  el('metaToken').textContent = state.showToken ? inst.authToken : '••••••••••••••••••••';
  el('btnToggleToken').title = state.showToken ? 'Hide Auth Token' : 'Show Auth Token';
  if (el('tokenEyeOpen') && el('tokenEyeOff')) {
    el('tokenEyeOpen').classList.toggle('hidden', state.showToken);
    el('tokenEyeOff').classList.toggle('hidden', !state.showToken);
  }
  el('approvalModeSelect').value = inst.approvalMode;
  el('tunnelProviderSelect').value = isTailscale ? 'tailscale' : 'cloudflare';
  if (el('btnRotateTailscaleHost')) {
    el('btnRotateTailscaleHost').classList.toggle('hidden', !isTailscale);
  }
  if (el('btnMenuRotateTailscaleHost')) {
    el('btnMenuRotateTailscaleHost').classList.toggle('hidden', !isTailscale);
  }
  if (el('btnMenuNewTunnelLink')) {
    el('btnMenuNewTunnelLink').textContent = isTailscale ? 'Re-sync Tailscale Funnel' : 'New Cloudflare Link';
    el('btnMenuNewTunnelLink').disabled = !isRunning;
  }

  renderWorkspaceChips(inst);
  renderAllowedCommands(inst);
}

function renderWorkspaceChips(inst) {
  const wrap = el('workspaceChips');
  wrap.innerHTML = '';
  const { ordered: folders, disabledSet } = getSortedFoldersForInstance(inst);

  for (const folder of folders) {
    const isDisabled = disabledSet.has(folder.toLowerCase());
    const isFiltered = state.folderFilter !== 'all' && folder.toLowerCase() === state.folderFilter.toLowerCase();
    const chip = document.createElement('div');
    chip.className = `ws-chip${isFiltered ? ' active' : ''}${isDisabled ? ' is-disabled' : ''}`;
    chip.title = `${folder} (${isDisabled ? 'disabled — excluded from MCP' : 'active in MCP'} · click to filter, right-click for actions)`;
    const label = folderLabel(folder);
    chip.innerHTML = `
      <span class="ws-chip-dot" title="${isDisabled ? 'Disabled in MCP' : 'Active in MCP'}"></span>
      <span>${escapeHtml(label)}</span>
      ${isDisabled ? '<span class="ws-chip-off-tag">Off</span>' : ''}
      <button class="ws-chip-icon btn-chip-open" title="Open ${escapeHtml(label)} in Explorer">
        <svg class="svg-ic-xs" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"></path><polyline points="15 3 21 3 21 9"></polyline><line x1="10" y1="14" x2="21" y2="3"></line></svg>
      </button>
      ${folders.length > 1 ? '<button class="ws-chip-del" title="Detach folder">&times;</button>' : ''}
    `;
    chip.onclick = (e) => {
      if (e.target.closest('.btn-chip-open') || e.target.classList.contains('ws-chip-del')) return;
      selectWorkspaceFolder(inst, folder);
    };
    chip.oncontextmenu = (e) => {
      e.preventDefault();
      e.stopPropagation();
      openFolderContextMenu(inst, folder, { x: e.clientX, y: e.clientY });
    };
    chip.querySelector('.btn-chip-open').onclick = (e) => {
      e.stopPropagation();
      window.latchApi.openFolder(folder);
    };
    const delBtn = chip.querySelector('.ws-chip-del');
    if (delBtn) {
      delBtn.onclick = async (e) => {
        e.stopPropagation();
        await window.latchApi.removeFolderFromInstance(inst.id, folder);
        if (state.folderFilter.toLowerCase() === folder.toLowerCase()) state.folderFilter = 'all';
        showToast(`Detached "${label}"`, 'info');
      };
    }
    wrap.appendChild(chip);
  }
}

function renderAllowedCommands(inst) {
  const row = el('allowedCommandsRow');
  const wrap = el('allowedCommandsChips');
  const cmds = Array.isArray(inst.allowedCommands) ? inst.allowedCommands : [];
  if (!cmds.length) {
    row.classList.add('hidden');
    return;
  }
  row.classList.remove('hidden');
  wrap.innerHTML = '';
  for (const prefix of cmds) {
    const chip = document.createElement('div');
    chip.className = 'ws-chip';
    chip.innerHTML = `<code>${escapeHtml(prefix)}</code><button class="ws-chip-del" title="Revoke always-allow">&times;</button>`;
    chip.querySelector('.ws-chip-del').onclick = async () => {
      await window.latchApi.removeAllowedCommand(inst.id, prefix);
      showToast(`Removed "${prefix}" from always-allow list`, 'info');
    };
    wrap.appendChild(chip);
  }
}

function renderApprovals(inst) {
  const banner = el('approvalBanner');
  if (!inst.approvals || !inst.approvals.length) {
    banner.classList.add('hidden');
    banner.innerHTML = '';
    return;
  }
  const req = inst.approvals[0];
  banner.classList.remove('hidden');
  banner.innerHTML = `
    <div style="min-width:0;">
      <strong>Approval Required (${inst.approvals.length}):</strong>
      <span>${escapeHtml(req.action)}</span> — <code>${escapeHtml(req.detail)}</code>
      ${req.reason ? `<div class="muted">${escapeHtml(req.reason)}</div>` : ''}
    </div>
    <div class="inline-row" style="flex-wrap:wrap;">
      <button id="btnApproveReq" class="btn btn-primary btn-sm">Approve</button>
      ${req.commandPrefix ? `<button id="btnAlwaysAllowReq" class="btn btn-secondary btn-sm">Always Allow <code>${escapeHtml(req.commandPrefix)}</code></button>` : ''}
      <button id="btnDenyReq" class="btn btn-danger btn-sm">Deny</button>
    </div>
  `;
  banner.querySelector('#btnApproveReq').onclick = () => window.latchApi.answerApproval(inst.id, req.id, true);
  const alwaysBtn = banner.querySelector('#btnAlwaysAllowReq');
  if (alwaysBtn) {
    alwaysBtn.onclick = () => {
      window.latchApi.answerApproval(inst.id, req.id, true, req.commandPrefix);
      showToast(`Always allowing "${req.commandPrefix}" for this instance`);
    };
  }
  banner.querySelector('#btnDenyReq').onclick = () => window.latchApi.answerApproval(inst.id, req.id, false);
}

function renderTunnelBanner(inst) {
  const banner = el('tunnelBanner');
  if (!inst || (inst.tunnelStatus !== 'error' && !inst.tunnelActionUrl)) {
    banner.classList.add('hidden');
    banner.innerHTML = '';
    return;
  }
  const isNotFound = /not found/i.test(inst.errorMessage || '');
  banner.classList.remove('hidden');
  banner.innerHTML = `
    <div style="min-width:0;">
      <strong>Tunnel Issue:</strong>
      <span style="word-break: break-word;">${escapeHtml(inst.errorMessage || 'Tunnel failed to connect.')}</span>
    </div>
    <div class="inline-row">
      ${isNotFound ? '<button id="btnBannerBrowseTs" class="btn btn-primary btn-sm">Choose tailscale.exe…</button>' : ''}
      ${inst.tunnelActionUrl ? '<button id="btnOpenTunnelAction" class="btn btn-primary btn-sm">Open Tailscale Enable Link</button>' : ''}
      <button id="btnRetryTunnelBanner" class="btn btn-secondary btn-sm">Retry</button>
    </div>
  `;
  if (isNotFound) {
    banner.querySelector('#btnBannerBrowseTs').onclick = async () => {
      const picked = await window.latchApi.pickTailscaleExe();
      if (!picked) return;
      await window.latchApi.updateSettings({ tailscalePath: picked }, false);
      showToast('Tailscale CLI path saved');
      window.latchApi.restartTunnel(inst.id);
    };
  }
  if (inst.tunnelActionUrl) banner.querySelector('#btnOpenTunnelAction').onclick = () => window.latchApi.openExternal(inst.tunnelActionUrl);
  banner.querySelector('#btnRetryTunnelBanner').onclick = () => window.latchApi.restartTunnel(inst.id);
}

// ==========================================
// MULTI-SELECT HELPERS
// ==========================================
function clearConvSelections(exitMode = false) {
  state.selectedConvs.clear();
  state.selectedCheckpoints.clear();
  if (exitMode) state.convSelectMode = false;
  syncConvBulkBar();
}

function syncConvBulkBar() {
  const total = state.selectedConvs.size;
  const bar = el('convBulkBar');
  const modeBtn = el('btnSelectConvMode');
  if (modeBtn) {
    modeBtn.classList.toggle('select-active', state.convSelectMode);
    modeBtn.textContent = state.convSelectMode ? 'Done Selecting' : 'Select Items';
  }
  if (!bar) return;
  bar.classList.toggle('hidden', !state.convSelectMode && total === 0);
  el('convSelectedCount').textContent = `${total} selected`;
  el('btnBulkArchiveConv').disabled = total === 0;
  el('btnBulkDeleteConv').disabled = total === 0;

  const inst = getSelectedInstance();
  const selAllBtn = el('btnSelectAllConv');
  if (selAllBtn && inst) {
    const { convs } = getFilteredConversationsAndCheckpoints(inst);
    const visibleTotal = convs.length;
    selAllBtn.textContent = visibleTotal > 0 && total >= visibleTotal ? 'Deselect All' : 'Select All';
  }
}

function clearIntelSelections(exitMode = false) {
  state.selectedInstructions.clear();
  state.selectedRules.clear();
  state.selectedSkills.clear();
  if (exitMode) state.intelSelectMode = false;
  syncIntelBulkBar();
}

function syncIntelBulkBar() {
  const total = state.selectedInstructions.size + state.selectedRules.size + state.selectedSkills.size;
  const bar = el('intelBulkBar');
  const modeBtn = el('btnSelectIntelMode');
  if (modeBtn) {
    modeBtn.classList.toggle('select-active', state.intelSelectMode);
    modeBtn.textContent = state.intelSelectMode ? 'Done Selecting' : 'Select Items';
  }
  if (!bar) return;
  bar.classList.toggle('hidden', !state.intelSelectMode && total === 0);
  el('intelSelectedCount').textContent = `${total} selected`;
  el('btnBulkEnableIntel').disabled = total === 0;
  el('btnBulkDisableIntel').disabled = total === 0;
  el('btnBulkDeleteIntel').disabled = state.selectedInstructions.size === 0;

  const inst = getSelectedInstance();
  const instrCount = getFilteredInstanceInstructions(inst).length;
  const visibleTotal = instrCount + (state.intelCache.rules || []).length + (state.intelCache.skills || []).length;
  const selAllBtn = el('btnSelectAllIntel');
  if (selAllBtn) {
    selAllBtn.textContent = visibleTotal > 0 && total >= visibleTotal ? 'Deselect All' : 'Select All';
  }
}

function clearArchiveSelections(exitMode = false) {
  state.selectedArchived.clear();
  if (exitMode) state.archiveSelectMode = false;
  syncArchiveBulkBar();
}

function syncArchiveBulkBar() {
  const total = state.selectedArchived.size;
  const bar = el('archiveBulkBar');
  const modeBtn = el('btnSelectArchiveMode');
  if (modeBtn) {
    modeBtn.classList.toggle('select-active', state.archiveSelectMode);
    modeBtn.textContent = state.archiveSelectMode ? 'Done Selecting' : 'Select Items';
  }
  if (!bar) return;
  bar.classList.toggle('hidden', !state.archiveSelectMode && total === 0);
  el('archiveSelectedCount').textContent = `${total} selected`;
  const sel = el('bulkArchiveRestoreTarget');
  if (sel) {
    sel.innerHTML = state.instances.length
      ? state.instances.map((i) => `<option value="${escapeHtml(i.id)}">${escapeHtml(i.name)} (:${i.port})</option>`).join('')
      : '<option value="">Create an instance first</option>';
    sel.disabled = !state.instances.length;
    el('btnBulkRestoreArchive').disabled = !state.instances.length || total === 0;
  }
  el('btnBulkDeleteArchive').disabled = total === 0;
  const visibleTotal = getFilteredArchived().length;
  const selAllBtn = el('btnSelectAllArchive');
  if (selAllBtn) {
    selAllBtn.textContent = visibleTotal > 0 && total >= visibleTotal ? 'Deselect All' : 'Select All';
  }
}

// ==========================================
// TAB 1: CONVERSATIONS, PER-CHAT FILE CHANGES & CHECKPOINTS
// ==========================================
function flashCopiedButton(btn) {
  if (!btn) return;
  const orig = btn.innerHTML;
  btn.classList.add('copied');
  btn.innerHTML = `<svg class="svg-ic-xs" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><polyline points="20 6 9 17 4 12"></polyline></svg><span>Copied</span>`;
  setTimeout(() => { btn.classList.remove('copied'); btn.innerHTML = orig; }, 1500);
}

function getFilteredConversationsAndCheckpoints(inst) {
  const q = state.convSearch.trim().toLowerCase();
  const allConvs = Array.isArray(inst.conversations) ? inst.conversations : [];

  const pinnedSet = getPinnedIdsSet(inst);
  const convs = allConvs
    .filter((c) => {
      const cf = String(c.folder || '').toLowerCase();
      if (state.folderFilter !== 'all' && cf !== 'all' && cf !== state.folderFilter.toLowerCase()) return false;
      if (!q) return true;
      const legacyMatch = Array.isArray(c.legacyIds) && c.legacyIds.some((lid) => String(lid || '').toLowerCase().includes(q));
      return legacyMatch || [c.title, c.id, c.latestShortId, c.latestCheckpointId, c.summaryPreview, c.folder].some((v) => String(v || '').toLowerCase().includes(q));
    })
    .sort((a, b) => {
      const aPin = pinnedSet.has(a.id) ? 1 : 0;
      const bPin = pinnedSet.has(b.id) ? 1 : 0;
      if (aPin !== bPin) return bPin - aPin;
      return (b.updatedAt || b.createdAt || 0) - (a.updatedAt || a.createdAt || 0);
    });

  return { convs, cps: [] };
}

function renderConversationsTab(inst) {
  const { convs } = getFilteredConversationsAndCheckpoints(inst);

  if (el('segChatsCount')) el('segChatsCount').textContent = String(convs.length);

  const notice = el('emptyChatsNotice');
  notice.classList.toggle('hidden', convs.length > 0 || state.dismissedEmptyNotice);

  const convContainer = el('conversationsList');
  convContainer.innerHTML = '';

  const pinnedSet = getPinnedIdsSet(inst);
  for (const conv of convs) {
    const steps = Array.isArray(conv.steps) ? conv.steps : [];
    const activeSteps = steps.filter((s) => !s.reverted);
    const plan = Array.isArray(conv.plan) ? conv.plan : [];
    const resumeRef = /^(CONV|CTX)-[0-9A-Za-z]{4,}$/i.test(conv.id)
      ? conv.id
      : (conv.latestShortId || conv.id);
    const isPinned = pinnedSet.has(conv.id);
    const isPreviewed = state.rightPreview && state.rightPreview.kind === 'conv' && state.rightPreview.id === conv.id;
    const isChecked = state.selectedConvs.has(conv.id);

    const donePlanCount = plan.filter((p) => p.completed).length;
    const planHtml = plan.length ? `
      <div class="conv-plan-inline">
        <div class="conv-plan-head">
          <span>Plan Checklist</span>
          <span class="mono">${donePlanCount}/${plan.length} completed</span>
        </div>
        ${plan.slice(0, 5).map((m) => `
          <div class="conv-plan-row${m.completed ? ' done' : ''}">
            <span class="conv-plan-chk">${m.completed ? '&#10003;' : ''}</span>
            <span>${escapeHtml(`${m.id}. ${m.task}`)}</span>
          </div>
        `).join('')}
        ${plan.length > 5 ? `<div class="muted" style="font-size:11px; margin-top:2px;">+${plan.length - 5} more milestone(s) — click Plan to view all</div>` : ''}
      </div>
    ` : '';

    const card = document.createElement('article');
    card.className = `conv-card${isPreviewed ? ' selected-preview' : ''}`;
    card.innerHTML = `
      <div class="card-select-wrap">
        ${state.convSelectMode ? `<input type="checkbox" class="card-chk chk-conv" ${isChecked ? 'checked' : ''} />` : ''}
        <div style="flex:1; min-width:0;">
          <div class="card-row-top">
            <div class="card-main-col">
              <div class="card-title-line">
                <span class="resume-id-chip btn-copy-rid" title="Click to copy Conversation ID">${escapeHtml(resumeRef)}</span>
                <strong>${escapeHtml(conv.title || conv.id)}</strong>
                ${isPinned ? '<span class="pin-badge">Pinned Active</span>' : ''}
                <span class="folder-tag" title="${escapeHtml(conv.folder || inst.projectDir)}">${escapeHtml(folderLabel(conv.folder || inst.projectDir))}</span>
              </div>
              <div class="card-meta">
                ${resumeRef !== conv.id ? `<code>${escapeHtml(conv.id)}</code><span>&middot;</span>` : ''}
                ${renderConvContextChipHtml(inst, conv)}
                <span>&middot;</span>
                <span>${activeSteps.length}/${steps.length} file edit${steps.length === 1 ? '' : 's'}</span>
                ${plan.length ? `<span>&middot; ${donePlanCount}/${plan.length} plan steps</span>` : ''}
                <span>&middot;</span>
                <span>Updated ${formatTime(conv.updatedAt || conv.createdAt)}</span>
              </div>
              ${conv.summaryPreview ? `<p class="card-summary">${escapeHtml(conv.summaryPreview)}</p>` : ''}
            </div>

            <div class="card-actions">
              <button class="btn-calm btn-pin-conv ${isPinned ? 'pinned' : ''}" title="${isPinned ? 'Unpin this conversation' : 'Pin so MCP edits automatically attach to this conversation'}">${isPinned ? 'Unpin' : 'Pin'}</button>
              <button class="btn-calm btn-copy-resume">Copy Resume Prompt</button>
              <button class="btn-calm btn-edit-context" title="Edit living conversation context Markdown">Edit Context</button>
              ${plan.length ? `<button class="btn-calm btn-open-plan" title="View plan checklist in preview">Plan (${donePlanCount}/${plan.length})</button>` : ''}
              <button class="btn-calm btn-open-changes" title="View file changes, inline diffs & rollback">Changes (${steps.length})</button>
              <button class="btn-calm btn-rename-conv">Rename</button>
              <button class="btn-calm btn-archive-conv">Archive</button>
            </div>
          </div>
          ${planHtml}
        </div>
      </div>
    `;

    card.onclick = (e) => {
      if (e.target.closest('button') || e.target.closest('input')) return;
      if (state.convSelectMode) {
        if (state.selectedConvs.has(conv.id)) state.selectedConvs.delete(conv.id);
        else state.selectedConvs.add(conv.id);
        renderConversationsTab(inst);
        return;
      }
      openConversationPreview(inst, conv, 'md');
    };
    const chkConv = card.querySelector('.chk-conv');
    if (chkConv) {
      chkConv.onchange = (e) => {
        if (e.target.checked) state.selectedConvs.add(conv.id);
        else state.selectedConvs.delete(conv.id);
        syncConvBulkBar();
      };
    }
    const planBtn = card.querySelector('.btn-open-plan');
    if (planBtn) {
      planBtn.onclick = (e) => {
        e.stopPropagation();
        openConversationPreview(inst, conv, 'plan');
      };
    }
    card.querySelector('.btn-copy-rid').onclick = async (e) => {
      e.stopPropagation();
      await window.latchApi.copyText(resumeRef);
      showToast(`Copied ID ${resumeRef}`);
    };
    const ctxResetBtn = card.querySelector('.btn-conv-ctx-reset');
    if (ctxResetBtn) {
      ctxResetBtn.onclick = async (e) => {
        e.stopPropagation();
        await window.latchApi.resetContextMeter(inst.id, conv.id);
        showToast(`Reset context counter for "${conv.title || conv.id}"`, 'info');
      };
    }
    card.querySelector('.btn-pin-conv').onclick = async (e) => {
      e.stopPropagation();
      const nextPinned = !isPinned;
      await window.latchApi.pinConversation(inst.id, conv.id, nextPinned);
      showToast(nextPinned ? `Pinned "${conv.title}"` : `Unpinned "${conv.title}"`, 'info');
    };
    const copyBtn = card.querySelector('.btn-copy-resume');
    copyBtn.onclick = async (e) => {
      e.stopPropagation();
      const prompt = buildResumePrompt(resumeRef, conv.title);
      await window.latchApi.copyText(prompt);
      flashCopiedButton(copyBtn);
      showToast('Resume prompt copied');
    };
    const editCtxBtn = card.querySelector('.btn-edit-context');
    if (editCtxBtn) {
      editCtxBtn.onclick = (e) => {
        e.stopPropagation();
        openConversationPreview(inst, conv, 'md', { startEditing: true });
      };
    }
    card.querySelector('.btn-open-changes').onclick = (e) => {
      e.stopPropagation();
      openConversationPreview(inst, conv, 'changes');
    };
    card.querySelector('.btn-rename-conv').onclick = (e) => {
      e.stopPropagation();
      openConvModal('rename', inst, conv);
    };
    card.querySelector('.btn-archive-conv').onclick = async (e) => {
      e.stopPropagation();
      await window.latchApi.archiveConversation(inst.id, conv.id);
      showToast(`Archived "${conv.title}"`, 'info');
    };

    convContainer.appendChild(card);
  }

  // Unassigned File Activity (collapsible, unobtrusive)
  const activityBlock = el('fileActivityBlock');
  const hist = Array.isArray(inst.history) ? inst.history : [];
  if (hist.length > 0) {
    activityBlock.classList.remove('hidden');
    el('fileActivityCount').textContent = String(hist.length);
    el('btnToggleFileActivity').textContent = state.showFileActivity ? 'Hide' : 'Show';
    const activityList = el('fileActivityList');
    activityList.classList.toggle('hidden', !state.showFileActivity);
    if (state.showFileActivity) {
      activityList.innerHTML = hist.slice(0, 60).map((h) => `
        <div class="table-row">
          <div class="row-left">
            <span class="op-pill op-${escapeHtml(h.op)}">${opLetter(h.op)}</span>
            <code>${escapeHtml(h.path)}</code>
            <span class="muted" style="font-size:11px; margin-left:6px;">${escapeHtml(h.tool)} &middot; ${formatTime(h.ts)}</span>
          </div>
          <div class="inline-row">
            <span class="diff-add mono" style="font-size:11px;">+${h.added || 0}</span>
            <span class="diff-del mono" style="font-size:11px;">-${h.removed || 0}</span>
          </div>
        </div>
      `).join('');
    }
  } else {
    activityBlock.classList.add('hidden');
  }

  syncConvBulkBar();
}

// ==========================================
// RIGHT PREVIEW SIDEBAR (Markdown + Inline Diffs + Plan)
// ==========================================
function buildEditableContextTemplate(conv, storageFolder) {
  const brand = (state.settings && state.settings.brandTitle) || 'Latch';
  const cid = (conv && conv.id) || 'CONV-NEW';
  const title = (conv && conv.title) || cid;
  return [
    `# ${brand} context checkpoint ${cid}`,
    '',
    `- Resume ID: ${cid}`,
    `- Created: ${new Date().toISOString()}`,
    `- Project: ${storageFolder || ''}`,
    `- Title: ${title}`,
    `- Conversation: ${cid}`,
    '',
    '## Summary',
    '',
    '',
    '## Next steps',
    '- ',
    '',
    '## Key files',
    '- ',
    ''
  ].join('\n');
}

async function saveActiveRightContextEdit() {
  const p = state.rightPreview;
  if (!p || (p.kind !== 'conv' && p.kind !== 'checkpoint')) return;
  if (typeof window.latchApi.saveConversationContext !== 'function') {
    showToast('Context editing API unavailable — restart Latch', 'error');
    return;
  }
  const content = String(state.rightContextDraft || '');
  if (!content.trim()) {
    showToast('Context cannot be empty', 'error');
    return;
  }
  const inst = getSelectedInstance();
  const instId = p.instId || (inst ? inst.id : '');
  const isConv = p.kind === 'conv';
  const liveConv = isConv && inst
    ? ((inst.conversations || []).find((c) => c.id === p.id) || p.data)
    : null;
  const checkpointId = isConv
    ? ((liveConv && (liveConv.latestCheckpointId || liveConv.id)) || p.id)
    : p.id;
  const conversationId = isConv
    ? p.id
    : ((p.data && p.data.conversationId) || '');
  const title = isConv
    ? ((liveConv && liveConv.title) || '')
    : ((p.data && p.data.title) || '');

  try {
    const res = await window.latchApi.saveConversationContext({
      id: instId,
      folderPath: p.folder,
      checkpointId,
      conversationId,
      title,
      content
    });
    if (!res || !res.ok || !res.detail) {
      showToast('Failed to save conversation context', 'error');
      return;
    }
    p.markdown = res.detail.content;
    p.hasSavedFile = true;
    if (p.kind === 'checkpoint') {
      p.data = { ...p.data, ...res.detail };
    }
    state.rightContextEditing = false;
    state.rightContextDraft = '';
    state.lastRightSidebarKey = '';
    renderRightSidebar();
    showToast('Conversation context saved', 'success');
  } catch (err) {
    showToast(`Save failed: ${(err && err.message) || err}`, 'error');
  }
}

async function openCheckpointPreview(folderPath, checkpointId, { startEditing = false } = {}) {
  const detail = await window.latchApi.getCheckpointDetail(folderPath, checkpointId);
  if (!detail) {
    showToast('Checkpoint file not found', 'error');
    return;
  }
  const inst = getSelectedInstance();
  state.rightPreview = {
    kind: 'checkpoint',
    id: detail.id,
    instId: inst ? inst.id : '',
    folder: detail.folder || folderPath,
    data: detail,
    hasSavedFile: true,
    markdown: detail.content || detail.summaryPreview || ''
  };
  state.rightTab = 'md';
  state.rightContextEditing = Boolean(startEditing);
  state.rightContextDraft = startEditing ? (state.rightPreview.markdown || '') : '';
  state.rightCollapsed = false;
  syncSidebarLayout();
  renderRightSidebar();
  if (inst && state.viewMode === 'instance') renderConversationsTab(inst);
}

async function ensureLatestStepExpanded(instId, conv) {
  const steps = Array.isArray(conv && conv.steps) ? conv.steps : [];
  if (!steps.length) return;
  const anyExpanded = steps.some((s) => state.expandedDiffSteps.has(`${conv.id}:${s.id}`));
  const targetStep = steps[steps.length - 1];
  const key = `${conv.id}:${targetStep.id}`;
  if (!anyExpanded) state.expandedDiffSteps.add(key);
  if (!state.stepDiffCache.has(key)) {
    const snap = await window.latchApi.getStepDiff(conv.id, targetStep.id, instId || '');
    state.stepDiffCache.set(key, snap || { diff: '' });
  }
}

async function openConversationPreview(inst, conv, subTab = 'md', { startEditing = false } = {}) {
  const isAllScope = String(conv.folder || '').toLowerCase() === 'all';
  const storageFolder = (!isAllScope && conv.folder) ? conv.folder : inst.projectDir;
  const workspaceDisplay = isAllScope ? 'All Folders' : storageFolder;
  let md = `# ${conv.title || conv.id}\n\n- **Conversation ID:** \`${conv.id}\`\n- **Workspace:** \`${workspaceDisplay}\`\n- **Updated:** ${formatTime(conv.updatedAt || conv.createdAt)}\n`;
  const cpKey = conv.latestCheckpointId || conv.id;
  const detail = await window.latchApi.getCheckpointDetail(storageFolder, cpKey);
  const hasSavedFile = Boolean(detail && detail.content);
  if (hasSavedFile) {
    md = detail.content;
  } else if (Array.isArray(conv.steps) && conv.steps.length) {
    md += `\n## Recent File Edits\n` + conv.steps.slice(-20).map((s) => `- **#${s.index}** \`${s.op.toUpperCase()}\` \`${s.path}\` (+${s.added || 0}/-${s.removed || 0})${s.reverted ? ' *(reverted)*' : ''}`).join('\n');
  } else {
    md += `\nNo living context summary written yet. As edits and milestones happen, \`compact_context\` updates this conversation in place automatically.`;
  }

  state.rightPreview = {
    kind: 'conv',
    id: conv.id,
    instId: inst.id,
    folder: storageFolder,
    data: conv,
    hasSavedFile,
    markdown: md
  };
  state.rightTab = startEditing ? 'md' : subTab;
  state.rightContextEditing = Boolean(startEditing);
  state.rightContextDraft = startEditing
    ? (hasSavedFile ? md : buildEditableContextTemplate(conv, storageFolder))
    : '';
  state.rightCollapsed = false;
  if (state.rightTab === 'changes') {
    await ensureLatestStepExpanded(inst.id, conv);
  }
  syncSidebarLayout();
  renderHeaderAndConnection(inst);
  renderRightSidebar();
  renderConversationsTab(inst);
}

function openInstInstructionPreview(inst, item) {
  state.rightContextEditing = false;
  state.rightContextDraft = '';
  const scope = !item.targetFolder || item.targetFolder === 'all' ? 'All Folders' : folderLabel(item.targetFolder);
  state.rightPreview = {
    kind: 'inst-instruction',
    id: item.id,
    instId: inst.id,
    folder: item.targetFolder || 'all',
    data: item,
    markdown: `# ${item.title}\n\n- **Scope:** ${scope}\n- **Status:** ${item.enabled === false ? 'Disabled' : 'Enabled'}\n\n---\n\n${item.content || ''}`
  };
  state.rightCollapsed = false;
  syncSidebarLayout();
  renderRightSidebar();
  renderIntelTab();
}

function openRulePreview(rule) {
  state.rightContextEditing = false;
  state.rightContextDraft = '';
  state.rightPreview = {
    kind: 'rule',
    id: rule.filePath,
    folder: state.intelCache.folder,
    data: rule,
    markdown: rule.content || ''
  };
  state.rightCollapsed = false;
  syncSidebarLayout();
  renderRightSidebar();
  renderIntelTab();
}

async function openSkillPreview(folderPath, skill) {
  state.rightContextEditing = false;
  state.rightContextDraft = '';
  const detail = await window.latchApi.readSkillDetail(folderPath, skill.id);
  if (!detail) {
    showToast('Could not read skill file', 'error');
    return;
  }
  state.rightPreview = {
    kind: 'skill',
    id: detail.id,
    folder: folderPath,
    data: detail,
    markdown: detail.content || ''
  };
  state.rightCollapsed = false;
  syncSidebarLayout();
  renderRightSidebar();
  renderIntelTab();
}

function openArchivePreview(item, cp) {
  state.rightContextEditing = false;
  state.rightContextDraft = '';
  state.rightPreview = {
    kind: 'archive',
    id: item.archiveId,
    folder: item.folder,
    data: { item, cp },
    markdown: (cp && cp.content) || `# ${item.title}\n\nArchived from **${item.sourceInstanceName || 'Deleted Instance'}**.`
  };
  state.rightCollapsed = false;
  syncSidebarLayout();
  renderRightSidebar();
}

async function toggleStepDiff(convId, stepId, instId = '') {
  const key = `${convId}:${stepId}`;
  if (state.expandedDiffSteps.has(key)) {
    state.expandedDiffSteps.delete(key);
    renderRightSidebar();
    return;
  }
  state.expandedDiffSteps.add(key);
  if (!state.stepDiffCache.has(key)) {
    const snap = await window.latchApi.getStepDiff(convId, stepId, instId);
    state.stepDiffCache.set(key, snap || { diff: '' });
  }
  renderRightSidebar();
}

function computeRightSidebarKey(p, liveConv, inst) {
  if (state.rightCollapsed) return 'collapsed';
  if (!p) return 'empty';
  if (p.kind === 'conv' && liveConv) {
    const steps = Array.isArray(liveConv.steps) ? liveConv.steps : [];
    const revertedCount = steps.reduce((acc, s) => acc + (s.reverted ? 1 : 0), 0);
    const plan = Array.isArray(liveConv.plan) ? liveConv.plan : [];
    const donePlan = plan.reduce((acc, item) => acc + (item.completed ? 1 : 0), 0);
    const pinned = inst ? getPinnedIdsSet(inst).has(liveConv.id) : false;
    const tok = (liveConv.contextUsage && liveConv.contextUsage.tokens) || 0;
    return [
      'conv', inst ? inst.id : '', liveConv.id, state.rightTab,
      state.rightContextEditing ? 'edit' : 'view',
      liveConv.title || '', liveConv.updatedAt || 0,
      steps.length, revertedCount, plan.length, donePlan,
      tok, pinned ? 1 : 0, (p.markdown || '').length,
      state.expandedDiffSteps.size, state.stepDiffCache.size
    ].join('|');
  }
  return [
    p.kind, p.id || '', p.folder || '', state.rightTab,
    state.rightContextEditing ? 'edit' : 'view',
    (p.markdown || '').length
  ].join('|');
}

function renderInlineContextEditor(body, footer, onCancel) {
  body.classList.add('is-editing');
  const draft = String(state.rightContextDraft || '');
  const estTokens = Math.ceil(draft.length / 4);
  body.innerHTML = `
    <div class="context-editor-wrap">
      <div class="context-editor-bar">
        <span id="ctxEditorStats" class="mono">~${estTokens.toLocaleString()} tokens · ${draft.length.toLocaleString()} chars</span>
        <span>Ctrl+S save · Esc cancel</span>
      </div>
      <textarea id="ctxEditorTextarea" class="context-editor-textarea" spellcheck="false" placeholder="Write or edit living conversation context Markdown..."></textarea>
    </div>
  `;
  const ta = body.querySelector('#ctxEditorTextarea');
  const statsEl = body.querySelector('#ctxEditorStats');
  ta.value = draft;
  ta.oninput = () => {
    state.rightContextDraft = ta.value;
    const toks = Math.ceil(ta.value.length / 4);
    if (statsEl) statsEl.textContent = `~${toks.toLocaleString()} tokens · ${ta.value.length.toLocaleString()} chars`;
  };
  ta.onkeydown = (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's') {
      e.preventDefault();
      saveActiveRightContextEdit();
    } else if (e.key === 'Escape') {
      e.preventDefault();
      onCancel();
    }
  };
  setTimeout(() => ta.focus(), 10);

  footer.classList.remove('hidden');
  footer.innerHTML = `
    <button id="btnRFootCancelCtx" class="btn btn-secondary btn-sm">Cancel</button>
    <button id="btnRFootSaveCtx" class="btn btn-primary btn-sm">Save Context</button>
  `;
  footer.querySelector('#btnRFootCancelCtx').onclick = () => onCancel();
  footer.querySelector('#btnRFootSaveCtx').onclick = () => saveActiveRightContextEdit();
}

function renderRightSidebar({ skipIfUnchanged = false } = {}) {
  if (state.rightCollapsed) {
    state.lastRightSidebarKey = 'collapsed';
    return;
  }
  // Never overwrite the active inline editor during live background IPC refreshes
  if (skipIfUnchanged && state.rightContextEditing) {
    return;
  }
  const p = state.rightPreview;
  const badges = el('rightBadges');
  const titleEl = el('rightTitle');
  const metaEl = el('rightMeta');
  const subTabs = el('rightSubTabs');
  const body = el('rightBody');
  const footer = el('rightFooter');

  // Refresh live conversation reference if previewing a conversation
  let liveConv = p ? p.data : null;
  const inst = getSelectedInstance();
  if (p && p.kind === 'conv' && inst) {
    const found = (inst.conversations || []).find((c) => c.id === p.id);
    if (found) liveConv = found;
  }

  const nextKey = computeRightSidebarKey(p, liveConv, inst);
  if (skipIfUnchanged && nextKey === state.lastRightSidebarKey) {
    return;
  }
  state.lastRightSidebarKey = nextKey;
  body.classList.remove('is-editing');

  if (!p) {
    badges.innerHTML = '';
    titleEl.textContent = 'Preview';
    metaEl.textContent = 'Select a conversation, checkpoint, rule, or skill';
    subTabs.classList.add('hidden');
    footer.classList.add('hidden');
    body.innerHTML = `
      <div class="right-empty">
        <svg class="svg-ic" style="width:28px;height:28px;opacity:0.45;margin-bottom:10px;" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"></path><polyline points="14 2 14 8 20 8"></polyline><line x1="16" y1="13" x2="8" y2="13"></line><line x1="16" y1="17" x2="8" y2="17"></line></svg>
        <div>Select any conversation, checkpoint, project rule, or skill to preview formatted Markdown and file diffs here.</div>
      </div>
    `;
    return;
  }

  if (p.kind === 'conv') {
    const steps = Array.isArray(liveConv.steps) ? liveConv.steps : [];
    const activeSteps = steps.filter((s) => !s.reverted);
    const plan = Array.isArray(liveConv.plan) ? liveConv.plan : [];
    const rid = /^(CONV|CTX)-[0-9A-Za-z]{4,}$/i.test(liveConv.id)
      ? liveConv.id
      : (liveConv.latestShortId || liveConv.id);

    badges.innerHTML = `
      <span class="resume-id-chip">${escapeHtml(rid)}</span>
      <span class="folder-tag">${escapeHtml(folderLabel(liveConv.folder || p.folder))}</span>
      ${inst ? renderConvContextChipHtml(inst, liveConv, true) : ''}
      ${inst && getPinnedIdsSet(inst).has(liveConv.id) ? '<span class="pin-badge">Pinned</span>' : ''}
    `;
    const rCtxReset = badges.querySelector('.btn-conv-ctx-reset');
    if (rCtxReset && inst) {
      rCtxReset.onclick = async (e) => {
        e.stopPropagation();
        await window.latchApi.resetContextMeter(inst.id, liveConv.id);
        showToast(`Reset context counter for "${liveConv.title || liveConv.id}"`, 'info');
      };
    }
    titleEl.textContent = liveConv.title || liveConv.id;
    metaEl.textContent = `${rid !== liveConv.id ? `${liveConv.id} · ` : ''}${formatTime(liveConv.updatedAt || liveConv.createdAt)}`;

    subTabs.classList.remove('hidden');
    el('rsubChangesCount').textContent = `(${steps.length})`;
    el('rsubPlanCount').textContent = `(${plan.length})`;
    subTabs.querySelectorAll('.rsub-btn').forEach((b) => b.classList.toggle('active', b.dataset.rtab === state.rightTab));

    if (state.rightTab === 'changes') {
      if (!steps.length) {
        body.innerHTML = `<div class="empty-inline">No file edits recorded in this conversation yet.</div>`;
      } else {
        const allExpanded = steps.every((s) => state.expandedDiffSteps.has(`${liveConv.id}:${s.id}`));
        body.innerHTML = `
          <div class="inline-between" style="margin-bottom:10px; flex-wrap:wrap;">
            <span class="muted" style="font-size:11.5px;">${activeSteps.length}/${steps.length} active edit(s)</span>
            <div class="inline-row">
              <button id="btnRightExpandAll" class="btn btn-secondary btn-xs">${allExpanded ? 'Collapse All' : 'Expand All'}</button>
              <button id="btnRightRollbackAll" class="btn btn-danger-outline btn-xs" ${activeSteps.length ? '' : 'disabled'}>Rollback All</button>
            </div>
          </div>
          <div id="rightStepsWrap"></div>
        `;
        const wrap = body.querySelector('#rightStepsWrap');
        for (const s of [...steps].reverse()) {
          const key = `${liveConv.id}:${s.id}`;
          const isOpen = state.expandedDiffSteps.has(key);
          const snap = state.stepDiffCache.get(key);
          const item = document.createElement('div');
          item.className = `step-item${s.reverted ? ' reverted' : ''}`;
          item.innerHTML = `
            <div class="step-item-head">
              <div class="step-item-left">
                <span class="muted mono" style="font-size:10.5px;">#${s.index}</span>
                <span class="op-pill op-${escapeHtml(s.op)}">${opLetter(s.op)}</span>
                <code class="step-item-path" title="${escapeHtml(s.path)}">${escapeHtml(s.path)}</code>
              </div>
              <div class="inline-row" style="flex-shrink:0;">
                <span class="diff-add mono" style="font-size:10.5px;">+${s.added || 0}</span>
                <span class="diff-del mono" style="font-size:10.5px;">-${s.removed || 0}</span>
                ${!s.reverted ? `<button class="btn btn-ghost btn-xs btn-revert-step" title="Revert just this edit">Revert</button>` : '<span class="muted" style="font-size:10.5px;">Reverted</span>'}
              </div>
            </div>
            ${isOpen ? `<div class="step-diff-body">${window.LatchRender.renderUnifiedDiff((snap && snap.diff) || s.diff || '')}</div>` : ''}
          `;
          item.querySelector('.step-item-head').onclick = (e) => {
            if (e.target.closest('button')) return;
            toggleStepDiff(liveConv.id, s.id, p.instId);
          };
          const revBtn = item.querySelector('.btn-revert-step');
          if (revBtn) {
            revBtn.onclick = async (e) => {
              e.stopPropagation();
              const res = await window.latchApi.revertSingleStep(p.instId, liveConv.id, s.id);
              showToast(res && res.ok ? `Reverted ${s.path}` : `Revert failed: ${(res && res.error) || 'Unavailable'}`, res && res.ok ? 'success' : 'error');
            };
          }
          wrap.appendChild(item);
        }
        const expAllBtn = body.querySelector('#btnRightExpandAll');
        if (expAllBtn) {
          expAllBtn.onclick = async () => {
            if (allExpanded) {
              for (const s of steps) state.expandedDiffSteps.delete(`${liveConv.id}:${s.id}`);
              renderRightSidebar();
            } else {
              await Promise.all(steps.map(async (s) => {
                const key = `${liveConv.id}:${s.id}`;
                state.expandedDiffSteps.add(key);
                if (!state.stepDiffCache.has(key)) {
                  const snap = await window.latchApi.getStepDiff(liveConv.id, s.id, p.instId);
                  state.stepDiffCache.set(key, snap || { diff: '' });
                }
              }));
              renderRightSidebar();
            }
          };
        }
        const rbAll = body.querySelector('#btnRightRollbackAll');
        if (rbAll) {
          rbAll.onclick = () => openHistoryConfirmModal({
            mode: 'rollback-conv',
            instId: p.instId,
            convId: liveConv.id,
            toStepIndex: 0,
            title: 'Rollback Entire Conversation?',
            msg: `Undo all ${activeSteps.length} active file edit(s) made in "${liveConv.title}" in reverse order?`
          });
        }
      }
    } else if (state.rightTab === 'plan') {
      if (!plan.length) {
        body.innerHTML = `<div class="empty-inline">No active plan milestones recorded for this conversation yet.</div>`;
      } else {
        const mdPlan = plan.map((m) => `- [${m.completed ? 'x' : ' '}] ${m.id}. ${m.task}`).join('\n');
        body.innerHTML = `<div class="md-doc">${window.LatchRender.renderMarkdown(`## Active Plan Checklist\n\n${mdPlan}`)}</div>`;
      }
    } else if (state.rightContextEditing) {
      renderInlineContextEditor(body, footer, () => {
        state.rightContextEditing = false;
        state.rightContextDraft = '';
        renderRightSidebar();
      });
      return;
    } else {
      body.innerHTML = `<div class="md-doc">${window.LatchRender.renderMarkdown(p.markdown)}</div>`;
      // Make file paths in Markdown clickable to jump straight to their diff in File Changes & Diffs
      if (steps.length) {
        const stepByPath = new Map();
        for (const s of steps) stepByPath.set(String(s.path || '').toLowerCase(), s);
        body.querySelectorAll('.md-doc code').forEach((codeEl) => {
          const txt = codeEl.textContent.trim();
          const matchedStep = stepByPath.get(txt.toLowerCase());
          if (matchedStep) {
            codeEl.style.cursor = 'pointer';
            codeEl.style.borderColor = 'var(--accent-border)';
            codeEl.title = `Click to inspect diff for ${matchedStep.path}`;
            codeEl.onclick = async () => {
              state.rightTab = 'changes';
              const key = `${liveConv.id}:${matchedStep.id}`;
              state.expandedDiffSteps.add(key);
              if (!state.stepDiffCache.has(key)) {
                const snap = await window.latchApi.getStepDiff(liveConv.id, matchedStep.id, p.instId);
                state.stepDiffCache.set(key, snap || { diff: '' });
              }
              renderRightSidebar();
            };
          }
        });
      }
    }

    footer.classList.remove('hidden');
    footer.innerHTML = `
      <div class="inline-row" style="gap:6px;">
        <button id="btnRFootEditCtx" class="btn btn-secondary btn-sm">Edit Context</button>
        <button id="btnRFootId" class="btn btn-secondary btn-sm">Copy ID</button>
      </div>
      <button id="btnRFootPrompt" class="btn btn-primary btn-sm">Copy Resume Prompt</button>
    `;
    footer.querySelector('#btnRFootEditCtx').onclick = () => {
      state.rightTab = 'md';
      state.rightContextEditing = true;
      state.rightContextDraft = p.hasSavedFile
        ? (p.markdown || '')
        : buildEditableContextTemplate(liveConv, p.folder);
      renderRightSidebar();
    };
    footer.querySelector('#btnRFootId').onclick = async () => { await window.latchApi.copyText(rid); showToast(`Copied ${rid}`); };
    footer.querySelector('#btnRFootPrompt').onclick = async () => {
      await window.latchApi.copyText(buildResumePrompt(rid, liveConv.title));
      showToast('Copied resume prompt');
    };
    return;
  }

  subTabs.classList.add('hidden');

  if (p.kind === 'checkpoint') {
    const cp = p.data;
    const rid = cp.shortId || cp.id;
    badges.innerHTML = `<span class="resume-id-chip">${escapeHtml(rid)}</span><span class="folder-tag">${escapeHtml(folderLabel(cp.folder))}</span>`;
    titleEl.textContent = cp.title || 'Saved Context Checkpoint';
    metaEl.textContent = `${cp.id} · ${formatTime(cp.createdAt)}`;
    if (state.rightContextEditing) {
      renderInlineContextEditor(body, footer, () => {
        state.rightContextEditing = false;
        state.rightContextDraft = '';
        renderRightSidebar();
      });
      return;
    }
    body.innerHTML = `<div class="md-doc">${window.LatchRender.renderMarkdown(p.markdown)}</div>`;
    footer.classList.remove('hidden');
    footer.innerHTML = `
      <div class="inline-row" style="gap:6px;">
        <button id="btnRFootEditCtx" class="btn btn-secondary btn-sm">Edit Context</button>
        <button id="btnRFootId" class="btn btn-secondary btn-sm">Copy ID</button>
      </div>
      <button id="btnRFootPrompt" class="btn btn-primary btn-sm">Copy Resume Prompt</button>
    `;
    footer.querySelector('#btnRFootEditCtx').onclick = () => {
      state.rightContextEditing = true;
      state.rightContextDraft = p.markdown || '';
      renderRightSidebar();
    };
    footer.querySelector('#btnRFootId').onclick = async () => { await window.latchApi.copyText(rid); showToast(`Copied ${rid}`); };
    footer.querySelector('#btnRFootPrompt').onclick = async () => { await window.latchApi.copyText(buildResumePrompt(rid, cp.title)); showToast('Copied resume prompt'); };
    return;
  }

  body.innerHTML = `<div class="md-doc">${window.LatchRender.renderMarkdown(p.markdown)}</div>`;

  if (p.kind === 'inst-instruction') {
    const item = p.data;
    const scope = !item.targetFolder || item.targetFolder === 'all' ? 'All Folders' : folderLabel(item.targetFolder);
    badges.innerHTML = `<span class="scope-tag project">Instance Instruction</span><span class="folder-tag">${escapeHtml(scope)}</span>`;
    titleEl.textContent = item.title || 'Custom Instruction';
    metaEl.textContent = item.enabled === false ? 'Disabled' : 'Active in MCP instructions';
    footer.classList.remove('hidden');
    footer.innerHTML = `
      <button id="btnRFootEditInstr" class="btn btn-primary btn-sm">Edit Instruction</button>
    `;
    footer.querySelector('#btnRFootEditInstr').onclick = () => {
      const i = getSelectedInstance();
      if (i) openInstInstructionModal(i, item);
    };
  } else if (p.kind === 'rule') {
    const r = p.data;
    badges.innerHTML = `<span class="scope-tag project">Project Rule</span>`;
    titleEl.textContent = r.name;
    metaEl.textContent = r.filePath;
    footer.classList.remove('hidden');
    footer.innerHTML = `
      <button id="btnRFootOpenVsc" class="btn btn-secondary btn-sm">Open in VS Code</button>
      <button id="btnRFootEditRule" class="btn btn-primary btn-sm">Edit Rule</button>
    `;
    footer.querySelector('#btnRFootOpenVsc').onclick = () => window.latchApi.openVscode(r.filePath);
    footer.querySelector('#btnRFootEditRule').onclick = () => openRuleEditorModal(r.name, r.content, r.projectFolder || '');
  } else if (p.kind === 'skill') {
    const sk = p.data;
    badges.innerHTML = `<span class="scope-tag ${sk.scope === 'project' ? 'project' : ''}">${escapeHtml(sk.scope)} skill</span>`;
    titleEl.textContent = sk.name;
    metaEl.textContent = sk.filePath;
    footer.classList.remove('hidden');
    footer.innerHTML = `
      <button id="btnRFootOpenVsc" class="btn btn-secondary btn-sm">Open in VS Code</button>
      <button id="btnRFootUseSkill" class="btn btn-primary btn-sm">Copy Skill Prompt</button>
    `;
    footer.querySelector('#btnRFootOpenVsc').onclick = () => window.latchApi.openVscode(sk.filePath);
    footer.querySelector('#btnRFootUseSkill').onclick = async () => {
      await window.latchApi.copyText(`@${state.settings.brandTitle || 'Latch'} read_skill name="${sk.name}"`);
      showToast(`Copied prompt for skill "${sk.name}"`);
    };
  } else if (p.kind === 'archive') {
    const { item, cp } = p.data;
    const rid = item.latestShortId || item.conversationId;
    badges.innerHTML = `<span class="resume-id-chip">${escapeHtml(rid)}</span><span class="folder-tag">Archived</span>`;
    titleEl.textContent = item.title;
    metaEl.textContent = `From ${item.sourceInstanceName || 'Deleted Instance'} · ${formatTime(item.archivedAt)}`;
    footer.classList.add('hidden');
    void cp;
  }
}

// ==========================================
// TAB 2: PROJECT RULES & PC/PROJECT SKILLS
// ==========================================
function getFilteredInstanceInstructions(inst) {
  const all = inst && Array.isArray(inst.customInstructions) ? inst.customInstructions : [];
  if (state.folderFilter === 'all') return all;
  const target = String(state.folderFilter || '').toLowerCase();
  return all.filter((item) => {
    const tf = String(item.targetFolder || 'all').trim().toLowerCase();
    return !tf || tf === 'all' || tf === target;
  });
}

function openInstInstructionModal(inst, item = null, preferredFolderOverride = null) {
  state.instInstrEditId = item ? item.id : null;
  el('instInstrModalTitle').textContent = item ? 'Edit Instance Instruction' : 'Add Instance Instruction';
  el('instInstrTitle').value = item ? (item.title || '') : '';
  el('instInstrContent').value = item ? (item.content || '') : '';
  el('instInstrEnabled').checked = item ? item.enabled !== false : true;
  const folders = getSortedFoldersForInstance(inst).ordered;
  const currentTarget = item
    ? (item.targetFolder || 'all')
    : (preferredFolderOverride || (state.folderFilter && state.folderFilter !== 'all' ? state.folderFilter : 'all'));
  el('instInstrFolder').innerHTML =
    `<option value="all" ${currentTarget === 'all' ? 'selected' : ''}>All Folders in this Instance</option>` +
    folders.map((f) => `<option value="${escapeHtml(f)}" ${currentTarget.toLowerCase() === f.toLowerCase() ? 'selected' : ''}>${escapeHtml(folderLabel(f))} — ${escapeHtml(f)}</option>`).join('');
  el('instInstrFolder').value = currentTarget;
  el('instInstructionModal').classList.remove('hidden');
  setTimeout(() => el('instInstrTitle').focus(), 20);
}

function renderIntelTab() {
  const inst = getSelectedInstance();
  const customInstrs = getFilteredInstanceInstructions(inst);
  const totalInstrs = inst && Array.isArray(inst.customInstructions) ? inst.customInstructions.length : 0;
  const rules = state.intelCache.rules || [];
  const skills = state.intelCache.skills || [];
  const disabledRules = new Set((state.settings.disabledRules || []).map((s) => String(s || '').toLowerCase()));
  const disabledSkills = new Set((state.settings.disabledSkills || []).map((s) => String(s || '').toLowerCase()));
  el('tabBadgeIntel').textContent = String(customInstrs.length + rules.length + skills.length);

  const instrList = el('instInstructionsList');
  if (instrList) {
    instrList.innerHTML = '';
    if (!customInstrs.length) {
      instrList.innerHTML = totalInstrs > 0 && state.folderFilter !== 'all'
        ? `<div class="empty-inline">No system instructions scoped to <strong>${escapeHtml(folderLabel(state.folderFilter))}</strong> (or All Folders). Click <strong>+ Add Instruction</strong> to add one for this folder.</div>`
        : `<div class="empty-inline">No instance system instructions yet. Click <strong>+ Add Instruction</strong> to target all folders or specific folders in this instance.</div>`;
    } else {
      for (const item of customInstrs) {
        const isAll = !item.targetFolder || item.targetFolder === 'all';
        const scopeLabel = isAll ? 'All Folders' : folderLabel(item.targetFolder);
        const matchesActive = state.folderFilter === 'all'
          ? true
          : (isAll || String(state.folderFilter || '').toLowerCase() === String(item.targetFolder).toLowerCase());
        const isChecked = state.selectedInstructions.has(item.id);
        const card = document.createElement('article');
        card.className = `intel-card${state.rightPreview && state.rightPreview.kind === 'inst-instruction' && state.rightPreview.id === item.id ? ' selected-preview' : ''}`;
        card.style.opacity = item.enabled === false ? '0.62' : '1';
        card.innerHTML = `
          <div class="card-select-wrap">
            ${state.intelSelectMode ? `<input type="checkbox" class="card-chk chk-instr" ${isChecked ? 'checked' : ''} />` : ''}
            <div class="card-row-top">
              <div class="card-main-col">
                <div class="card-title-line">
                  <span class="scope-tag ${matchesActive && item.enabled !== false ? 'project' : ''}">${escapeHtml(scopeLabel)}</span>
                  <strong>${escapeHtml(item.title || 'Custom Instruction')}</strong>
                  ${item.enabled === false ? '<span class="badge">Disabled</span>' : ''}
                </div>
                <p class="card-summary">${escapeHtml(item.content || '')}</p>
              </div>
              <div class="card-actions">
                <button class="btn-calm btn-instr-tog">${item.enabled === false ? 'Enable' : 'Disable'}</button>
                <button class="btn-calm btn-instr-edit">Edit</button>
                <button class="btn-icon-trash btn-instr-del" title="Delete instruction">
                  <svg class="svg-ic-xs" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="3 6 5 6 21 6"></polyline><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"></path></svg>
                </button>
              </div>
            </div>
          </div>
        `;
        card.onclick = (e) => {
          if (e.target.closest('button') || e.target.closest('input')) return;
          if (state.intelSelectMode) {
            if (state.selectedInstructions.has(item.id)) state.selectedInstructions.delete(item.id);
            else state.selectedInstructions.add(item.id);
            renderIntelTab();
            return;
          }
          openInstInstructionPreview(inst, item);
        };
        const chkInstr = card.querySelector('.chk-instr');
        if (chkInstr) {
          chkInstr.onchange = (e) => {
            if (e.target.checked) state.selectedInstructions.add(item.id);
            else state.selectedInstructions.delete(item.id);
            syncIntelBulkBar();
          };
        }
        card.querySelector('.btn-instr-tog').onclick = async (e) => {
          e.stopPropagation();
          await window.latchApi.toggleInstanceInstruction(inst.id, item.id, item.enabled === false);
          showToast(item.enabled === false ? 'Instruction enabled' : 'Instruction disabled', 'info');
        };
        card.querySelector('.btn-instr-edit').onclick = (e) => { e.stopPropagation(); openInstInstructionModal(inst, item); };
        card.querySelector('.btn-instr-del').onclick = async (e) => {
          e.stopPropagation();
          await window.latchApi.deleteInstanceInstruction(inst.id, item.id);
          if (state.rightPreview && state.rightPreview.id === item.id) state.rightPreview = null;
          renderRightSidebar();
          showToast('Deleted instruction', 'info');
        };
        instrList.appendChild(card);
      }
    }
  }

  const rulesList = el('rulesList');
  rulesList.innerHTML = '';
  if (!rules.length) {
    rulesList.innerHTML = `<div class="empty-inline">No <code>AGENTS.md</code> or <code>.latchrules</code> found in this workspace yet. Click <strong>Create / Edit AGENTS.md</strong> to auto-inject project rules into every chat.</div>`;
  } else {
    for (const r of rules) {
      const ruleKey = String(r.filePath || '').toLowerCase();
      const isDisabled = disabledRules.has(ruleKey);
      const isChecked = state.selectedRules.has(ruleKey);
      const showRuleFolderTag = state.folderFilter === 'all' && r.projectFolder;
      const card = document.createElement('article');
      card.className = `intel-card${state.rightPreview && state.rightPreview.kind === 'rule' && state.rightPreview.id === r.filePath ? ' selected-preview' : ''}`;
      card.style.opacity = isDisabled ? '0.62' : '1';
      card.innerHTML = `
        <div class="card-select-wrap">
          ${state.intelSelectMode ? `<input type="checkbox" class="card-chk chk-rule" ${isChecked ? 'checked' : ''} />` : ''}
          <div class="card-row-top">
            <div class="card-main-col">
              <div class="card-title-line">
                <span class="scope-tag ${isDisabled ? '' : 'project'}">${isDisabled ? 'Disabled' : 'Auto-Loaded'}</span>
                ${showRuleFolderTag ? `<span class="folder-tag" title="${escapeHtml(r.projectFolder)}">${escapeHtml(folderLabel(r.projectFolder))}</span>` : ''}
                <strong>${escapeHtml(r.name)}</strong>
                <span class="muted" style="font-size:11px;">${Math.round((r.size || 0) / 1024 * 10) / 10} KB</span>
              </div>
              <div class="card-meta"><code>${escapeHtml(r.filePath)}</code></div>
            </div>
            <div class="card-actions">
              <button class="btn-calm btn-rule-tog">${isDisabled ? 'Enable' : 'Disable'}</button>
              <button class="btn-calm btn-rule-preview">Preview MD</button>
              <button class="btn-calm btn-rule-edit">Edit</button>
            </div>
          </div>
        </div>
      `;
      card.onclick = (e) => {
        if (e.target.closest('button') || e.target.closest('input')) return;
        if (state.intelSelectMode) {
          if (state.selectedRules.has(ruleKey)) state.selectedRules.delete(ruleKey);
          else state.selectedRules.add(ruleKey);
          renderIntelTab();
          return;
        }
        openRulePreview(r);
      };
      const chkRule = card.querySelector('.chk-rule');
      if (chkRule) {
        chkRule.onchange = (e) => {
          if (e.target.checked) state.selectedRules.add(ruleKey);
          else state.selectedRules.delete(ruleKey);
          syncIntelBulkBar();
        };
      }
      card.querySelector('.btn-rule-tog').onclick = async (e) => {
        e.stopPropagation();
        const res = await window.latchApi.bulkSetIntelEnabled(inst ? inst.id : null, { rulePaths: [ruleKey], enabled: isDisabled });
        if (res && res.settings) state.settings = { ...state.settings, ...res.settings };
        renderIntelTab();
        showToast(isDisabled ? `Enabled ${r.name}` : `Disabled ${r.name}`, 'info');
      };
      card.querySelector('.btn-rule-preview').onclick = (e) => { e.stopPropagation(); openRulePreview(r); };
      card.querySelector('.btn-rule-edit').onclick = (e) => { e.stopPropagation(); openRuleEditorModal(r.name, r.content, r.projectFolder || ''); };
      rulesList.appendChild(card);
    }
  }

  const skillsList = el('skillsList');
  skillsList.innerHTML = '';
  if (!skills.length) {
    skillsList.innerHTML = `<div class="empty-inline">No skills found yet. Drop <code>SKILL.md</code> folders into <code>~/.latch/skills</code>, <code>~/.gemini/skills</code>, <code>~/.agents/skills</code>, or <code>&lt;project&gt;/skills</code> and click Refresh.</div>`;
  } else {
    const sortedSkills = [...skills].sort((a, b) => {
      const aDis = disabledSkills.has(String(a.id || '').toLowerCase()) ? 1 : 0;
      const bDis = disabledSkills.has(String(b.id || '').toLowerCase()) ? 1 : 0;
      if (aDis !== bDis) return aDis - bDis;
      if (a.scope !== b.scope) return a.scope === 'project' ? -1 : 1;
      return String(a.name || '').localeCompare(String(b.name || ''));
    });
    for (const sk of sortedSkills) {
      const skKey = String(sk.id || '').toLowerCase();
      const isDisabled = disabledSkills.has(skKey);
      const isChecked = state.selectedSkills.has(skKey);
      const showFolderTag = state.folderFilter === 'all' && sk.scope === 'project' && sk.projectFolder;
      const card = document.createElement('article');
      card.className = `intel-card${state.rightPreview && state.rightPreview.kind === 'skill' && state.rightPreview.id === sk.id ? ' selected-preview' : ''}`;
      card.style.opacity = isDisabled ? '0.62' : '1';
      card.innerHTML = `
        <div class="card-select-wrap">
          ${state.intelSelectMode ? `<input type="checkbox" class="card-chk chk-skill" ${isChecked ? 'checked' : ''} />` : ''}
          <div class="card-row-top">
            <div class="card-main-col">
              <div class="card-title-line">
                <span class="scope-tag ${sk.scope === 'project' && !isDisabled ? 'project' : ''}">${escapeHtml(sk.scope)}</span>
                ${showFolderTag ? `<span class="folder-tag" title="${escapeHtml(sk.projectFolder)}">${escapeHtml(folderLabel(sk.projectFolder))}</span>` : ''}
                <strong>${escapeHtml(sk.name)}</strong>
                ${isDisabled ? '<span class="badge">Disabled</span>' : ''}
              </div>
              <p class="card-summary">${escapeHtml(sk.description)}</p>
            </div>
            <div class="card-actions">
              <button class="btn-calm btn-sk-tog">${isDisabled ? 'Enable' : 'Disable'}</button>
              <button class="btn-calm btn-sk-preview">Preview MD</button>
              <button class="btn-calm btn-sk-copy">Copy Prompt</button>
            </div>
          </div>
        </div>
      `;
      const skillLookupDir = sk.projectFolder || (inst ? getIntelTargetForCurrentFilter(inst) : state.intelCache.folder);
      card.onclick = (e) => {
        if (e.target.closest('button') || e.target.closest('input')) return;
        if (state.intelSelectMode) {
          if (state.selectedSkills.has(skKey)) state.selectedSkills.delete(skKey);
          else state.selectedSkills.add(skKey);
          renderIntelTab();
          return;
        }
        openSkillPreview(skillLookupDir, sk);
      };
      const chkSk = card.querySelector('.chk-skill');
      if (chkSk) {
        chkSk.onchange = (e) => {
          if (e.target.checked) state.selectedSkills.add(skKey);
          else state.selectedSkills.delete(skKey);
          syncIntelBulkBar();
        };
      }
      card.querySelector('.btn-sk-tog').onclick = async (e) => {
        e.stopPropagation();
        const res = await window.latchApi.bulkSetIntelEnabled(inst ? inst.id : null, { skillIds: [skKey], enabled: isDisabled });
        if (res && res.settings) state.settings = { ...state.settings, ...res.settings };
        renderIntelTab();
        showToast(isDisabled ? `Enabled skill "${sk.name}"` : `Disabled skill "${sk.name}"`, 'info');
      };
      card.querySelector('.btn-sk-preview').onclick = (e) => { e.stopPropagation(); openSkillPreview(skillLookupDir, sk); };
      card.querySelector('.btn-sk-copy').onclick = async (e) => {
        e.stopPropagation();
        await window.latchApi.copyText(`@${state.settings.brandTitle || 'Latch'} read_skill name="${sk.name}"`);
        showToast(`Copied skill prompt for "${sk.name}"`);
      };
      skillsList.appendChild(card);
    }
  }
  syncIntelBulkBar();
}

function openRuleEditorModal(fileName = 'AGENTS.md', content = '', targetFolder = '') {
  const inst = getSelectedInstance();
  const folders = inst ? getSortedFoldersForInstance(inst).ordered : [];
  const viewedFolder = inst ? getViewedFolderPath(inst) : '';
  const preferredFolder = folders.find((f) => f.toLowerCase() === String(targetFolder || viewedFolder || '').toLowerCase())
    || targetFolder
    || viewedFolder
    || '';
  const folderSel = el('ruleFolderSelect');
  if (folderSel) {
    folderSel.innerHTML = folders.map((f) =>
      `<option value="${escapeHtml(f)}" ${f.toLowerCase() === preferredFolder.toLowerCase() ? 'selected' : ''}>${escapeHtml(folderLabel(f))} — ${escapeHtml(f)}</option>`
    ).join('');
    if (preferredFolder) folderSel.value = preferredFolder;
  }
  el('ruleFileSelect').value = ['AGENTS.md', '.latchrules', 'CLAUDE.md', '.cursorrules'].includes(fileName) ? fileName : 'AGENTS.md';
  el('ruleContentInput').value = content || '';
  el('ruleEditorModal').classList.remove('hidden');
}

// ==========================================
// TAB 3: COMMANDS & TAB 4: LOGS
// ==========================================
function getEffectiveCommandOutput(instId, cmd) {
  if (!cmd) return '';
  const key = `${instId}::${cmd.id}`;
  if (state.cmdFullOutputCache.has(key)) {
    return state.cmdFullOutputCache.get(key) || '';
  }
  return typeof cmd.output === 'string' ? cmd.output : '';
}

async function ensureFullCommandOutput(instId, cmd) {
  if (!cmd) return '';
  const key = `${instId}::${cmd.id}`;
  if (!cmd.outputTruncated && !state.cmdFullOutputCache.has(key)) {
    return typeof cmd.output === 'string' ? cmd.output : '';
  }
  if (typeof window.latchApi.getCommandOutput === 'function') {
    try {
      const full = await window.latchApi.getCommandOutput(instId, cmd.id);
      if (full && typeof full.output === 'string') {
        state.cmdFullOutputCache.set(key, full.output);
        cmd.output = full.output;
        cmd.outputTruncated = false;
        return full.output;
      }
    } catch (e) {}
  }
  return getEffectiveCommandOutput(instId, cmd);
}

function formatCommandLogText(cmd, instId = '') {
  const header = `Command: ${cmd.command}\nStatus: ${cmd.status}${cmd.code !== null ? ` (exit ${cmd.code})` : ''}\nStarted: ${formatTime(cmd.startTime)}${cmd.endTime ? ` · Ended: ${formatTime(cmd.endTime)}` : ''}`;
  const out = instId ? getEffectiveCommandOutput(instId, cmd) : (cmd.output || '');
  const body = out && out.trim() ? out : '(No output captured yet)';
  return `${header}\n\n${body}`;
}

function updateCmdLogModalIfOpen(inst) {
  if (!state.activeCmdLog || state.activeCmdLog.instId !== inst.id) return;
  const cmd = inst.commands.find((c) => c.id === state.activeCmdLog.cmdId);
  if (!cmd) {
    state.activeCmdLog = null;
    el('cmdLogModal').classList.add('hidden');
    return;
  }
  el('cmdLogTitle').textContent = `Command: ${cmd.command}`;
  el('cmdLogMeta').textContent = `Status: ${cmd.status}${cmd.code !== null ? ` (exit ${cmd.code})` : ''} · Started: ${formatTime(cmd.startTime)}`;
  const pre = el('cmdLogContent');
  const wasAtBottom = pre.scrollHeight - pre.scrollTop - pre.clientHeight < 24;
  const out = getEffectiveCommandOutput(inst.id, cmd);
  pre.textContent = out && out.length ? out : '(No output captured yet)';
  if (wasAtBottom) pre.scrollTop = pre.scrollHeight;
  el('btnCmdLogStop').classList.toggle('hidden', cmd.status !== 'running');
}

function normalizePathKey(p) {
  return String(p || '').trim().replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase();
}

function resolveCommandOwnerFolder(inst, cmd) {
  const folders = inst && Array.isArray(inst.folders) && inst.folders.length
    ? inst.folders
    : (inst && inst.projectDir ? [inst.projectDir] : []);
  const normCwd = normalizePathKey(cmd && cmd.cwd);
  if (!normCwd) return (inst && inst.projectDir) || folders[0] || '';
  let best = '';
  let bestLen = -1;
  for (const f of folders) {
    const nf = normalizePathKey(f);
    if (!nf) continue;
    if ((normCwd === nf || normCwd.startsWith(`${nf}/`)) && nf.length > bestLen) {
      best = f;
      bestLen = nf.length;
    }
  }
  return best || (inst && inst.projectDir) || folders[0] || '';
}

function commandMatchesFolderFilter(inst, cmd, folderFilter = state.folderFilter) {
  if (!folderFilter || String(folderFilter).toLowerCase() === 'all') return true;
  const target = normalizePathKey(folderFilter);
  if (!target) return true;
  const owner = resolveCommandOwnerFolder(inst, cmd);
  if (normalizePathKey(owner) === target) return true;
  const normCwd = normalizePathKey(cmd && cmd.cwd);
  return Boolean(normCwd && (normCwd === target || normCwd.startsWith(`${target}/`)));
}

function getFilteredCommands(inst) {
  const all = inst && Array.isArray(inst.commands) ? inst.commands : [];
  return all.filter((c) => commandMatchesFolderFilter(inst, c, state.folderFilter));
}

function renderCommandsTab(inst) {
  const list = el('commandsList');
  const allCmds = Array.isArray(inst.commands) ? inst.commands : [];
  const cmds = getFilteredCommands(inst);
  const runningCount = cmds.filter((c) => c.status === 'running').length;
  const exitedCount = cmds.length - runningCount;
  const totalExitedCount = allCmds.filter((c) => c.status !== 'running').length;
  const isFolderFiltered = state.folderFilter !== 'all';
  const folders = Array.isArray(inst.folders) && inst.folders.length ? inst.folders : [inst.projectDir].filter(Boolean);
  const showFolderTag = state.folderFilter === 'all' && folders.length > 1;

  const metaEl = el('commandsSummaryMeta');
  if (metaEl) {
    const scopeSuffix = isFolderFiltered ? ` · ${folderLabel(state.folderFilter)}` : '';
    metaEl.textContent = cmds.length
      ? `${runningCount} running · ${exitedCount} exited${scopeSuffix}`
      : (isFolderFiltered && allCmds.length ? `0 in ${folderLabel(state.folderFilter)}` : '');
  }
  const clearBtn = el('btnClearExitedCommands');
  if (clearBtn) {
    clearBtn.disabled = exitedCount === 0;
    clearBtn.textContent = isFolderFiltered
      ? (exitedCount > 0 ? `Clear Folder Exited (${exitedCount})` : 'Clear Folder Exited')
      : (exitedCount > 0 ? `Clear Exited (${exitedCount})` : 'Clear Exited');
    clearBtn.title = isFolderFiltered
      ? `Clear exited commands in ${folderLabel(state.folderFilter)}`
      : `Clear exited commands across all folders in ${inst.name}`;
  }
  const clearAllBtn = el('btnClearAllExitedCommands');
  if (clearAllBtn) {
    clearAllBtn.classList.toggle('hidden', !isFolderFiltered);
    clearAllBtn.disabled = totalExitedCount === 0;
    clearAllBtn.textContent = totalExitedCount > 0 ? `Clear All Exited (${totalExitedCount})` : 'Clear All Exited';
    clearAllBtn.title = `Clear exited commands across all folders in ${inst.name}`;
  }

  list.innerHTML = '';
  if (!cmds.length) {
    if (allCmds.length > 0 && state.folderFilter !== 'all') {
      list.innerHTML = `
        <div class="empty-inline">
          <div style="font-size:13.5px; font-weight:600; color:var(--text); margin-bottom:4px;">No shell commands in ${escapeHtml(folderLabel(state.folderFilter))}</div>
          <div>${allCmds.length} command${allCmds.length === 1 ? '' : 's'} recorded in other folders. Select <strong>All Folders</strong> in the sidebar to view all.</div>
        </div>
      `;
    } else {
      list.innerHTML = `
        <div class="empty-inline">
          <div style="font-size:13.5px; font-weight:600; color:var(--text); margin-bottom:4px;">No shell commands executed yet</div>
          <div style="margin-bottom:12px;">Live shell output, exit codes, and stop controls appear here when your AI client runs commands.</div>
          <span class="summary-badge approval mode-${inst.approvalMode}" style="cursor:default;">Approval Mode: ${escapeHtml(approvalLabel(inst.approvalMode))}</span>
        </div>
      `;
    }
    updateCmdLogModalIfOpen(inst);
    return;
  }
  const sorted = [...cmds].sort((a, b) => ((b.status === 'running') - (a.status === 'running')) || ((b.startTime || 0) - (a.startTime || 0)));
  for (const cmd of sorted) {
    const isRunning = cmd.status === 'running';
    const ownerFolder = resolveCommandOwnerFolder(inst, cmd);
    const folderTagHtml = showFolderTag && ownerFolder
      ? `<span class="folder-tag" title="${escapeHtml(cmd.cwd || ownerFolder)}">${escapeHtml(folderLabel(ownerFolder))}</span>`
      : '';
    const row = document.createElement('div');
    row.className = `list-row${isRunning ? ' list-row-running' : ''}`;
    row.innerHTML = `
      <div class="row-left">
        <div class="row-title">${isRunning ? '<span class="cmd-running-pill">RUNNING</span>' : ''}${folderTagHtml}<code>${escapeHtml(cmd.command)}</code></div>
        <div class="row-sub">Status: ${escapeHtml(cmd.status)} ${cmd.code !== null ? `(exit ${cmd.code})` : ''} &middot; ${formatTime(cmd.startTime)}</div>
      </div>
      <div class="inline-row">
        <button class="btn-calm btn-cmd-view">View Log</button>
        <button class="btn-calm btn-cmd-copy">Copy</button>
        ${isRunning ? '<button class="btn btn-danger btn-xs btn-cmd-stop">Stop</button>' : ''}
      </div>
    `;
    row.querySelector('.btn-cmd-view').onclick = async () => {
      state.activeCmdLog = { instId: inst.id, cmdId: cmd.id };
      updateCmdLogModalIfOpen(inst);
      el('cmdLogModal').classList.remove('hidden');
      if (cmd.outputTruncated || !state.cmdFullOutputCache.has(`${inst.id}::${cmd.id}`)) {
        await ensureFullCommandOutput(inst.id, cmd);
        updateCmdLogModalIfOpen(inst);
      }
    };
    row.querySelector('.btn-cmd-copy').onclick = async () => {
      await ensureFullCommandOutput(inst.id, cmd);
      await window.latchApi.copyText(formatCommandLogText(cmd, inst.id));
      showToast('Copied command log');
    };
    if (isRunning) {
      row.querySelector('.btn-cmd-stop').onclick = async () => { await window.latchApi.stopCommand(inst.id, cmd.id); showToast('Stop signal sent', 'info'); };
    }
    list.appendChild(row);
  }
  updateCmdLogModalIfOpen(inst);
}

function logMatchesFilter(entry) {
  if (state.logFilter === 'all') return true;
  if (state.logFilter === 'error') return entry.level === 'error' || entry.level === 'warn';
  return entry.source === state.logFilter;
}

function buildLogLineElement(entry) {
  const row = document.createElement('div');
  row.className = 'log-line';
  row.innerHTML = `
    <span class="log-ts">${formatTime(entry.ts)}</span>
    <span class="log-src ${escapeHtml(entry.source)}">[${escapeHtml(entry.source.toUpperCase())}]</span>
    <span class="log-msg ${escapeHtml(entry.level)}">${escapeHtml(entry.message)}</span>
  `;
  return row;
}

function appendLogEntryToDom(entry) {
  if (!logMatchesFilter(entry)) return;
  const box = el('logsContainer');
  if (!box) return;
  const emptyNotice = box.querySelector(':scope > .muted');
  if (emptyNotice) emptyNotice.remove();
  box.appendChild(buildLogLineElement(entry));
  while (box.childElementCount > 500) {
    box.firstElementChild.remove();
  }
  if (el('chkAutoScroll')?.checked) box.scrollTop = box.scrollHeight;
}

function renderLogsTab(inst) {
  const box = el('logsContainer');
  const filtered = inst.logs.filter(logMatchesFilter);
  if (!filtered.length) {
    box.innerHTML = `<div class="muted">No logs matching filter.</div>`;
    return;
  }
  box.innerHTML = filtered.map((entry) => `
    <div class="log-line">
      <span class="log-ts">${formatTime(entry.ts)}</span>
      <span class="log-src ${escapeHtml(entry.source)}">[${escapeHtml(entry.source.toUpperCase())}]</span>
      <span class="log-msg ${escapeHtml(entry.level)}">${escapeHtml(entry.message)}</span>
    </div>
  `).join('');
  if (el('chkAutoScroll').checked) box.scrollTop = box.scrollHeight;
}

// ==========================================
// ARCHIVE VIEW (WITH MULTI-SELECT)
// ==========================================
function getFilteredArchived() {
  const q = state.archiveSearch.trim().toLowerCase();
  return state.archived.filter((a) => {
    if (!q) return true;
    return [a.title, a.conversationId, a.latestShortId, a.sourceInstanceName, a.folder].some((v) => String(v || '').toLowerCase().includes(q));
  });
}

function renderArchiveView() {
  el('archiveViewCount').textContent = `${state.archived.length} archived`;
  const list = el('archiveList');
  list.innerHTML = '';
  const items = getFilteredArchived();

  if (!items.length) {
    list.innerHTML = `<div class="empty-inline">No archived conversations yet. Deleting an instance or archiving a chat preserves its context &amp; rollback snapshots here automatically.</div>`;
    syncArchiveBulkBar();
    return;
  }

  for (const item of items) {
    const rid = item.latestShortId || item.latestCheckpointId || item.conversationId;
    const targetOptions = state.instances.map((i) => `<option value="${escapeHtml(i.id)}">${escapeHtml(i.name)} (:${i.port})</option>`).join('');
    const latestCp = Array.isArray(item.checkpoints) && item.checkpoints.length ? item.checkpoints[0] : null;
    const isChecked = state.selectedArchived.has(item.archiveId);

    const card = document.createElement('article');
    card.className = 'archive-card';
    card.innerHTML = `
      <div class="card-select-wrap">
        ${state.archiveSelectMode ? `<input type="checkbox" class="card-chk chk-arch" ${isChecked ? 'checked' : ''} />` : ''}
        <div style="flex:1; min-width:0;">
          <div class="card-row-top">
            <div class="card-main-col">
              <div class="card-title-line">
                ${rid ? `<span class="resume-id-chip">${escapeHtml(rid)}</span>` : ''}
                <strong>${escapeHtml(item.title || item.conversationId)}</strong>
                <span class="folder-tag" title="${escapeHtml(item.folder || '')}">${escapeHtml(folderLabel(item.folder))}</span>
              </div>
              <div class="card-meta">
                <span>From: <strong>${escapeHtml(item.sourceInstanceName || 'Deleted Instance')}</strong></span>
                <span>&middot;</span>
                <span>${item.checkpointCount || 0} checkpoint${item.checkpointCount === 1 ? '' : 's'}</span>
                <span>&middot;</span>
                <span>Archived ${formatTime(item.archivedAt)}</span>
              </div>
              ${latestCp && latestCp.summaryPreview ? `<p class="card-summary">${escapeHtml(latestCp.summaryPreview)}</p>` : ''}
            </div>
            <div class="card-actions">
              <button class="btn-calm btn-arch-preview">Preview MD</button>
              <button class="btn-icon-trash btn-arch-del" title="Delete archived conversation">
                <svg class="svg-ic-xs" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="3 6 5 6 21 6"></polyline><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"></path></svg>
              </button>
            </div>
          </div>
          <div class="archive-restore-bar">
            <label class="checkbox-label" style="font-size:12px;">
              <input type="checkbox" class="chk-arch-folder" checked /> Attach original folder if missing
            </label>
            <div class="inline-row">
              <select class="select-input arch-target-select" style="width: 205px;" ${state.instances.length ? '' : 'disabled'}>
                ${state.instances.length ? targetOptions : '<option value="">Create an instance first</option>'}
              </select>
              <button class="btn btn-primary btn-sm btn-arch-restore" ${state.instances.length ? '' : 'disabled'}>Restore</button>
            </div>
          </div>
        </div>
      </div>
    `;

    card.onclick = (e) => {
      if (e.target.closest('button') || e.target.closest('input') || e.target.closest('select')) return;
      if (state.archiveSelectMode) {
        if (state.selectedArchived.has(item.archiveId)) state.selectedArchived.delete(item.archiveId);
        else state.selectedArchived.add(item.archiveId);
        renderArchiveView();
        return;
      }
      openArchivePreview(item, latestCp);
    };
    const chkArch = card.querySelector('.chk-arch');
    if (chkArch) {
      chkArch.onchange = (e) => {
        if (e.target.checked) state.selectedArchived.add(item.archiveId);
        else state.selectedArchived.delete(item.archiveId);
        syncArchiveBulkBar();
      };
    }
    card.querySelector('.btn-arch-preview').onclick = (e) => { e.stopPropagation(); openArchivePreview(item, latestCp); };
    card.querySelector('.btn-arch-restore').onclick = async (e) => {
      e.stopPropagation();
      const targetId = card.querySelector('.arch-target-select').value;
      const addFolder = card.querySelector('.chk-arch-folder').checked;
      if (!targetId) return;
      try {
        await window.latchApi.restoreArchivedConversation(item.archiveId, targetId, addFolder);
        state.selectedArchived.delete(item.archiveId);
        state.selectedId = targetId;
        state.viewMode = 'instance';
        state.activeTab = 'conversations';
        state.archived = await window.latchApi.listArchivedConversations();
        state.instances = await window.latchApi.listInstances();
        syncTabButtons();
        renderAll();
        showToast(`Restored "${item.title}"`);
      } catch (err) { showToast(`Restore failed: ${err.message}`, 'error'); }
    };
    card.querySelector('.btn-arch-del').onclick = (e) => {
      e.stopPropagation();
      openHistoryConfirmModal({
        mode: 'delete-archive',
        archiveId: item.archiveId,
        title: 'Delete Archived Conversation?',
        msg: `Permanently remove "${item.title}" and its archived snapshots?`
      });
    };
    list.appendChild(card);
  }
  syncArchiveBulkBar();
}

function syncTabButtons() {
  document.querySelectorAll('.tab-btn').forEach((b) => b.classList.toggle('active', b.dataset.tab === state.activeTab));
  document.querySelectorAll('.tab-panel').forEach((p) => p.classList.toggle('active', p.id === `tab-${state.activeTab}`));
}

function renderActiveTabPanel(inst) {
  if (!inst) return;
  if (state.activeTab === 'conversations') {
    renderConversationsTab(inst);
  } else if (state.activeTab === 'intel') {
    renderIntelTab();
  } else if (state.activeTab === 'commands') {
    renderCommandsTab(inst);
  } else if (state.activeTab === 'logs') {
    renderLogsTab(inst);
  }
  updateCmdLogModalIfOpen(inst);
}

function renderMainView() {
  if (state.viewMode === 'archive') {
    el('emptyState').classList.add('hidden');
    el('instanceView').classList.add('hidden');
    el('archiveView').classList.remove('hidden');
    renderArchiveView();
    return;
  }

  el('archiveView').classList.add('hidden');
  const inst = getSelectedInstance();
  if (!inst) {
    el('emptyState').classList.add('hidden');
    el('emptyState').classList.remove('hidden');
    el('instanceView').classList.add('hidden');
    return;
  }

  el('emptyState').classList.add('hidden');
  el('instanceView').classList.remove('hidden');

  renderHeaderAndConnection(inst);
  renderApprovals(inst);
  renderTunnelBanner(inst);
  renderActiveTabPanel(inst);

  const { convs } = getFilteredConversationsAndCheckpoints(inst);
  el('tabBadgeConversations').textContent = String(convs.length);
  el('tabBadgeCommands').textContent = String(getFilteredCommands(inst).length);
  el('tabBadgeLogs').textContent = String(inst.logs.length);
}

function renderAll({ fromScheduled = false } = {}) {
  if (state.instances.length > 0 && !getSelectedInstance()) {
    state.selectedId = state.instances[0].id;
    state.folderFilter = state.instances[0].projectDir;
  }
  applyBrandingAndTheme();
  syncSidebarLayout();
  renderSidebar();
  renderMainView();
  renderRightSidebar({ skipIfUnchanged: fromScheduled });
}

// ==========================================
// MODALS & SETTINGS
// ==========================================
function openConvModal(mode, inst, conv = null, preferredFolderOverride = null) {
  state.convModalMode = { mode, instId: inst.id, convId: conv ? conv.id : null };
  el('convModalTitle').textContent = mode === 'rename' ? 'Rename Conversation' : 'New Conversation';
  el('convTitleInput').value = conv ? (conv.title || '') : '';
  const folderRow = el('convFolderRow');
  if (mode === 'rename') folderRow.classList.add('hidden');
  else {
    folderRow.classList.remove('hidden');
    const folders = getSortedFoldersForInstance(inst).ordered;
    const requested = preferredFolderOverride || state.folderFilter;
    const preferredFolder = requested === 'all'
      ? 'all'
      : (folders.find((f) => f.toLowerCase() === String(requested || '').toLowerCase()) || inst.projectDir);
    el('convFolderSelect').innerHTML =
      `<option value="all" ${preferredFolder === 'all' ? 'selected' : ''}>All Folders (Multi-Folder)</option>` +
      folders.map((f) => `<option value="${escapeHtml(f)}" ${f.toLowerCase() === preferredFolder.toLowerCase() ? 'selected' : ''}>${escapeHtml(folderLabel(f))} — ${escapeHtml(f)}</option>`).join('');
    el('convFolderSelect').value = preferredFolder;
  }
  el('convModal').classList.remove('hidden');
  setTimeout(() => el('convTitleInput').focus(), 20);
}

function renderCreateInstanceFolders() {
  const list = el('createInstFoldersList');
  const countEl = el('createInstFolderCount');
  const submitBtn = el('btnSubmitCreateInst');
  const nameInput = el('createInstNameInput');
  const folders = Array.isArray(state.pendingCreateFolders) ? state.pendingCreateFolders : [];

  if (countEl) countEl.textContent = String(folders.length);
  if (submitBtn) submitBtn.disabled = folders.length === 0;
  if (nameInput) {
    nameInput.placeholder = folders.length > 0
      ? `Leave blank to use "${folderLabel(folders[0])}"`
      : 'Leave blank to use first folder name';
  }
  if (!list) return;

  if (!folders.length) {
    list.innerHTML = '<div class="create-folder-empty">No folders attached yet. Click <strong>+ Add Folder(s)</strong> to choose one or more project folders.</div>';
    return;
  }

  list.innerHTML = '';
  folders.forEach((folderPath, idx) => {
    const row = document.createElement('div');
    row.className = 'create-folder-row';
    row.innerHTML = `
      <div class="create-folder-info">
        <div class="create-folder-top">
          <svg class="svg-ic-xs" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"></path></svg>
          <span class="create-folder-name" title="${escapeHtml(folderPath)}">${escapeHtml(folderLabel(folderPath))}</span>
          ${idx === 0 ? '<span class="create-folder-primary" title="Primary folder & default name if left blank">Primary</span>' : ''}
        </div>
        <div class="create-folder-path mono" title="${escapeHtml(folderPath)}">${escapeHtml(folderPath)}</div>
      </div>
      <div class="create-folder-actions">
        ${idx > 0 ? '<button type="button" class="icon-btn-xs btn-make-primary" title="Move to first (Primary)">↑</button>' : ''}
        <button type="button" class="icon-btn-xs btn-remove-folder" title="Remove folder">&times;</button>
      </div>
    `;
    const makePrimaryBtn = row.querySelector('.btn-make-primary');
    if (makePrimaryBtn) {
      makePrimaryBtn.onclick = () => {
        const [picked] = state.pendingCreateFolders.splice(idx, 1);
        state.pendingCreateFolders.unshift(picked);
        renderCreateInstanceFolders();
      };
    }
    row.querySelector('.btn-remove-folder').onclick = () => {
      state.pendingCreateFolders.splice(idx, 1);
      renderCreateInstanceFolders();
    };
    list.appendChild(row);
  });
}

function openCreateInstanceModal() {
  state.pendingCreateFolders = [];
  if (el('createInstNameInput')) el('createInstNameInput').value = '';
  renderCreateInstanceFolders();
  el('createInstanceModal').classList.remove('hidden');
  setTimeout(() => el('createInstNameInput')?.focus(), 20);
}

async function addFoldersToCreateModal() {
  let picked = [];
  if (typeof window.latchApi.pickFolders === 'function') {
    const res = await window.latchApi.pickFolders();
    if (Array.isArray(res)) picked = res;
  } else {
    const single = await window.latchApi.pickFolder();
    if (single) picked = [single];
  }
  if (!picked.length) return;
  let added = 0;
  for (const folder of picked) {
    const clean = String(folder || '').trim();
    if (!clean) continue;
    if (!state.pendingCreateFolders.some((f) => f.toLowerCase() === clean.toLowerCase())) {
      state.pendingCreateFolders.push(clean);
      added += 1;
    }
  }
  renderCreateInstanceFolders();
  if (added === 0) {
    showToast('Folder already attached', 'info');
  }
}

async function submitCreateInstance() {
  const folders = state.pendingCreateFolders.slice();
  if (!folders.length) {
    showToast('Please attach at least one folder', 'error');
    return;
  }
  const name = el('createInstNameInput') ? el('createInstNameInput').value.trim() : '';
  const btn = el('btnSubmitCreateInst');
  if (btn) btn.disabled = true;
  try {
    const created = await window.latchApi.addInstance({
      name,
      projectDir: folders[0],
      folders
    });
    el('createInstanceModal').classList.add('hidden');
    state.pendingCreateFolders = [];
    const idx = state.instances.findIndex((i) => i.id === created.id);
    if (idx === -1) state.instances.push(created);
    else state.instances[idx] = created;
    state.viewMode = 'instance';
    state.selectedId = created.id;
    state.folderFilter = Array.isArray(created.folders) && created.folders.length > 1 ? 'all' : created.projectDir;
    clearConvSelections();
    renderAll();
    refreshIntelForCurrentFilter(created);
    showToast(`Created "${created.name}" on port :${created.port}`);
  } catch (err) {
    showToast(`Error: ${err.message}`, 'error');
  } finally {
    if (btn) btn.disabled = state.pendingCreateFolders.length === 0;
  }
}

function openRenameInstanceModal(inst) {
  if (!inst) return;
  state.pendingRenameInstId = inst.id;
  if (el('renameInstInput')) {
    el('renameInstInput').value = inst.name || '';
  }
  if (el('renameInstHint')) {
    el('renameInstHint').textContent = `Primary folder: ${inst.projectDir}`;
  }
  el('renameInstanceModal').classList.remove('hidden');
  setTimeout(() => {
    const inp = el('renameInstInput');
    if (inp) { inp.focus(); inp.select(); }
  }, 20);
}

async function submitRenameInstance() {
  const id = state.pendingRenameInstId;
  if (!id) return;
  const nextName = el('renameInstInput') ? el('renameInstInput').value.trim() : '';
  if (!nextName) {
    showToast('Please enter an instance name', 'error');
    return;
  }
  try {
    const updated = await window.latchApi.renameInstance(id, nextName);
    el('renameInstanceModal').classList.add('hidden');
    state.pendingRenameInstId = null;
    if (updated) {
      const idx = state.instances.findIndex((i) => i.id === updated.id);
      if (idx !== -1) state.instances[idx] = updated;
      renderAll();
    }
    showToast(`Renamed instance to "${nextName}"`);
  } catch (err) {
    showToast(`Rename failed: ${err.message}`, 'error');
  }
}

function openDeleteModal(inst) {
  state.pendingDeleteId = inst.id;
  el('deleteTargetName').textContent = inst.name;
  el('deleteTargetPath').textContent = inst.projectDir;
  el('deleteModal').classList.remove('hidden');
}

function openHistoryConfirmModal(action) {
  state.pendingHistoryAction = action;
  el('historyConfirmTitle').textContent = action.title;
  el('historyConfirmMsg').textContent = action.msg;
  el('historyConfirmModal').classList.remove('hidden');
}

function showRegenModal(info) {
  state.regenNotifications = state.regenNotifications.filter((n) => n.instanceId !== info.instanceId);
  state.regenNotifications.push(info);
  const list = el('regenList');
  list.innerHTML = '';
  for (const item of state.regenNotifications) {
    const div = document.createElement('div');
    div.className = 'regen-item';
    div.innerHTML = `
      <div><strong>${escapeHtml(item.name)}</strong> <span class="muted">(${escapeHtml(item.projectDir)})</span></div>
      <div class="regen-item-url">
        <input type="text" readonly value="${escapeHtml(item.mcpUrl)}" />
        <button class="btn btn-primary btn-xs btn-copy-regen">Copy Link</button>
      </div>
    `;
    div.querySelector('.btn-copy-regen').onclick = async () => { await window.latchApi.copyText(item.mcpUrl); showToast('Copied updated link'); };
    list.appendChild(div);
  }
  el('regenModal').classList.remove('hidden');
}

function switchSettingsTab(tabName) {
  document.querySelectorAll('.modal-tab').forEach((b) => b.classList.toggle('active', b.dataset.stab === tabName));
  document.querySelectorAll('.settings-pane').forEach((p) => p.classList.toggle('active', p.id === `stab-${tabName}`));
}

async function openSettingsModal(initialTab = 'branding') {
  const s = await window.latchApi.getSettings();
  state.settings = { ...state.settings, ...s };
  state.pendingBrandIcon = s.brandIcon || '';

  el('setBrandTitle').value = s.brandTitle || 'Latch';
  el('setBrandTitlePreview').textContent = s.brandTitle || 'Latch';
  el('setBrandIconPreview').src = safeIconSrc(s.brandIcon || s.effectiveBrandIcon);
  el('setTheme').value = s.theme || 'dark';
  const curScale = Number(s.uiScale) || 100;
  if (el('setUiScale')) {
    el('setUiScale').value = String(curScale);
    el('setUiScaleValue').textContent = `${curScale}%`;
  }

  el('setContextBudget').value = s.contextBudgetTokens ?? 512000;
  el('setContextWarnPct').value = s.contextWarnPct ?? 70;
  el('setContextUrgentPct').value = s.contextUrgentPct ?? 90;
  el('setContextIdleReset').value = s.contextIdleResetMin ?? 60;
  el('setContextImageTokens').value = s.contextImageTokens ?? 1000;
  el('setListDirMax').value = s.listDirMaxPerFolder ?? 25;
  el('setExtraSkillDirs').value = Array.isArray(s.extraSkillDirs) ? s.extraSkillDirs.join('\n') : '';
  el('setAppInstructions').value = s.appSystemInstructions || '';
  el('chkRelaxedToolHints').checked = Boolean(s.relaxedToolHints);

  el('setDefaultTunnelProvider').value = s.defaultTunnelProvider || 'cloudflare';
  el('setTailscalePath').value = s.tailscalePath || '';
  el('setDefaultMode').value = s.defaultApprovalMode || 'default';
  el('setBasePort').value = s.basePort || 3737;
  el('setHealthInterval').value = s.tunnelHealthIntervalSec ?? 30;
  el('setAutoCheckpointSec').value = s.autoCheckpointSec ?? 60;
  el('setMaxLogs').value = s.maxLogLines || 500;
  el('setScreenshotRes').value = s.screenshotResolution || '720p';
  el('chkEnableBrowser').checked = s.enableBrowserTool !== false;
  el('chkAllowExternalUrls').checked = Boolean(s.browserAllowExternalUrls);
  if (el('chkDesktopNotifEnabled')) el('chkDesktopNotifEnabled').checked = s.desktopNotificationsEnabled !== false;
  if (el('chkNotifyInternalApprovals')) el('chkNotifyInternalApprovals').checked = s.notifyInternalApprovals !== false;
  if (el('chkDesktopNotifSound')) el('chkDesktopNotifSound').checked = s.desktopNotificationSound !== false;
  const normalizeSoundPreset = (raw, fallback) => {
    const key = String(raw || '').trim().toLowerCase();
    return ['marimba', 'cadence', 'kalimba', 'ripple', 'bowl'].includes(key) ? key : fallback;
  };
  if (el('setDesktopNotifPreset')) el('setDesktopNotifPreset').value = normalizeSoundPreset(s.desktopNotificationPreset, 'marimba');
  if (el('setDesktopNotifDonePreset')) el('setDesktopNotifDonePreset').value = normalizeSoundPreset(s.desktopNotificationDonePreset, 'cadence');
  if (el('setDesktopNotifVolume')) {
    const vol = Math.min(100, Math.max(10, Number(s.desktopNotificationVolume) || 85));
    el('setDesktopNotifVolume').value = String(vol);
    if (el('setDesktopNotifVolumeVal')) el('setDesktopNotifVolumeVal').textContent = `${vol}%`;
  }
  el('chkAutoResume').checked = s.autoResumeOnBoot !== false;
  el('chkNotifyRegen').checked = s.notifyLinkRegen !== false;
  if (el('chkWeeklyRotationReminder')) el('chkWeeklyRotationReminder').checked = s.weeklyRotationReminder !== false;
  if (el('chkLanEnabled')) el('chkLanEnabled').checked = Boolean(s.lanControlEnabled);
  if (el('setLanPort')) el('setLanPort').value = s.lanControlPort || 3790;
  if (el('setLanPassword')) el('setLanPassword').value = '';
  if (el('setLanPasswordConfirm')) el('setLanPasswordConfirm').value = '';
  el('chkMinimizeToTray').checked = Boolean(s.minimizeToTray);
  el('chkApplyModeExisting').checked = false;

  switchSettingsTab(initialTab);
  el('settingsModal').classList.remove('hidden');
  refreshLanStatusUI();
  refreshChromeExtensionUI();
  refreshDesktopNotifierStatusUI();
}

async function refreshLanStatusUI() {
  if (typeof window.latchApi.getLanStatus !== 'function') return;
  try {
    const st = await window.latchApi.getLanStatus();
    if (!st) return;
    const pwdBadge = el('lanPwdStatusBadge');
    if (pwdBadge) {
      pwdBadge.textContent = st.hasPassword ? 'Password Set' : 'Not Set';
      pwdBadge.className = `status-cluster ${st.hasPassword ? 'online' : 'connecting'}`;
    }
    const line = el('lanStatusLine');
    if (line) {
      if (st.error) {
        line.innerHTML = `<span style="color:var(--red)">Error: ${escapeHtml(st.error)}</span>`;
      } else if (st.running) {
        line.innerHTML = `<span style="color:var(--green)">Running on port :${st.port}</span> · ${st.activeSessions} active device session${st.activeSessions === 1 ? '' : 's'} (30-day auto-login)`;
      } else if (st.enabled && !st.hasPassword) {
        line.innerHTML = `<span style="color:var(--amber)">Set a password above to start LAN Control</span>`;
      } else {
        line.textContent = `Offline · ${st.activeSessions} saved session${st.activeSessions === 1 ? '' : 's'}`;
      }
    }
    const revokeBtn = el('btnRevokeLanSessions');
    if (revokeBtn) revokeBtn.disabled = !st.activeSessions;

    const wrap = el('lanUrlsList');
    if (wrap) {
      const items = [
        ...(st.urls || []).map((u) => ({ label: `Wi-Fi / Ethernet LAN (${u.interface})`, url: u.url })),
        ...(st.tailscaleUrls || []).map((u) => ({ label: 'Tailscale Private (Encrypted)', url: u.url }))
      ];
      if (!items.length && st.localUrl) {
        items.push({ label: 'Localhost', url: st.localUrl });
      }
      wrap.innerHTML = (!st.running ? `<div class="muted" style="font-size:11.5px; color:var(--amber); margin-bottom:2px;">Server is currently offline — turn on <strong>Enable LAN Mobile Control</strong> above to start listening.</div>` : '') + items.map((item) => `
        <div class="ag-row" style="padding:7px 10px; border:1px solid var(--border); border-radius:8px; background:var(--surface-2); ${st.running ? '' : 'opacity:0.6;'}">
          <div style="min-width:0;">
            <div class="muted" style="font-size:11px;">${escapeHtml(item.label)}</div>
            <code class="mono" style="font-size:12px; color:var(--text);">${escapeHtml(item.url)}</code>
          </div>
          <button type="button" class="btn btn-secondary btn-xs btn-copy-lan-url" data-url="${escapeHtml(item.url)}">Copy URL</button>
        </div>
      `).join('');
      wrap.querySelectorAll('.btn-copy-lan-url').forEach((b) => {
        b.onclick = async () => {
          await window.latchApi.copyText(b.dataset.url);
          showToast(`Copied ${b.dataset.url}`);
        };
      });
    }
  } catch (e) {}
}

let lastChromeExtInfo = null;

async function refreshChromeExtensionUI(forceSync = false) {
  const apiFn = forceSync ? window.latchApi.syncChromeExtension : window.latchApi.getChromeExtensionInfo;
  if (typeof apiFn !== 'function') return null;
  try {
    const info = await apiFn();
    if (!info) return null;
    lastChromeExtInfo = info;

    const badge = el('chromeExtStatusBadge');
    if (badge) {
      if (info.ok && info.synced) {
        badge.textContent = `v${info.installedVersion || info.version || '1.0.0'} Installed`;
        badge.className = 'status-cluster online';
      } else {
        badge.textContent = 'Unavailable';
        badge.className = 'status-cluster connecting';
      }
    }

    const pathEl = el('chromeExtPathText');
    if (pathEl && info.targetDir) pathEl.textContent = info.targetDir;

    const stepPathEl = el('chromeExtStepPath');
    if (stepPathEl && info.targetDir) stepPathEl.textContent = info.targetDir;

    const guideStatus = el('chromeExtGuideStatus');
    if (guideStatus) {
      if (info.ok && info.synced) {
        const fileNote = info.fileCount ? ` · ${info.fileCount} files` : '';
        guideStatus.innerHTML = `<strong>Status:</strong> <span style="color:var(--green)">Installed v${escapeHtml(info.installedVersion || info.version || '1.0.0')} (bundled v${escapeHtml(info.version || '1.0.0')})</span><span class="muted">${escapeHtml(fileNote)}</span>`;
      } else {
        guideStatus.innerHTML = `<strong>Status:</strong> <span style="color:var(--red)">${escapeHtml(info.error || 'Extension files not found')}</span>`;
      }
    }

    const browserWrap = el('chromeExtBrowserBtns');
    if (browserWrap) {
      const browsers = Array.isArray(info.browsers) ? info.browsers : [];
      if (browsers.length) {
        browserWrap.innerHTML = browsers.map((b) => `
          <button type="button" class="btn btn-primary btn-sm btn-launch-ext-browser" data-browser-id="${escapeHtml(b.id)}">
            Open ${escapeHtml(b.name)} Extensions (${escapeHtml(b.extensionsUrl)})
          </button>
        `).join('');
        browserWrap.querySelectorAll('.btn-launch-ext-browser').forEach((btn) => {
          btn.onclick = async () => {
            const res = await window.latchApi.openBrowserExtensions(btn.dataset.browserId);
            if (res && res.ok) {
              showToast(`Opened ${res.browser ? res.browser.name : 'browser'} Extensions & copied folder path`);
            } else {
              if (info.targetDir) await window.latchApi.copyText(info.targetDir);
              showToast((res && res.error) || 'Could not launch browser; folder path copied', 'error');
            }
          };
        });
      } else {
        browserWrap.innerHTML = `<span class="muted" style="font-size:12px;">No Chromium browser auto-detected — open <code>chrome://extensions</code> or <code>edge://extensions</code> manually after copying the folder path above.</span>`;
      }
    }

    return info;
  } catch (e) {
    return null;
  }
}

async function openChromeExtGuideModal() {
  el('chromeExtGuideModal')?.classList.remove('hidden');
  await refreshChromeExtensionUI(true);
}

async function refreshDesktopNotifierStatusUI() {
  if (typeof window.latchApi.getNotifierStatus !== 'function') return;
  try {
    const st = await window.latchApi.getNotifierStatus();
    const badge = el('notifierStatusBadge');
    if (!badge || !st) return;
    if (st.running) {
      badge.textContent = `127.0.0.1:${st.port}`;
      badge.className = 'status-cluster online';
    } else {
      badge.textContent = 'Starting…';
      badge.className = 'status-cluster connecting';
    }
  } catch (_err) {}
}

// ==========================================
// EVENT WIRING
// ==========================================
async function handleAddFolder() {
  openCreateInstanceModal();
}

async function attachFolderToSelected() {
  const inst = getSelectedInstance();
  if (!inst) return;
  const folder = await window.latchApi.pickFolder();
  if (!folder) return;
  await window.latchApi.addFolderToInstance(inst.id, folder);
  showToast(`Attached "${folderLabel(folder)}"`);
}

el('btnAddFolder').onclick = handleAddFolder;
el('btnEmptyAdd').onclick = handleAddFolder;
el('btnAddWorkspaceFolder').onclick = attachFolderToSelected;
el('btnMenuAttachFolder').onclick = () => { closeAllDropdowns(); attachFolderToSelected(); };
if (el('btnRenameInstance')) {
  el('btnRenameInstance').onclick = () => {
    const inst = getSelectedInstance();
    if (inst) openRenameInstanceModal(inst);
  };
}
if (el('btnMenuRenameInstance')) {
  el('btnMenuRenameInstance').onclick = () => {
    closeAllDropdowns();
    const inst = getSelectedInstance();
    if (inst) openRenameInstanceModal(inst);
  };
}
if (el('btnCreateInstAddFolder')) el('btnCreateInstAddFolder').onclick = addFoldersToCreateModal;
if (el('btnCancelCreateInst')) el('btnCancelCreateInst').onclick = () => {
  state.pendingCreateFolders = [];
  el('createInstanceModal').classList.add('hidden');
};
if (el('btnSubmitCreateInst')) el('btnSubmitCreateInst').onclick = submitCreateInstance;
if (el('createInstNameInput')) {
  el('createInstNameInput').addEventListener('keydown', (e) => {
    if (e.key === 'Enter') {
      e.preventDefault();
      if (state.pendingCreateFolders.length > 0) submitCreateInstance();
      else addFoldersToCreateModal();
    }
  });
}
if (el('btnCancelRenameInst')) el('btnCancelRenameInst').onclick = () => {
  state.pendingRenameInstId = null;
  el('renameInstanceModal').classList.add('hidden');
};
if (el('btnSaveRenameInst')) el('btnSaveRenameInst').onclick = submitRenameInstance;
if (el('renameInstInput')) {
  el('renameInstInput').addEventListener('keydown', (e) => {
    if (e.key === 'Enter') {
      e.preventDefault();
      submitRenameInstance();
    }
  });
}

if (el('btnToggleLeft')) el('btnToggleLeft').onclick = () => toggleLeftSidebar();
if (el('btnToggleLeftArch')) el('btnToggleLeftArch').onclick = () => toggleLeftSidebar();
if (el('btnToggleRight')) el('btnToggleRight').onclick = () => toggleRightSidebar();
if (el('btnToggleRightArch')) el('btnToggleRightArch').onclick = () => toggleRightSidebar();
if (el('btnTitlebarToggleLeft')) el('btnTitlebarToggleLeft').onclick = () => toggleLeftSidebar();
if (el('btnTitlebarToggleRight')) el('btnTitlebarToggleRight').onclick = () => toggleRightSidebar();
if (el('btnCloseRightSidebar')) el('btnCloseRightSidebar').onclick = () => toggleRightSidebar(true);

function applyWindowMaximizedState(isMaximized) {
  const frame = el('appFrame');
  if (frame) frame.classList.toggle('is-maximized', Boolean(isMaximized));
  if (el('winMaxIcon')) el('winMaxIcon').classList.toggle('hidden', Boolean(isMaximized));
  if (el('winRestoreIcon')) el('winRestoreIcon').classList.toggle('hidden', !isMaximized);
  if (el('btnWinMax')) {
    el('btnWinMax').title = isMaximized ? 'Restore Down' : 'Maximize';
    el('btnWinMax').setAttribute('aria-label', isMaximized ? 'Restore Down' : 'Maximize');
  }
}

(function initCustomTitlebar() {
  const api = window.latchApi || {};
  if (el('btnWinMin')) {
    el('btnWinMin').onclick = () => api.windowMinimize && api.windowMinimize().catch(() => {});
  }
  if (el('btnWinMax')) {
    el('btnWinMax').onclick = () => {
      if (!api.windowToggleMaximize) return;
      api.windowToggleMaximize().then((res) => {
        if (res && typeof res.maximized === 'boolean') applyWindowMaximizedState(res.maximized);
      }).catch(() => {});
    };
  }
  if (el('btnWinClose')) {
    el('btnWinClose').onclick = () => api.windowClose && api.windowClose().catch(() => {});
  }

  const titlebar = el('appTitlebar');
  if (titlebar) {
    titlebar.addEventListener('mousedown', (e) => {
      if (e.button !== 0 || e.detail > 1) return;
      if (e.target.closest('button, a, input, select, textarea')) return;
      if (api.windowStartDrag) api.windowStartDrag().catch(() => {});
    });
    titlebar.addEventListener('dblclick', (e) => {
      if (e.target.closest('button, a, input, select, textarea')) return;
      if (!api.windowToggleMaximize) return;
      api.windowToggleMaximize().then((res) => {
        if (res && typeof res.maximized === 'boolean') applyWindowMaximizedState(res.maximized);
      }).catch(() => {});
    });
  }

  document.querySelectorAll('[data-resize]').forEach((grip) => {
    grip.addEventListener('mousedown', (e) => {
      if (e.button !== 0) return;
      e.preventDefault();
      const dir = grip.dataset.resize;
      if (dir && api.windowStartResize) api.windowStartResize(dir).catch(() => {});
    });
  });

  if (typeof api.onWindowState === 'function') {
    api.onWindowState((st) => {
      if (st && typeof st.maximized === 'boolean') applyWindowMaximizedState(st.maximized);
    });
  }
  if (typeof api.windowGetState === 'function') {
    api.windowGetState().then((st) => {
      if (st && typeof st.maximized === 'boolean') applyWindowMaximizedState(st.maximized);
    }).catch(() => {});
  }
})();

el('rightSubTabs').querySelectorAll('.rsub-btn').forEach((btn) => {
  btn.onclick = async () => {
    state.rightTab = btn.dataset.rtab;
    if (state.rightTab !== 'md') {
      state.rightContextEditing = false;
      state.rightContextDraft = '';
    }
    if (state.rightTab === 'changes' && state.rightPreview && state.rightPreview.kind === 'conv') {
      const inst = getSelectedInstance();
      const liveConv = inst && (inst.conversations || []).find((c) => c.id === state.rightPreview.id) || state.rightPreview.data;
      await ensureLatestStepExpanded(state.rightPreview.instId, liveConv);
    }
    renderRightSidebar();
  };
});

el('btnQuickTheme').onclick = async () => {
  const cur = resolveThemeMode(state.settings.theme);
  const next = cur === 'dark' ? 'light' : 'dark';
  const updated = await window.latchApi.updateSettings({ theme: next }, false);
  state.settings = { ...state.settings, ...updated };
  applyBrandingAndTheme();
  showToast(next === 'dark' ? 'Switched to Night Mode' : 'Switched to Day Mode', 'info');
};

el('btnHeaderOverflow').onclick = (e) => {
  e.stopPropagation();
  const menu = el('headerOverflowMenu');
  const wasHidden = menu.classList.contains('hidden');
  closeAllDropdowns();
  if (wasHidden) menu.classList.remove('hidden');
};
el('headerOverflowMenu').onclick = (e) => e.stopPropagation();
el('btnMenuContextSettings').onclick = () => { closeAllDropdowns(); openSettingsModal('context'); };
el('btnMenuResetContext').onclick = async () => {
  closeAllDropdowns();
  const i = getSelectedInstance();
  if (!i) return;
  await window.latchApi.resetContextMeter(i.id, '');
  showToast('Reset all conversation context counters to 0', 'info');
};
if (el('btnMenuRegenToken')) {
  el('btnMenuRegenToken').onclick = () => {
    closeAllDropdowns();
    openRegenAuthTokenConfirm();
  };
}
if (el('btnMenuNewTunnelLink')) {
  el('btnMenuNewTunnelLink').onclick = () => {
    closeAllDropdowns();
    triggerRestartTunnel();
  };
}
if (el('btnMenuRotateTailscaleHost')) {
  el('btnMenuRotateTailscaleHost').onclick = () => {
    closeAllDropdowns();
    openRotateTailscaleConfirm();
  };
}
el('btnDeleteHeader').onclick = () => { closeAllDropdowns(); const i = getSelectedInstance(); if (i) openDeleteModal(i); };

el('btnToggleConnConfig').onclick = () => { state.connExpanded = !state.connExpanded; const i = getSelectedInstance(); if (i) renderHeaderAndConnection(i); };
el('summaryApprovalBadge').onclick = () => { state.connExpanded = true; const i = getSelectedInstance(); if (i) renderHeaderAndConnection(i); };
el('btnToggleEndpointMask').onclick = () => { state.endpointRevealed = !state.endpointRevealed; const i = getSelectedInstance(); if (i) renderHeaderAndConnection(i); };
el('btnCopyAuthToken').onclick = async () => { const i = getSelectedInstance(); if (i && i.authToken) { await window.latchApi.copyText(i.authToken); showToast('Auth token copied'); } };
function openRegenAuthTokenConfirm() {
  const i = getSelectedInstance();
  if (!i) return;
  openHistoryConfirmModal({
    mode: 'regen-token',
    instId: i.id,
    title: 'Regenerate Auth Token?',
    msg: `Generate a new auth token for "${i.name}"? The previous token will stop working immediately and any connected AI chat clients will need the updated MCP Endpoint URL.`
  });
}
if (el('btnRegenAuthToken')) {
  el('btnRegenAuthToken').onclick = openRegenAuthTokenConfirm;
}

el('btnOpenFolder').onclick = () => { const i = getSelectedInstance(); if (i) window.latchApi.openFolder(getViewedFolderPath(i)); };
el('btnOpenTerminal').onclick = () => { const i = getSelectedInstance(); if (i) window.latchApi.openTerminal(getViewedFolderPath(i)); };
el('btnOpenVscode').onclick = () => { const i = getSelectedInstance(); if (i) window.latchApi.openVscode(getViewedFolderPath(i)); };

el('btnOpenArchive').onclick = async () => { state.archived = await window.latchApi.listArchivedConversations(); state.viewMode = 'archive'; renderAll(); };
el('btnBackToInstances').onclick = () => { state.viewMode = 'instance'; renderAll(); };
el('archiveSearchInput').oninput = (e) => { state.archiveSearch = e.target.value; renderArchiveView(); };
el('convSearchInput').oninput = (e) => { state.convSearch = e.target.value; const i = getSelectedInstance(); if (i) renderConversationsTab(i); };
el('btnDismissChatsNotice').onclick = () => { state.dismissedEmptyNotice = true; el('emptyChatsNotice').classList.add('hidden'); };

// Multi-select Conversations & Checkpoints bulk controls
el('btnSelectConvMode').onclick = () => {
  state.convSelectMode = !state.convSelectMode;
  if (!state.convSelectMode) clearConvSelections(true);
  else syncConvBulkBar();
  const i = getSelectedInstance();
  if (i) renderConversationsTab(i);
};
el('btnSelectAllConv').onclick = () => {
  const inst = getSelectedInstance();
  if (!inst) return;
  const { convs, cps } = getFilteredConversationsAndCheckpoints(inst);
  const visibleTotal = convs.length + cps.length;
  const curTotal = state.selectedConvs.size + state.selectedCheckpoints.size;
  if (visibleTotal > 0 && curTotal >= visibleTotal) {
    state.selectedConvs.clear();
    state.selectedCheckpoints.clear();
  } else {
    for (const c of convs) state.selectedConvs.add(c.id);
    for (const cp of cps) state.selectedCheckpoints.set(cp.id, { checkpointId: cp.id, folderPath: cp.folder || inst.projectDir });
  }
  renderConversationsTab(inst);
};
el('btnClearConvSel').onclick = () => { clearConvSelections(false); const i = getSelectedInstance(); if (i) renderConversationsTab(i); };
el('btnDoneConvSel').onclick = () => { clearConvSelections(true); const i = getSelectedInstance(); if (i) renderConversationsTab(i); };
el('btnBulkArchiveConv').onclick = async () => {
  const inst = getSelectedInstance();
  if (!inst || !state.selectedConvs.size) return;
  const ids = Array.from(state.selectedConvs);
  const res = await window.latchApi.bulkArchiveConversations(inst.id, ids);
  clearConvSelections(true);
  showToast(`Archived ${res.archived || ids.length} conversation(s)`, 'info');
};
el('btnBulkDeleteConv').onclick = () => {
  const inst = getSelectedInstance();
  const total = state.selectedConvs.size + state.selectedCheckpoints.size;
  if (!inst || !total) return;
  openHistoryConfirmModal({
    mode: 'bulk-delete-conv',
    instId: inst.id,
    convIds: Array.from(state.selectedConvs),
    checkpointRefs: Array.from(state.selectedCheckpoints.values()),
    title: `Delete ${total} Selected Item(s)?`,
    msg: `Permanently delete ${state.selectedConvs.size} conversation(s) and ${state.selectedCheckpoints.size} checkpoint(s)?`
  });
};

// Multi-select Rules & Skills bulk controls
el('btnSelectIntelMode').onclick = () => {
  state.intelSelectMode = !state.intelSelectMode;
  if (!state.intelSelectMode) clearIntelSelections(true);
  else syncIntelBulkBar();
  renderIntelTab();
};
el('btnSelectAllIntel').onclick = () => {
  const inst = getSelectedInstance();
  const instrs = getFilteredInstanceInstructions(inst);
  const rules = state.intelCache.rules || [];
  const skills = state.intelCache.skills || [];
  const visibleTotal = instrs.length + rules.length + skills.length;
  const curTotal = state.selectedInstructions.size + state.selectedRules.size + state.selectedSkills.size;
  if (visibleTotal > 0 && curTotal >= visibleTotal) {
    state.selectedInstructions.clear();
    state.selectedRules.clear();
    state.selectedSkills.clear();
  } else {
    for (const item of instrs) state.selectedInstructions.add(item.id);
    for (const r of rules) state.selectedRules.add(String(r.filePath || '').toLowerCase());
    for (const sk of skills) state.selectedSkills.add(String(sk.id || '').toLowerCase());
  }
  renderIntelTab();
};
el('btnClearIntelSel').onclick = () => { clearIntelSelections(false); renderIntelTab(); };
el('btnDoneIntelSel').onclick = () => { clearIntelSelections(true); renderIntelTab(); };
async function runBulkIntelToggle(enabled) {
  const inst = getSelectedInstance();
  const total = state.selectedInstructions.size + state.selectedRules.size + state.selectedSkills.size;
  if (!total) return;
  const res = await window.latchApi.bulkSetIntelEnabled(inst ? inst.id : null, {
    instructionIds: Array.from(state.selectedInstructions),
    rulePaths: Array.from(state.selectedRules),
    skillIds: Array.from(state.selectedSkills),
    enabled
  });
  if (res && res.settings) state.settings = { ...state.settings, ...res.settings };
  clearIntelSelections(true);
  renderIntelTab();
  showToast(`${enabled ? 'Enabled' : 'Disabled'} ${total} selected item(s)`, 'info');
}
el('btnBulkEnableIntel').onclick = () => runBulkIntelToggle(true);
el('btnBulkDisableIntel').onclick = () => runBulkIntelToggle(false);
el('btnBulkDeleteIntel').onclick = () => {
  const inst = getSelectedInstance();
  if (!inst || !state.selectedInstructions.size) return;
  openHistoryConfirmModal({
    mode: 'bulk-delete-intel',
    instId: inst.id,
    instructionIds: Array.from(state.selectedInstructions),
    title: `Delete ${state.selectedInstructions.size} Instruction(s)?`,
    msg: `Permanently delete ${state.selectedInstructions.size} selected instance instruction(s)? (Rule files and skills on disk are not deleted.)`
  });
};

// Multi-select Archive bulk controls
el('btnSelectArchiveMode').onclick = () => {
  state.archiveSelectMode = !state.archiveSelectMode;
  if (!state.archiveSelectMode) clearArchiveSelections(true);
  else syncArchiveBulkBar();
  renderArchiveView();
};
el('btnSelectAllArchive').onclick = () => {
  const items = getFilteredArchived();
  if (items.length > 0 && state.selectedArchived.size >= items.length) state.selectedArchived.clear();
  else { for (const a of items) state.selectedArchived.add(a.archiveId); }
  renderArchiveView();
};
el('btnClearArchiveSel').onclick = () => { clearArchiveSelections(false); renderArchiveView(); };
el('btnDoneArchiveSel').onclick = () => { clearArchiveSelections(true); renderArchiveView(); };
el('btnBulkRestoreArchive').onclick = async () => {
  const targetId = el('bulkArchiveRestoreTarget').value;
  if (!targetId || !state.selectedArchived.size) return;
  const ids = Array.from(state.selectedArchived);
  const res = await window.latchApi.bulkRestoreArchived(ids, targetId, true);
  clearArchiveSelections(true);
  state.archived = await window.latchApi.listArchivedConversations();
  state.instances = await window.latchApi.listInstances();
  renderAll();
  showToast(`Restored ${res.restored || ids.length} conversation(s)`);
};
el('btnBulkDeleteArchive').onclick = () => {
  if (!state.selectedArchived.size) return;
  openHistoryConfirmModal({
    mode: 'bulk-delete-archive',
    archiveIds: Array.from(state.selectedArchived),
    title: `Delete ${state.selectedArchived.size} Archived Chat(s)?`,
    msg: `Permanently delete ${state.selectedArchived.size} selected archived conversation(s) and their saved checkpoints?`
  });
};

// Instance & App System Instructions
el('btnOpenAppInstructionsQuick').onclick = () => openSettingsModal('instructions');
el('btnAddInstInstruction').onclick = () => { const i = getSelectedInstance(); if (i) openInstInstructionModal(i, null); };
el('btnCancelInstInstr').onclick = () => el('instInstructionModal').classList.add('hidden');
el('btnSaveInstInstr').onclick = async () => {
  const inst = getSelectedInstance();
  if (!inst) return;
  const title = el('instInstrTitle').value.trim();
  const content = el('instInstrContent').value.trim();
  if (!content) { showToast('Please enter instruction text', 'error'); return; }
  await window.latchApi.saveInstanceInstruction(inst.id, {
    id: state.instInstrEditId || undefined,
    title: title || 'Custom Instruction',
    targetFolder: el('instInstrFolder').value || 'all',
    enabled: el('instInstrEnabled').checked,
    content
  });
  el('instInstructionModal').classList.add('hidden');
  state.instInstrEditId = null;
  showToast('Instance instruction saved & pushed live');
};

// Rules & Skills
el('btnRefreshIntel').onclick = () => { const i = getSelectedInstance(); if (i) { refreshIntelForCurrentFilter(i); showToast('Refreshed rules & skills', 'info'); } };
el('btnEditRules').onclick = () => {
  const inst = getSelectedInstance();
  const targetFolder = inst ? getViewedFolderPath(inst) : '';
  const rules = state.intelCache.rules || [];
  const existing = rules.find((r) => String(r.projectFolder || '').toLowerCase() === String(targetFolder || '').toLowerCase()) || null;
  openRuleEditorModal(existing ? existing.name : 'AGENTS.md', existing ? existing.content : '', targetFolder);
};
el('btnCancelRuleModal').onclick = () => el('ruleEditorModal').classList.add('hidden');
el('btnSaveRuleModal').onclick = async () => {
  const inst = getSelectedInstance();
  if (!inst) return;
  const targetFolder = (el('ruleFolderSelect') && el('ruleFolderSelect').value) || getViewedFolderPath(inst);
  const fileName = el('ruleFileSelect').value;
  const content = el('ruleContentInput').value;
  await window.latchApi.saveRuleFile(targetFolder, fileName, content);
  el('ruleEditorModal').classList.add('hidden');
  await refreshIntelForCurrentFilter(inst);
  showToast(`Saved ${fileName} in ${folderLabel(targetFolder)} (auto-loaded by MCP)`);
};

el('btnToggleFileActivity').onclick = () => {
  state.showFileActivity = !state.showFileActivity;
  const i = getSelectedInstance();
  if (i) renderConversationsTab(i);
};

document.querySelectorAll('.seg-btn').forEach((btn) => {
  btn.onclick = () => {
    state.activeSegment = btn.dataset.seg;
    document.querySelectorAll('.seg-btn').forEach((b) => b.classList.toggle('active', b === btn));
    const inst = getSelectedInstance();
    if (inst) renderConversationsTab(inst);
  };
});

el('btnNewConversation').onclick = () => { const inst = getSelectedInstance(); if (inst) openConvModal('create', inst); };
el('btnCancelConvModal').onclick = () => el('convModal').classList.add('hidden');
el('btnSaveConvModal').onclick = async () => {
  const m = state.convModalMode;
  if (!m) return;
  const title = el('convTitleInput').value.trim();
  if (!title) { showToast('Please enter a conversation title', 'error'); return; }
  el('convModal').classList.add('hidden');
  if (m.mode === 'rename') {
    await window.latchApi.renameConversation(m.instId, m.convId, title);
    showToast('Conversation renamed');
  } else {
    const folder = el('convFolderSelect').value;
    const created = await window.latchApi.createConversation(m.instId, title, folder);
    if (created && created.id) await window.latchApi.pinConversation(m.instId, created.id, true);
    showToast(`Created & pinned "${title}"`);
  }
};

if (el('btnResetContextMeter')) {
  el('btnResetContextMeter').onclick = async () => {
    const i = getSelectedInstance();
    if (!i) return;
    await window.latchApi.resetContextMeter(i.id, '');
    showToast('Context counter reset to 0', 'info');
  };
}
el('btnOpenContextSettingsQuick').onclick = () => openSettingsModal('context');
el('btnOpenSettings').onclick = () => openSettingsModal('branding');
el('btnCancelSettings').onclick = () => {
  applyUiScale(state.settings.uiScale ?? 100);
  el('settingsModal').classList.add('hidden');
};
document.querySelectorAll('.modal-tab').forEach((btn) => { btn.onclick = () => switchSettingsTab(btn.dataset.stab); });
el('setBrandTitle').oninput = (e) => { el('setBrandTitlePreview').textContent = e.target.value.trim() || 'Latch'; };
if (el('setUiScale')) {
  el('setUiScale').oninput = (e) => {
    const val = Number(e.target.value) || 100;
    el('setUiScaleValue').textContent = `${val}%`;
    applyUiScale(val);
  };
}
if (el('btnResetUiScale')) {
  el('btnResetUiScale').onclick = () => {
    el('setUiScale').value = '100';
    el('setUiScaleValue').textContent = '100%';
    applyUiScale(100);
  };
}

el('btnPickBrandIcon').onclick = async () => {
  try {
    const uri = await window.latchApi.pickBrandIcon();
    if (!uri) return;
    state.pendingBrandIcon = uri;
    el('setBrandIconPreview').src = uri;
  } catch (err) { showToast(err.message || 'Could not load icon', 'error'); }
};
el('btnResetBrandIcon').onclick = () => { state.pendingBrandIcon = ''; el('setBrandIconPreview').src = '../images/latch_logo.svg'; };
document.querySelectorAll('.ctx-budget-preset').forEach((btn) => { btn.onclick = () => { el('setContextBudget').value = btn.dataset.val; }; });

el('btnSaveSettings').onclick = async () => {
  const lanEnabled = Boolean(el('chkLanEnabled')?.checked);
  const newLanPwd = el('setLanPassword') ? el('setLanPassword').value : '';
  const confirmLanPwd = el('setLanPasswordConfirm') ? el('setLanPasswordConfirm').value : '';
  if (newLanPwd) {
    if (newLanPwd.length < 4) {
      showToast('LAN password must be at least 4 characters', 'error');
      switchSettingsTab('lan');
      return;
    }
    if (newLanPwd !== confirmLanPwd) {
      showToast('LAN passwords do not match', 'error');
      switchSettingsTab('lan');
      return;
    }
    if (typeof window.latchApi.setLanPassword === 'function') {
      const r = await window.latchApi.setLanPassword(newLanPwd);
      if (r && r.settings) state.settings = { ...state.settings, ...r.settings };
    }
  }
  if (lanEnabled && !state.settings.hasLanPassword && !newLanPwd) {
    showToast('Please set a LAN Control password before enabling mobile access', 'error');
    switchSettingsTab('lan');
    return;
  }

  const extraSkillDirs = el('setExtraSkillDirs').value.split(/\r?\n/).map((s) => s.trim()).filter(Boolean);
  const patch = {
    brandTitle: el('setBrandTitle').value.trim() || 'Latch',
    brandIcon: state.pendingBrandIcon,
    theme: el('setTheme').value,
    uiScale: Math.min(130, Math.max(85, Number(el('setUiScale')?.value) || 100)),
    contextBudgetTokens: Math.max(0, Number(el('setContextBudget').value) || 0),
    contextWarnPct: Number(el('setContextWarnPct').value) || 70,
    contextUrgentPct: Number(el('setContextUrgentPct').value) || 90,
    contextIdleResetMin: Math.max(0, Number(el('setContextIdleReset').value) || 0),
    contextImageTokens: Math.max(0, Number(el('setContextImageTokens').value) || 0),
    listDirMaxPerFolder: Math.max(0, Number(el('setListDirMax').value) || 0),
    extraSkillDirs,
    appSystemInstructions: el('setAppInstructions').value || '',
    relaxedToolHints: el('chkRelaxedToolHints').checked,
    defaultTunnelProvider: el('setDefaultTunnelProvider').value,
    tailscalePath: el('setTailscalePath').value.trim(),
    defaultApprovalMode: el('setDefaultMode').value,
    basePort: Number(el('setBasePort').value) || 3737,
    tunnelHealthIntervalSec: Math.max(0, Number(el('setHealthInterval').value) || 0),
    autoCheckpointSec: Math.max(0, Math.min(300, Number(el('setAutoCheckpointSec').value) ?? 60)),
    maxLogLines: Number(el('setMaxLogs').value) || 500,
    screenshotResolution: el('setScreenshotRes').value,
    enableBrowserTool: el('chkEnableBrowser').checked,
    browserAllowExternalUrls: el('chkAllowExternalUrls').checked,
    desktopNotificationsEnabled: el('chkDesktopNotifEnabled') ? el('chkDesktopNotifEnabled').checked : true,
    notifyInternalApprovals: el('chkNotifyInternalApprovals') ? el('chkNotifyInternalApprovals').checked : true,
    desktopNotificationSound: el('chkDesktopNotifSound') ? el('chkDesktopNotifSound').checked : true,
    desktopNotificationPreset: el('setDesktopNotifPreset') ? el('setDesktopNotifPreset').value : 'marimba',
    desktopNotificationDonePreset: el('setDesktopNotifDonePreset') ? el('setDesktopNotifDonePreset').value : 'cadence',
    desktopNotificationVolume: Math.min(100, Math.max(10, Number(el('setDesktopNotifVolume')?.value) || 85)),
    autoResumeOnBoot: el('chkAutoResume').checked,
    notifyLinkRegen: el('chkNotifyRegen').checked,
    weeklyRotationReminder: el('chkWeeklyRotationReminder') ? el('chkWeeklyRotationReminder').checked : true,
    lanControlEnabled: lanEnabled,
    lanControlPort: Math.min(65000, Math.max(1024, Number(el('setLanPort')?.value) || 3790)),
    minimizeToTray: el('chkMinimizeToTray').checked
  };
  const applyExisting = el('chkApplyModeExisting').checked;
  const updated = await window.latchApi.updateSettings(patch, applyExisting);
  state.settings = { ...state.settings, ...updated };
  el('settingsModal').classList.add('hidden');
  renderAll();
  const inst = getSelectedInstance();
  if (inst) refreshIntelForCurrentFilter(inst);
  showToast('Settings saved & applied live');
};

if (el('chkLanEnabled')) {
  el('chkLanEnabled').onchange = async () => {
    const enabled = Boolean(el('chkLanEnabled').checked);
    const port = Math.min(65000, Math.max(1024, Number(el('setLanPort')?.value) || 3790));
    if (enabled && !state.settings.hasLanPassword) {
      showToast('Set an Access Password below, then click "Set / Update Password"', 'info');
      el('setLanPassword')?.focus();
      return;
    }
    const updated = await window.latchApi.updateSettings({ lanControlEnabled: enabled, lanControlPort: port }, false);
    if (updated) state.settings = { ...state.settings, ...updated };
    await refreshLanStatusUI();
    showToast(enabled ? `LAN Mobile Control started on port :${port}` : 'LAN Mobile Control stopped', 'info');
  };
}
if (el('btnSaveLanPassword')) {
  el('btnSaveLanPassword').onclick = async () => {
    const pwd = el('setLanPassword')?.value || '';
    const conf = el('setLanPasswordConfirm')?.value || '';
    if (pwd.length < 4) { showToast('Password must be at least 4 characters', 'error'); return; }
    if (pwd !== conf) { showToast('Passwords do not match', 'error'); return; }
    try {
      const res = await window.latchApi.setLanPassword(pwd);
      if (res && res.settings) state.settings = { ...state.settings, ...res.settings };
      if (el('setLanPassword')) el('setLanPassword').value = '';
      if (el('setLanPasswordConfirm')) el('setLanPasswordConfirm').value = '';
      if (el('chkLanEnabled')?.checked) {
        const port = Math.min(65000, Math.max(1024, Number(el('setLanPort')?.value) || 3790));
        const updated = await window.latchApi.updateSettings({ lanControlEnabled: true, lanControlPort: port }, false);
        if (updated) state.settings = { ...state.settings, ...updated };
      }
      await refreshLanStatusUI();
      showToast(el('chkLanEnabled')?.checked ? 'LAN password saved & server started' : 'LAN password updated');
    } catch (err) {
      showToast(err.message || 'Failed to set password', 'error');
    }
  };
}
if (el('btnRefreshLanStatus')) {
  el('btnRefreshLanStatus').onclick = () => refreshLanStatusUI();
}
if (el('btnRevokeLanSessions')) {
  el('btnRevokeLanSessions').onclick = async () => {
    if (typeof window.latchApi.revokeLanSessions !== 'function') return;
    const res = await window.latchApi.revokeLanSessions();
    await refreshLanStatusUI();
    showToast(`Signed out ${res && res.revoked ? res.revoked : 0} device session(s)`, 'info');
  };
}

el('btnToggleRun').onclick = async () => {
  const inst = getSelectedInstance();
  if (!inst) return;
  const isRunning = inst.serverStatus !== 'stopped' || inst.tunnelStatus !== 'stopped';
  if (isRunning) await window.latchApi.stopInstance(inst.id);
  else await window.latchApi.startInstance(inst.id);
};
async function triggerRestartTunnel() {
  const inst = getSelectedInstance();
  if (!inst) return;
  el('resyncIcon').classList.add('spin');
  setTimeout(() => el('resyncIcon').classList.remove('spin'), 750);
  await window.latchApi.restartTunnel(inst.id);
  showToast(inst.tunnelProvider === 'tailscale' ? 'Re-syncing Tailscale Funnel…' : 'Refreshing Cloudflare tunnel…', 'info');
}
el('btnRestartTunnel').onclick = triggerRestartTunnel;

el('btnCopyHeader').onclick = () => copyMcpUrl(getSelectedInstance());
el('btnCopySummaryUrl').onclick = () => copyMcpUrl(getSelectedInstance());
el('btnCopyUrlBox').onclick = () => copyMcpUrl(getSelectedInstance());
el('btnToggleToken').onclick = () => { state.showToken = !state.showToken; const i = getSelectedInstance(); if (i) renderHeaderAndConnection(i); };
el('approvalModeSelect').onchange = async (e) => { const i = getSelectedInstance(); if (i) await window.latchApi.setApprovalMode(i.id, e.target.value); };
el('tunnelProviderSelect').onchange = async (e) => {
  const i = getSelectedInstance();
  if (!i) return;
  await window.latchApi.setTunnelProvider(i.id, e.target.value);
  showToast(`Tunnel provider switched to ${e.target.value === 'tailscale' ? 'Tailscale Funnel' : 'Cloudflare'}`);
};

async function refreshTailscaleStatusUI() {
  const box = el('tsStatusSummary');
  box.innerHTML = '<strong>Status:</strong> <span class="muted">Checking Tailscale…</span>';
  const st = await window.latchApi.checkTailscale();
  if (!st.installed) { box.innerHTML = `<strong>Status:</strong> <span style="color:var(--red)">Not Installed</span> — <span class="muted">${escapeHtml(st.error)}</span>`; return; }
  if (!st.connected) { box.innerHTML = `<strong>Status:</strong> <span style="color:var(--amber)">${escapeHtml(st.backendState)}</span> — <span class="muted">${escapeHtml(st.error)}</span>`; return; }
  const httpsText = st.httpsEnabled ? 'HTTPS Ready' : 'Enable HTTPS Certs in Admin → DNS';
  box.innerHTML = `<strong>Status:</strong> <span style="color:var(--green)">Connected</span> · <code>${escapeHtml(st.dnsName || 'no MagicDNS')}</code> · <span class="muted">${escapeHtml(httpsText)}</span>`;
}
function openTailscaleGuideModal() { el('tailscaleGuideModal').classList.remove('hidden'); refreshTailscaleStatusUI(); }
el('btnTailscaleGuide').onclick = openTailscaleGuideModal;
el('btnSettingsTailscaleGuide').onclick = openTailscaleGuideModal;
el('btnCheckTailscale').onclick = refreshTailscaleStatusUI;
el('btnGuideBrowseTs').onclick = async () => {
  const picked = await window.latchApi.pickTailscaleExe();
  if (!picked) return;
  await window.latchApi.updateSettings({ tailscalePath: picked }, false);
  el('setTailscalePath').value = picked;
  showToast('Tailscale CLI path saved');
  refreshTailscaleStatusUI();
};
el('btnBrowseTailscalePath').onclick = async () => { const picked = await window.latchApi.pickTailscaleExe(); if (picked) el('setTailscalePath').value = picked; };
el('btnClearTailscalePath').onclick = () => { el('setTailscalePath').value = ''; };
el('btnCloseTsGuide').onclick = () => el('tailscaleGuideModal').classList.add('hidden');
el('btnOpenTsDownload').onclick = () => window.latchApi.openExternal('https://tailscale.com/download');
el('btnOpenTsDns').onclick = () => window.latchApi.openExternal('https://login.tailscale.com/admin/dns');

async function copyChromeExtPathWithToast() {
  const info = lastChromeExtInfo || await refreshChromeExtensionUI(true);
  if (!info || !info.targetDir) {
    showToast('Extension folder path unavailable', 'error');
    return;
  }
  await window.latchApi.copyText(info.targetDir);
  showToast('Copied Chrome extension folder path');
}

async function openChromeExtFolder() {
  const info = lastChromeExtInfo || await refreshChromeExtensionUI(true);
  if (!info || !info.targetDir) {
    showToast('Extension folder not ready', 'error');
    return;
  }
  await window.latchApi.openFolder(info.targetDir);
}

if (el('btnCopyChromeExtPath')) el('btnCopyChromeExtPath').onclick = copyChromeExtPathWithToast;
if (el('btnGuideCopyChromeExt')) el('btnGuideCopyChromeExt').onclick = copyChromeExtPathWithToast;
if (el('btnOpenChromeExtFolder')) el('btnOpenChromeExtFolder').onclick = openChromeExtFolder;
if (el('btnGuideOpenChromeExtFolder')) el('btnGuideOpenChromeExtFolder').onclick = openChromeExtFolder;
if (el('btnOpenChromeExtSetup')) el('btnOpenChromeExtSetup').onclick = openChromeExtGuideModal;
if (el('btnGuideSyncChromeExt')) {
  el('btnGuideSyncChromeExt').onclick = async () => {
    const info = await refreshChromeExtensionUI(true);
    if (info && info.ok) {
      showToast(info.updated ? `Synced v${info.version} extension files` : `Extension v${info.version} is already up to date`);
    } else {
      showToast((info && info.error) || 'Extension sync failed', 'error');
    }
  };
}
if (el('btnCloseChromeExtGuide')) {
  el('btnCloseChromeExtGuide').onclick = () => el('chromeExtGuideModal')?.classList.add('hidden');
}

if (el('setDesktopNotifVolume')) {
  el('setDesktopNotifVolume').oninput = (e) => {
    const val = Math.min(100, Math.max(10, Number(e.target.value) || 85));
    if (el('setDesktopNotifVolumeVal')) el('setDesktopNotifVolumeVal').textContent = `${val}%`;
  };
}

async function triggerSettingsTestToast(kind) {
  if (typeof window.latchApi.testDesktopToast !== 'function') return;
  const volume = Math.min(100, Math.max(10, Number(el('setDesktopNotifVolume')?.value) || 85));
  const soundEnabled = el('chkDesktopNotifSound') ? el('chkDesktopNotifSound').checked : true;
  const soundPreset = kind === 'done'
    ? (el('setDesktopNotifDonePreset')?.value || 'cadence')
    : (el('setDesktopNotifPreset')?.value || 'marimba');
  await window.latchApi.testDesktopToast({
    kind,
    platform: kind === 'done' ? 'Gemini' : 'Latch',
    badge: kind === 'done' ? 'Finished' : 'Approval',
    title: kind === 'done' ? 'Response Finished Preview' : 'Approval Needed Preview',
    message: kind === 'done'
      ? 'This is how your Response Finished toast and sound will look and sound.'
      : 'This is how your Approval toast and sound will pop up for Gemini, Claude, ChatGPT, and internal Latch prompts.',
    soundPreset,
    volume,
    soundEnabled
  });
}

if (el('btnTestApprovalToast')) {
  el('btnTestApprovalToast').onclick = () => triggerSettingsTestToast('approval');
}
if (el('btnTestDoneToast')) {
  el('btnTestDoneToast').onclick = () => triggerSettingsTestToast('done');
}

function openRotateTailscaleConfirm() {
  openHistoryConfirmModal({
    mode: 'rotate-ts-host',
    title: 'Rotate Tailscale Hostname?',
    msg: 'Change this PC\'s Tailscale MagicDNS hostname to a new random generic name (e.g. latch-xxxxxx.tail….ts.net)? All Tailscale Funnel instances on this PC will re-sync to the new URL and AI chat connectors will need the updated MCP Endpoint URL.'
  });
}
if (el('btnRotateTailscaleHost')) el('btnRotateTailscaleHost').onclick = openRotateTailscaleConfirm;
if (el('btnGuideRotateTsHost')) el('btnGuideRotateTsHost').onclick = openRotateTailscaleConfirm;

// Weekly Security Rotation Reminder Popup
let activeRotationReminder = null;

async function checkRotationReminder() {
  if (typeof window.latchApi.getRotationReminder !== 'function') return;
  try {
    const info = await window.latchApi.getRotationReminder();
    if (!info || !info.due) return;
    activeRotationReminder = info;
    const dueList = el('rotationDueList');
    if (dueList) {
      if (Array.isArray(info.dueInstances) && info.dueInstances.length) {
        dueList.innerHTML = info.dueInstances.map((d) => `
          <div class="ag-row" style="padding: 8px 10px; border: 1px solid var(--border); border-radius: 8px; background: var(--surface-2);">
            <strong style="font-size:12.5px;">${escapeHtml(d.name)}</strong>
            <span class="muted mono" style="font-size:11px;">Token age: ${d.ageDays}d</span>
          </div>
        `).join('');
      } else {
        dueList.innerHTML = '';
      }
    }
    const tsRow = el('rotateTailscaleRow');
    const tsSub = el('rotateTailscaleSub');
    const chkTokens = el('chkRotateTokensNow');
    const chkTs = el('chkRotateTailscaleNow');
    if (chkTokens) chkTokens.checked = (info.dueInstances && info.dueInstances.length > 0) || !info.hasTailscale;
    if (tsRow) tsRow.classList.toggle('hidden', !info.hasTailscale);
    if (chkTs) chkTs.checked = false;
    if (tsSub && info.hasTailscale) {
      const curDom = info.tailscaleDnsName ? `Current: ${info.tailscaleDnsName} (${info.tailscaleDomainAgeDays}d old). ` : '';
      tsSub.innerHTML = `${escapeHtml(curDom)}Changes this machine's prefix to a fresh random <code>latch-xxxxxx</code> name (the <code>.tail….ts.net</code> suffix stays fixed unless changed in Tailscale Admin).`;
    }
    el('rotationReminderModal')?.classList.remove('hidden');
  } catch (e) {}
}

if (el('btnSnoozeRotationReminder')) {
  el('btnSnoozeRotationReminder').onclick = async () => {
    el('rotationReminderModal').classList.add('hidden');
    if (typeof window.latchApi.snoozeRotationReminder === 'function') {
      await window.latchApi.snoozeRotationReminder(false);
    }
    showToast('Reminder snoozed for 7 days', 'info');
  };
}
if (el('btnDisableRotationReminder')) {
  el('btnDisableRotationReminder').onclick = async () => {
    el('rotationReminderModal').classList.add('hidden');
    if (typeof window.latchApi.snoozeRotationReminder === 'function') {
      const updated = await window.latchApi.snoozeRotationReminder(true);
      if (updated) state.settings = { ...state.settings, ...updated };
    }
    showToast('Weekly rotation reminder disabled (re-enable anytime in Settings)', 'info');
  };
}
if (el('btnDoRotationNow')) {
  el('btnDoRotationNow').onclick = async () => {
    const rotateTokens = Boolean(el('chkRotateTokensNow')?.checked);
    const rotateTailscale = Boolean(el('chkRotateTailscaleNow')?.checked && !el('rotateTailscaleRow')?.classList.contains('hidden'));
    if (!rotateTokens && !rotateTailscale) {
      showToast('Select at least one item to rotate, or click Remind in 7 Days', 'info');
      return;
    }
    const btn = el('btnDoRotationNow');
    btn.disabled = true;
    btn.textContent = 'Rotating…';
    try {
      const dueIds = activeRotationReminder && Array.isArray(activeRotationReminder.dueInstances) && activeRotationReminder.dueInstances.length
        ? activeRotationReminder.dueInstances.map((d) => d.id)
        : [];
      const res = await window.latchApi.performRotation({
        instanceIds: dueIds,
        rotateTokens,
        rotateTailscale
      });
      el('rotationReminderModal').classList.add('hidden');
      if (res && Array.isArray(res.instances)) {
        state.instances = res.instances;
        renderAll();
      }
      const selected = getSelectedInstance();
      if (selected && selected.mcpUrl) {
        await window.latchApi.copyText(selected.mcpUrl);
      }
      if (res && res.tailscale && !res.tailscale.ok) {
        showToast(`Tokens rotated, but Tailscale hostname failed: ${res.tailscale.error}`, 'error');
      } else {
        const parts = [];
        if (rotateTokens) parts.push(`${(res && res.rotatedTokens && res.rotatedTokens.length) || 1} token(s)`);
        if (rotateTailscale && res && res.tailscale && res.tailscale.dnsName) parts.push(`Tailscale → ${res.tailscale.dnsName}`);
        showToast(`Rotated ${parts.join(' & ')} — updated MCP URL copied!`);
      }
    } catch (err) {
      showToast(`Rotation failed: ${err.message}`, 'error');
    } finally {
      btn.disabled = false;
      btn.textContent = 'Rotate Selected Now';
    }
  };
}

el('btnCmdLogClose').onclick = () => { state.activeCmdLog = null; el('cmdLogModal').classList.add('hidden'); };
el('btnCmdLogCopy').onclick = async () => {
  if (!state.activeCmdLog) return;
  const inst = state.instances.find((i) => i.id === state.activeCmdLog.instId);
  const cmd = inst && inst.commands.find((c) => c.id === state.activeCmdLog.cmdId);
  if (cmd) {
    await ensureFullCommandOutput(inst.id, cmd);
    await window.latchApi.copyText(formatCommandLogText(cmd, inst.id));
    showToast('Copied command log');
  }
};
el('btnCmdLogStop').onclick = async () => { if (state.activeCmdLog) { await window.latchApi.stopCommand(state.activeCmdLog.instId, state.activeCmdLog.cmdId); showToast('Stop signal sent', 'info'); } };

if (el('btnClearExitedCommands')) {
  el('btnClearExitedCommands').onclick = async () => {
    const inst = getSelectedInstance();
    if (!inst) return;
    const folderArg = state.folderFilter && state.folderFilter !== 'all' ? state.folderFilter : '';
    const removed = await window.latchApi.clearExitedCommands(inst.id, folderArg);
    if (removed > 0) {
      for (const key of Array.from(state.cmdFullOutputCache.keys())) {
        if (!key.startsWith(`${inst.id}::`)) continue;
        const cmdId = key.slice(inst.id.length + 2);
        const match = (inst.commands || []).find((c) => c.id === cmdId);
        if (!match || (match.status !== 'running' && commandMatchesFolderFilter(inst, match, state.folderFilter))) {
          state.cmdFullOutputCache.delete(key);
        }
      }
      showToast(`Cleared ${removed} exited command${removed === 1 ? '' : 's'}`, 'info');
    }
  };
}

if (el('btnClearAllExitedCommands')) {
  el('btnClearAllExitedCommands').onclick = async () => {
    const inst = getSelectedInstance();
    if (!inst) return;
    const removed = await window.latchApi.clearExitedCommands(inst.id);
    if (removed > 0) {
      for (const key of Array.from(state.cmdFullOutputCache.keys())) {
        if (!key.startsWith(`${inst.id}::`)) continue;
        const cmdId = key.slice(inst.id.length + 2);
        const match = (inst.commands || []).find((c) => c.id === cmdId);
        if (!match || match.status !== 'running') {
          state.cmdFullOutputCache.delete(key);
        }
      }
      showToast(`Cleared ${removed} exited command${removed === 1 ? '' : 's'} across instance`, 'info');
    }
  };
}

el('btnCopyAllLogs').onclick = async () => {
  const inst = getSelectedInstance();
  if (!inst || !inst.logs.length) return;
  await window.latchApi.copyText(inst.logs.map((l) => `[${formatTime(l.ts)}] [${l.source.toUpperCase()}] ${l.message}`).join('\n'));
  showToast('Copied all logs');
};
el('btnClearLogs').onclick = async () => { const i = getSelectedInstance(); if (i) await window.latchApi.clearLogs(i.id); };

el('btnCancelDelete').onclick = () => { state.pendingDeleteId = null; el('deleteModal').classList.add('hidden'); };
el('btnConfirmDelete').onclick = async () => {
  const id = state.pendingDeleteId;
  state.pendingDeleteId = null;
  el('deleteModal').classList.add('hidden');
  if (!id) return;
  await window.latchApi.deleteInstance(id);
  state.instances = state.instances.filter((i) => i.id !== id);
  if (state.selectedId === id) {
    state.selectedId = state.instances[0]?.id || null;
    state.folderFilter = state.instances[0]?.projectDir || 'all';
  }
  state.archived = await window.latchApi.listArchivedConversations();
  renderAll();
  showToast('Instance deleted — conversations archived', 'info');
};

el('btnClearHistory').onclick = () => {
  const inst = getSelectedInstance();
  if (!inst || !inst.history.length) return;
  openHistoryConfirmModal({ mode: 'clear', instId: inst.id, title: 'Clear Unassigned File Activity?', msg: `Delete all ${inst.history.length} unassigned file change records?` });
};

el('btnCancelHistoryConfirm').onclick = () => { state.pendingHistoryAction = null; el('historyConfirmModal').classList.add('hidden'); };
el('btnDoHistoryConfirm').onclick = async () => {
  const act = state.pendingHistoryAction;
  state.pendingHistoryAction = null;
  el('historyConfirmModal').classList.add('hidden');
  if (!act) return;
  if (act.mode === 'clear') {
    await window.latchApi.clearHistory(act.instId);
    showToast('Cleared file activity', 'info');
  } else if (act.mode === 'rollback-conv') {
    const res = await window.latchApi.rollbackConversation(act.instId, act.convId, act.toStepIndex || 0);
    showToast(res && res.ok ? `Rolled back ${res.revertedCount} step(s)` : `Rollback failed: ${(res && res.error) || 'Unknown error'}`, res && res.ok ? 'success' : 'error');
  } else if (act.mode === 'delete-cp') {
    await window.latchApi.deleteCheckpoint(act.instId, act.folderPath, act.checkpointId);
    if (state.rightPreview && state.rightPreview.id === act.checkpointId) state.rightPreview = null;
    renderRightSidebar();
    showToast('Deleted checkpoint', 'info');
  } else if (act.mode === 'delete-archive') {
    await window.latchApi.deleteArchivedConversation(act.archiveId);
    state.selectedArchived.delete(act.archiveId);
    state.archived = await window.latchApi.listArchivedConversations();
    renderAll();
    showToast('Archived conversation removed', 'info');
  } else if (act.mode === 'bulk-delete-conv') {
    const res = await window.latchApi.bulkDeleteConversations(act.instId, act.convIds, act.checkpointRefs);
    clearConvSelections(true);
    showToast(`Deleted ${(res.deletedConvs || 0) + (res.deletedCps || 0)} item(s)`, 'info');
  } else if (act.mode === 'bulk-delete-intel') {
    const res = await window.latchApi.bulkDeleteInstructions(act.instId, act.instructionIds);
    clearIntelSelections(true);
    renderIntelTab();
    showToast(`Deleted ${res.deleted || 0} instruction(s)`, 'info');
  } else if (act.mode === 'bulk-delete-archive') {
    const res = await window.latchApi.bulkDeleteArchived(act.archiveIds);
    clearArchiveSelections(true);
    state.archived = await window.latchApi.listArchivedConversations();
    renderAll();
    showToast(`Deleted ${res.deleted || 0} archived item(s)`, 'info');
  } else if (act.mode === 'regen-token') {
    const updated = await window.latchApi.regenerateAuthToken(act.instId);
    if (updated && updated.mcpUrl) {
      await window.latchApi.copyText(updated.mcpUrl);
      showToast('Auth token regenerated & new MCP URL copied');
    } else {
      showToast('Auth token regenerated');
    }
  } else if (act.mode === 'rotate-ts-host') {
    showToast('Rotating Tailscale hostname…', 'info');
    const res = await window.latchApi.rotateTailscaleHostname('');
    if (res && res.ok) {
      const sel = getSelectedInstance();
      if (sel && sel.mcpUrl) await window.latchApi.copyText(sel.mcpUrl);
      showToast(`Tailscale hostname rotated to ${res.dnsName || res.hostname} — MCP URL copied`);
      if (!el('tailscaleGuideModal').classList.contains('hidden')) refreshTailscaleStatusUI();
    } else {
      showToast(`Tailscale rotation failed: ${(res && res.error) || 'Unknown error'}`, 'error');
    }
  } else if (act.mode === 'system-power') {
    if (typeof window.latchApi.systemPower !== 'function') return;
    try {
      const res = await window.latchApi.systemPower(act.action);
      if (res && res.ok) {
        showToast(`${res.label || 'Power action'} scheduled…`, 'info');
      } else {
        showToast(`Power action failed: ${(res && res.error) || 'Unknown error'}`, 'error');
      }
    } catch (err) {
      showToast(`Power action failed: ${err.message}`, 'error');
    }
  }
};

// Host PC Power Controls modal (Desktop app only — never exposed via MCP)
function confirmDesktopPowerAction(action, title, msg) {
  el('powerModal')?.classList.add('hidden');
  openHistoryConfirmModal({ mode: 'system-power', action, title, msg });
}
if (el('btnOpenPower')) {
  el('btnOpenPower').onclick = () => el('powerModal')?.classList.remove('hidden');
}
if (el('btnClosePowerModal')) {
  el('btnClosePowerModal').onclick = () => el('powerModal')?.classList.add('hidden');
}
if (el('btnPowerSleep')) {
  el('btnPowerSleep').onclick = () => confirmDesktopPowerAction(
    'sleep',
    'Sleep This PC?',
    'Put this computer to sleep now? Active MCP servers and LAN access will pause until the PC wakes up.'
  );
}
if (el('btnPowerHibernate')) {
  el('btnPowerHibernate').onclick = () => confirmDesktopPowerAction(
    'hibernate',
    'Hibernate This PC?',
    'Save the current session to disk and hibernate this computer now?'
  );
}
if (el('btnPowerShutdown')) {
  el('btnPowerShutdown').onclick = () => confirmDesktopPowerAction(
    'shutdown',
    'Shut Down This PC?',
    'Shut down this computer in 3 seconds? Make sure any unsaved work is saved first.'
  );
}

el('btnCloseRegen').onclick = () => { state.regenNotifications = []; el('regenModal').classList.add('hidden'); };

document.querySelectorAll('.tab-btn').forEach((btn) => {
  btn.onclick = () => {
    state.activeTab = btn.dataset.tab;
    syncTabButtons();
    const i = getSelectedInstance();
    if (i) {
      renderActiveTabPanel(i);
      if (state.activeTab === 'intel') {
        refreshIntelForCurrentFilter(i);
      }
    }
  };
});

document.querySelectorAll('.filter-btn').forEach((btn) => {
  btn.onclick = () => {
    state.logFilter = btn.dataset.filter;
    document.querySelectorAll('.filter-btn').forEach((b) => b.classList.toggle('active', b === btn));
    const inst = getSelectedInstance();
    if (inst) renderLogsTab(inst);
  };
});

// External MCPs Hub
let extMcpsCache = [];
let extOAuthStatuses = {};
let editingExtIndex = -1;
const EXT_PRESETS = {
  tripo: { name: 'Tripo Studio', id: 'tripo', transport: 'http', mode: 'proxy', authType: 'oauth', url: 'https://msapi.tripo3d.ai/mcp', apiKey: '', oauthClientId: '', oauthClientSecret: '', oauthScope: '', timeoutSec: 180 },
  'remote-http': { name: 'Remote HTTP MCP', id: 'remote_mcp', transport: 'http', mode: 'proxy', authType: 'bearer', url: 'https://example.com/mcp', apiKey: '', oauthClientId: '', oauthClientSecret: '', oauthScope: '', timeoutSec: 120 },
  llamacpp: { name: 'llama.cpp Server', id: 'llamacpp', transport: 'openai-http', mode: 'direct', authType: 'none', url: 'http://127.0.0.1:8080/v1', model: '', apiKey: '', timeoutSec: 120 },
  unsloth: { name: 'Unsloth / Strata Engine', id: 'local_llm', transport: 'openai-http', mode: 'direct', authType: 'none', url: 'http://127.0.0.1:8000/v1', model: '', apiKey: '', timeoutSec: 120 },
  ollama: { name: 'Ollama Local', id: 'ollama', transport: 'openai-http', mode: 'direct', authType: 'none', url: 'http://127.0.0.1:11434/v1', model: '', apiKey: '', timeoutSec: 120 },
  blender: { name: 'Blender MCP', id: 'blender', transport: 'stdio', mode: 'direct', authType: 'none', command: 'uvx', args: ['blender-mcp'], timeoutSec: 120 },
  'custom-stdio': { name: 'Local Stdio MCP', id: 'custom_mcp', transport: 'stdio', mode: 'direct', authType: 'none', command: 'node', args: [], timeoutSec: 120 }
};

async function refreshExtOAuthStatuses() {
  const oauthUrls = extMcpsCache
    .filter((c) => c.transport === 'http' && c.authType === 'oauth' && c.url)
    .map((c) => c.url);
  if (!oauthUrls.length || !window.latchApi.getExternalMcpOAuthStatuses) {
    extOAuthStatuses = {};
    return;
  }
  try {
    extOAuthStatuses = await window.latchApi.getExternalMcpOAuthStatuses(oauthUrls) || {};
  } catch (e) {
    extOAuthStatuses = {};
  }
}

async function refreshEditorOAuthStatus() {
  const url = el('extUrl').value.trim();
  const statusEl = el('extOAuthStatusText');
  const discBtn = el('btnDisconnectExtOAuth');
  const authBtn = el('btnAuthExtOAuth');
  if (!url || !window.latchApi.getExternalMcpOAuthStatus) {
    statusEl.textContent = 'Enter the MCP Server URL, then click Authorize to sign in via your browser.';
    discBtn.classList.add('hidden');
    authBtn.textContent = 'Authorize (Browser Sign-In)';
    return;
  }
  try {
    const st = await window.latchApi.getExternalMcpOAuthStatus(url);
    if (st && st.authorized) {
      statusEl.textContent = st.hasRefreshToken
        ? 'Authorized — token saved locally with automatic refresh.'
        : 'Authorized — token saved locally.';
      discBtn.classList.remove('hidden');
      authBtn.textContent = 'Re-Authorize';
    } else if (st && st.expired) {
      statusEl.textContent = 'Session expired. Click Authorize to sign in again.';
      discBtn.classList.remove('hidden');
      authBtn.textContent = 'Authorize (Browser Sign-In)';
    } else {
      statusEl.textContent = 'Not signed in yet. Click Authorize to sign in via your browser.';
      discBtn.classList.add('hidden');
      authBtn.textContent = 'Authorize (Browser Sign-In)';
    }
  } catch (e) {
    statusEl.textContent = 'Not signed in yet.';
    discBtn.classList.add('hidden');
  }
}

function formatExtKeyValueLines(obj, sep = '=') {
  if (!obj || typeof obj !== 'object' || Array.isArray(obj)) return '';
  return Object.entries(obj)
    .filter(([k]) => String(k || '').trim())
    .map(([k, v]) => `${String(k).trim()}${sep}${v === undefined || v === null ? '' : String(v)}`)
    .join('\n');
}

function parseExtKeyValueLines(raw, sep = '=') {
  const out = {};
  for (const line of String(raw || '').split(/\r?\n/)) {
    const trimmed = line.trim();
    if (!trimmed || trimmed.startsWith('#')) continue;
    const idx = trimmed.indexOf(sep);
    if (idx <= 0) continue;
    const key = trimmed.slice(0, idx).trim();
    const val = trimmed.slice(idx + sep.length).trim();
    if (key) out[key] = val;
  }
  return out;
}

function syncExtTransportFields() {
  const tr = el('extTransport').value;
  const authType = el('extAuthType').value;
  const isStdio = tr === 'stdio';
  const isOpenAi = tr === 'openai-http';
  const isHttpOAuth = tr === 'http' && authType === 'oauth';
  const isHttpHeaderAuth = tr === 'http' && authType === 'header';
  const showApiKey = isOpenAi || (tr === 'http' && (authType === 'bearer' || authType === 'header'));

  el('extHttpFields').classList.toggle('hidden', isStdio);
  el('extStdioFields').classList.toggle('hidden', !isStdio);
  el('extModelRow').classList.toggle('hidden', !isOpenAi);
  el('extAuthTypeRow').classList.toggle('hidden', isStdio || isOpenAi);
  el('extApiKeyHeaderRow').classList.toggle('hidden', !isHttpHeaderAuth);
  el('extApiKeyRow').classList.toggle('hidden', !showApiKey);
  if (el('extApiKeyLabel')) {
    el('extApiKeyLabel').textContent = isHttpHeaderAuth ? 'API Key Value' : 'API Key / Bearer Token';
  }
  el('extOAuthBox').classList.toggle('hidden', !isHttpOAuth);
  if (isHttpOAuth) {
    refreshEditorOAuthStatus();
  }
}

function readExtEditorConfig() {
  const transport = el('extTransport').value;
  const rawAuth = el('extAuthType').value;
  const apiKey = el('extApiKey').value.trim();
  const authType = transport === 'http'
    ? (['none', 'bearer', 'header', 'oauth'].includes(rawAuth) ? rawAuth : 'none')
    : (apiKey ? 'bearer' : 'none');
  const apiKeyHeader = el('extApiKeyHeader').value.trim() || 'X-API-Key';
  const headers = transport === 'stdio' ? {} : parseExtKeyValueLines(el('extHeaders').value, ':');
  const env = transport === 'stdio' ? parseExtKeyValueLines(el('extEnv').value, '=') : {};
  return {
    name: el('extName').value.trim() || el('extId').value.trim() || 'External MCP',
    id: el('extId').value.trim() || el('extName').value.trim() || 'mcp',
    transport,
    mode: el('extMode').value === 'proxy' ? 'proxy' : 'direct',
    enabled: editingExtIndex >= 0 ? extMcpsCache[editingExtIndex].enabled !== false : true,
    url: el('extUrl').value.trim(),
    authType,
    model: el('extModel').value.trim(),
    apiKey: authType === 'oauth' || (transport === 'http' && authType === 'none') ? '' : apiKey,
    apiKeyHeader,
    headers,
    env,
    oauthClientId: el('extOAuthClientId').value.trim(),
    oauthClientSecret: el('extOAuthClientSecret').value.trim(),
    oauthScope: el('extOAuthScope').value.trim(),
    timeoutSec: Math.max(5, Math.min(600, Number(el('extTimeout').value) || 120)),
    command: el('extCommand').value.trim(),
    args: el('extArgs').value.trim()
  };
}
function openExtEditor(cfg, index = -1) {
  editingExtIndex = index;
  el('extMcpEditorTitle').textContent = index >= 0 ? `Edit Connector: ${cfg.name}` : `Add Connector: ${cfg.name || 'New'}`;
  el('extName').value = cfg.name || '';
  el('extId').value = cfg.id || '';
  el('extTransport').value = cfg.transport || 'http';
  el('extMode').value = cfg.mode === 'proxy' ? 'proxy' : 'direct';
  el('extUrl').value = cfg.url || '';
  el('extAuthType').value = cfg.authType || (cfg.apiKey ? 'bearer' : 'none');
  el('extModel').value = cfg.model || '';
  el('extApiKeyHeader').value = cfg.apiKeyHeader || 'X-API-Key';
  el('extApiKey').value = cfg.apiKey || '';
  const headersText = formatExtKeyValueLines(cfg.headers, ': ');
  el('extHeaders').value = headersText;
  if (el('extHeadersDetails')) el('extHeadersDetails').open = Boolean(headersText);
  el('extOAuthClientId').value = cfg.oauthClientId || '';
  el('extOAuthClientSecret').value = cfg.oauthClientSecret || '';
  el('extOAuthScope').value = cfg.oauthScope || '';
  el('extTimeout').value = cfg.timeoutSec || 120;
  el('extCommand').value = cfg.command || '';
  el('extArgs').value = Array.isArray(cfg.args) ? cfg.args.join(' ') : (cfg.args || '');
  el('extEnv').value = formatExtKeyValueLines(cfg.env, '=');
  el('extMcpTestStatus').className = 'ext-test-status hidden';
  syncExtTransportFields();
  el('extMcpEditor').classList.remove('hidden');
  el('extMcpEditor').scrollIntoView({ behavior: 'smooth', block: 'nearest' });
}
function renderExtMcpList() {
  const listEl = el('extMcpList');
  listEl.innerHTML = '';
  if (!extMcpsCache.length) {
    listEl.innerHTML = '<div class="empty-inline">No external MCPs or local LLMs configured yet.</div>';
    return;
  }
  const ordered = extMcpsCache
    .map((cfg, idx) => ({ cfg, idx, isEnabled: cfg.enabled !== false }))
    .sort((a, b) => (a.isEnabled === b.isEnabled ? a.idx - b.idx : (a.isEnabled ? -1 : 1)));
  const enabledCount = ordered.filter((item) => item.isEnabled).length;
  const disabledCount = ordered.length - enabledCount;
  const showGroupLabels = enabledCount > 0 && disabledCount > 0;
  let lastGroup = null;

  ordered.forEach(({ cfg, idx, isEnabled }) => {
    const groupKey = isEnabled ? 'enabled' : 'disabled';
    if (showGroupLabels && groupKey !== lastGroup) {
      const lbl = document.createElement('div');
      lbl.className = `ext-group-label${isEnabled ? ' is-on' : ''}`;
      lbl.textContent = isEnabled ? `Enabled (${enabledCount})` : `Disabled (${disabledCount})`;
      listEl.appendChild(lbl);
      lastGroup = groupKey;
    }

    const row = document.createElement('div');
    row.className = `list-row ext-mcp-row ${isEnabled ? 'is-enabled' : 'is-disabled'}`;
    const targetDesc = cfg.transport === 'stdio' ? `${cfg.command} ${(cfg.args || []).join(' ')}`.trim() : (cfg.url || '(no URL)');
    const statusPill = isEnabled
      ? '<span class="ext-status-pill on"><span class="ext-status-dot"></span>Enabled</span>'
      : '<span class="ext-status-pill off"><span class="ext-status-dot"></span>Disabled</span>';
    let authBadge = '';
    if (cfg.transport === 'http' && cfg.authType === 'oauth') {
      const st = extOAuthStatuses[cfg.url];
      authBadge = st && st.authorized
        ? '<span class="badge badge-ok">OAuth Connected</span>'
        : '<span class="badge badge-warn">OAuth Sign-In Needed</span>';
    } else if (cfg.transport === 'http' && cfg.authType === 'header' && cfg.apiKey) {
      authBadge = `<span class="badge">${escapeHtml(cfg.apiKeyHeader || 'X-API-Key')}</span>`;
    } else if (cfg.apiKey) {
      authBadge = '<span class="badge">API Key</span>';
    }
    const extraHeaderCount = cfg.headers && typeof cfg.headers === 'object' ? Object.keys(cfg.headers).length : 0;
    if (cfg.transport !== 'stdio' && extraHeaderCount > 0) {
      authBadge += `<span class="badge">+${extraHeaderCount} Header${extraHeaderCount === 1 ? '' : 's'}</span>`;
    }
    const envCount = cfg.env && typeof cfg.env === 'object' ? Object.keys(cfg.env).length : 0;
    if (cfg.transport === 'stdio' && envCount > 0) {
      authBadge += `<span class="badge">${envCount} Env</span>`;
    }
    row.innerHTML = `
      <div class="list-row-main">
        <div class="list-row-title">${statusPill}<strong>${escapeHtml(cfg.name)}</strong><span class="badge">${escapeHtml(cfg.id)}</span><span class="badge">${escapeHtml(cfg.transport)}</span><span class="badge">${escapeHtml(cfg.mode || 'direct')}</span>${authBadge}</div>
        <div class="list-row-sub">${escapeHtml(targetDesc)}</div>
      </div>
      <div class="list-row-actions">
        <button type="button" role="switch" aria-checked="${isEnabled ? 'true' : 'false'}" class="ext-switch act-tog${isEnabled ? ' on' : ''}" title="${isEnabled ? 'Disable connector' : 'Enable connector'}"></button>
        <button class="btn btn-secondary btn-xs act-ed">Edit</button>
        <button class="btn btn-danger-outline btn-xs act-rm">Remove</button>
      </div>
    `;
    row.querySelector('.act-tog').onclick = async () => {
      const nextEnabled = !isEnabled;
      extMcpsCache[idx].enabled = nextEnabled;
      const u = await window.latchApi.updateSettings({ externalMcps: extMcpsCache });
      extMcpsCache = u.externalMcps || [];
      await refreshExtOAuthStatuses();
      renderExtMcpList();
      showToast(`${nextEnabled ? 'Enabled' : 'Disabled'} ${cfg.name}`, 'info');
    };
    row.querySelector('.act-ed').onclick = () => openExtEditor(cfg, idx);
    row.querySelector('.act-rm').onclick = async () => {
      extMcpsCache.splice(idx, 1);
      if (editingExtIndex === idx) {
        el('extMcpEditor').classList.add('hidden');
        editingExtIndex = -1;
      } else if (editingExtIndex > idx) {
        editingExtIndex--;
      }
      const u = await window.latchApi.updateSettings({ externalMcps: extMcpsCache });
      extMcpsCache = u.externalMcps || [];
      await refreshExtOAuthStatuses();
      renderExtMcpList();
      showToast(`Removed ${cfg.name}`, 'info');
    };
    listEl.appendChild(row);
  });
}
el('btnOpenExternalMcps').onclick = async () => {
  const s = await window.latchApi.getSettings();
  extMcpsCache = Array.isArray(s.externalMcps) ? s.externalMcps.map((x) => ({ ...x })) : [];
  el('extMcpEditor').classList.add('hidden');
  await refreshExtOAuthStatuses();
  renderExtMcpList();
  el('externalMcpsModal').classList.remove('hidden');
};
el('btnCloseExtMcps').onclick = () => el('externalMcpsModal').classList.add('hidden');
el('extTransport').onchange = syncExtTransportFields;
el('extAuthType').onchange = syncExtTransportFields;
el('extUrl').onblur = () => {
  if (el('extTransport').value === 'http' && el('extAuthType').value === 'oauth') {
    refreshEditorOAuthStatus();
  }
};
document.querySelectorAll('.ext-preset-btn').forEach((btn) => { btn.onclick = () => { const p = EXT_PRESETS[btn.dataset.preset]; if (p) openExtEditor({ ...p }, -1); }; });
el('btnCancelExtEdit').onclick = () => { el('extMcpEditor').classList.add('hidden'); editingExtIndex = -1; };
el('btnAuthExtOAuth').onclick = async () => {
  const btn = el('btnAuthExtOAuth');
  const st = el('extMcpTestStatus');
  const cfg = readExtEditorConfig();
  if (!cfg.url) {
    st.className = 'ext-test-status err';
    st.textContent = 'Enter a Server URL before authorizing.';
    st.classList.remove('hidden');
    return;
  }
  btn.disabled = true;
  const origLabel = btn.textContent;
  btn.textContent = 'Waiting for browser sign-in…';
  st.className = 'ext-test-status';
  st.textContent = 'Opening browser for OAuth 2.0 sign-in… Complete authorization in your browser to continue.';
  st.classList.remove('hidden');
  try {
    const res = await window.latchApi.authorizeExternalMcp(cfg);
    await refreshEditorOAuthStatus();
    await refreshExtOAuthStatuses();
    renderExtMcpList();
    if (res && res.ok) {
      st.textContent = 'Authorized! Testing MCP connection…';
      const testRes = await window.latchApi.testExternalMcp(cfg);
      if (testRes && testRes.ok) {
        st.className = 'ext-test-status ok';
        st.textContent = `Authorized & connected! Tools (${(testRes.tools || []).length}): ${(testRes.tools || []).map((t) => t.name).join(', ') || 'none'}`;
      } else {
        st.className = 'ext-test-status ok';
        st.textContent = `Authorized!${testRes && testRes.error ? ' (Test note: ' + testRes.error + ')' : ''}`;
      }
      showToast(`Authorized ${cfg.name}`);
    } else {
      st.className = 'ext-test-status err';
      st.textContent = `Authorization failed: ${(res && res.error) || 'Unknown error'}`;
    }
  } catch (err) {
    st.className = 'ext-test-status err';
    st.textContent = `Authorization failed: ${err.message || err}`;
  } finally {
    btn.disabled = false;
    if (btn.textContent === 'Waiting for browser sign-in…') btn.textContent = origLabel;
    await refreshEditorOAuthStatus();
  }
};
el('btnDisconnectExtOAuth').onclick = async () => {
  const url = el('extUrl').value.trim();
  if (!url) return;
  await window.latchApi.disconnectExternalMcpOAuth(url);
  await refreshEditorOAuthStatus();
  await refreshExtOAuthStatuses();
  renderExtMcpList();
  const st = el('extMcpTestStatus');
  st.className = 'ext-test-status';
  st.textContent = 'Disconnected OAuth session. Local token removed.';
  st.classList.remove('hidden');
  showToast('Disconnected OAuth session', 'info');
};
el('btnTestExtMcp').onclick = async () => {
  const st = el('extMcpTestStatus');
  st.className = 'ext-test-status';
  st.textContent = 'Testing connection…';
  st.classList.remove('hidden');
  const res = await window.latchApi.testExternalMcp(readExtEditorConfig());
  if (res && res.ok) {
    st.className = 'ext-test-status ok';
    st.textContent = `Connected! Tools (${(res.tools || []).length}): ${(res.tools || []).map((t) => t.name).join(', ') || 'none'}`;
  } else {
    st.className = 'ext-test-status err';
    st.textContent = `Connection failed: ${(res && res.error) || 'Unknown error'}`;
  }
};
el('btnSaveExtEdit').onclick = async () => {
  const cfg = readExtEditorConfig();
  if (editingExtIndex >= 0) extMcpsCache[editingExtIndex] = cfg;
  else extMcpsCache.push(cfg);
  const u = await window.latchApi.updateSettings({ externalMcps: extMcpsCache });
  extMcpsCache = u.externalMcps || [];
  el('extMcpEditor').classList.add('hidden');
  editingExtIndex = -1;
  await refreshExtOAuthStatuses();
  renderExtMcpList();
  showToast(`Saved ${cfg.name}`);
};

// Keyboard shortcuts & dismiss
document.addEventListener('click', closeAllDropdowns);
window.addEventListener('resize', closeAllDropdowns);
window.addEventListener('scroll', (e) => {
  const t = e.target;
  if (t && t.closest && t.closest('#folderContextMenu')) return;
  if (t && t.id && (t.id === 'logsConsole' || t.id === 'cmdLogContent')) return;
  if (t && t.classList && t.classList.contains('logs-console')) return;
  closeAllDropdowns();
}, true);
document.addEventListener('keydown', (e) => {
  if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'b') {
    e.preventDefault();
    toggleLeftSidebar();
  } else if ((e.ctrlKey || e.metaKey) && e.key === '\\') {
    e.preventDefault();
    toggleRightSidebar();
  } else if (e.key === 'Escape') {
    closeAllDropdowns();
    ['createInstanceModal', 'renameInstanceModal', 'instInstructionModal', 'ruleEditorModal', 'convModal', 'deleteModal', 'historyConfirmModal', 'settingsModal', 'tailscaleGuideModal', 'chromeExtGuideModal', 'cmdLogModal', 'externalMcpsModal', 'rotationReminderModal', 'powerModal'].forEach((id) => {
      el(id)?.classList.add('hidden');
    });
  }
});

// IPC Subscriptions & Boot
window.latchApi.onInstanceUpdated((updated) => {
  const idx = state.instances.findIndex((i) => i.id === updated.id);
  if (idx === -1) state.instances.push(updated);
  else state.instances[idx] = updated;
  if (updated.id === state.selectedId && state.folderFilter !== 'all') {
    const stillExists = (updated.folders || [updated.projectDir]).some((f) => f.toLowerCase() === state.folderFilter.toLowerCase());
    if (!stillExists) {
      state.folderFilter = 'all';
      refreshIntelForCurrentFilter(updated);
    }
  }
  scheduleRenderAll();
});

if (typeof window.latchApi.onCommandOutput === 'function') {
  window.latchApi.onCommandOutput(({ instanceId, cmdId, chunk }) => {
    if (!chunk) return;
    const key = `${instanceId}::${cmdId}`;
    const inst = state.instances.find((i) => i.id === instanceId);
    const cmd = inst && Array.isArray(inst.commands) ? inst.commands.find((c) => c.id === cmdId) : null;
    if (cmd) {
      cmd.output = ((cmd.output || '') + String(chunk)).slice(-60000);
    }
    if (state.cmdFullOutputCache.has(key)) {
      const merged = ((state.cmdFullOutputCache.get(key) || '') + String(chunk)).slice(-60000);
      state.cmdFullOutputCache.set(key, merged);
    }
    if (state.activeCmdLog && state.activeCmdLog.instId === instanceId && state.activeCmdLog.cmdId === cmdId) {
      const pre = el('cmdLogContent');
      if (pre) {
        const wasAtBottom = pre.scrollHeight - pre.scrollTop - pre.clientHeight < 24;
        const nextText = state.cmdFullOutputCache.has(key)
          ? state.cmdFullOutputCache.get(key)
          : (cmd ? cmd.output : String(chunk));
        pre.textContent = nextText || '(No output captured yet)';
        if (wasAtBottom) pre.scrollTop = pre.scrollHeight;
      }
    }
  });
}

window.latchApi.onInstanceLog(({ instanceId, entry }) => {
  const inst = state.instances.find((i) => i.id === instanceId);
  if (!inst) return;
  inst.logs.push(entry);
  if (inst.logs.length > 500) inst.logs.shift();
  if (state.viewMode === 'instance' && state.selectedId === instanceId) {
    el('tabBadgeLogs').textContent = String(inst.logs.length);
    if (state.activeTab === 'logs') appendLogEntryToDom(entry);
  }
});

window.latchApi.onInstanceDeleted((id) => {
  state.instances = state.instances.filter((i) => i.id !== id);
  if (state.selectedId === id) {
    state.selectedId = state.instances[0]?.id || null;
    state.folderFilter = state.instances[0]?.projectDir || 'all';
  }
  renderAll();
});

if (typeof window.latchApi.onArchiveUpdated === 'function') {
  window.latchApi.onArchiveUpdated((items) => {
    state.archived = Array.isArray(items) ? items : [];
    renderSidebar();
    if (state.viewMode === 'archive') renderArchiveView();
  });
}

window.latchApi.onLinkRegenerated((info) => showRegenModal(info));
window.latchApi.onGlobalStatus((msg) => {
  const bar = el('globalStatusBar');
  if (!msg) bar.classList.add('hidden');
  else { bar.textContent = msg; bar.classList.remove('hidden'); }
});
let pendingFocusInstanceId = null;
if (typeof window.latchApi.onFocusInstance === 'function') {
  window.latchApi.onFocusInstance(({ instanceId }) => {
    if (!instanceId) return;
    const found = state.instances.find((i) => i.id === instanceId);
    if (!found) {
      pendingFocusInstanceId = instanceId;
      return;
    }
    pendingFocusInstanceId = null;
    state.viewMode = 'instance';
    state.selectedId = found.id;
    state.folderFilter = 'all';
    renderAll();
  });
}

if (window.matchMedia) {
  window.matchMedia('(prefers-color-scheme: light)').addEventListener('change', () => {
    if (state.settings.theme === 'system') applyBrandingAndTheme();
  });
}

(async () => {
  try {
    const [settings, instances, archived] = await Promise.all([
      window.latchApi.getSettings(),
      window.latchApi.listInstances(),
      window.latchApi.listArchivedConversations()
    ]);
    state.settings = { ...state.settings, ...(settings || {}) };
    state.instances = Array.isArray(instances) ? instances : [];
    state.archived = Array.isArray(archived) ? archived : [];
    const isNarrow = window.innerWidth < 1120;
    if (state.instances.length > 0) {
      const target =
        (pendingFocusInstanceId && state.instances.find((i) => i.id === pendingFocusInstanceId)) ||
        state.instances[0];
      pendingFocusInstanceId = null;
      state.selectedId = target.id;
      state.folderFilter = 'all';
      if (isNarrow) state.rightCollapsed = true;
    }
    initSidebarResizers();
    renderAll();

    if (state.instances.length > 0) {
      const first = getSelectedInstance() || state.instances[0];
      refreshIntelForCurrentFilter(first).catch(() => {});
      const pinnedSet = getPinnedIdsSet(first);
      const pinnedConv = (first.conversations || []).find((c) => pinnedSet.has(c.id)) || null;
      const latestConv = pinnedConv || (first.conversations || [])[0];
      if (latestConv) {
        await openConversationPreview(first, latestConv, 'md').catch(() => {});
        if (isNarrow) {
          state.rightCollapsed = true;
          syncSidebarLayout();
        }
      }
    }
  } catch (err) {
    console.error('Latch UI boot failed:', err);
    try {
      initSidebarResizers();
      renderAll();
    } catch (_ignored) {}
  }
  setTimeout(() => checkRotationReminder(), 1200);
  setInterval(() => checkRotationReminder(), 6 * 60 * 60 * 1000);
})();
