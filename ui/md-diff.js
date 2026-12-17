'use strict';

// Lightweight, zero-dependency, CSP-safe Markdown & Unified Diff HTML renderer
(function (global) {
  function esc(str) {
    return String(str == null ? '' : str)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');
  }

  function formatInline(text) {
    let out = esc(text);
    // Inline code first using placeholders so markdown chars inside code stay intact
    const codeTokens = [];
    out = out.replace(/`([^`]+)`/g, (_m, code) => {
      const idx = codeTokens.push(`<code>${code}</code>`) - 1;
      return `\u0000CODE${idx}\u0000`;
    });
    out = out.replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>');
    out = out.replace(/\*([^*]+)\*/g, '<em>$1</em>');
    out = out.replace(/~~([^~]+)~~/g, '<del>$1</del>');
    out = out.replace(/\u0000CODE(\d+)\u0000/g, (_m, i) => codeTokens[Number(i)] || '');
    return out;
  }

  function renderMarkdown(mdText) {
    const lines = String(mdText || '').replace(/\r\n/g, '\n').split('\n');
    const html = [];
    let inCode = false;
    let codeLang = '';
    let codeBuf = [];
    let inList = false;

    const closeList = () => {
      if (inList) {
        html.push('</ul>');
        inList = false;
      }
    };

    for (let i = 0; i < lines.length; i++) {
      const line = lines[i];

      if (line.trim().startsWith('```')) {
        closeList();
        if (!inCode) {
          inCode = true;
          codeLang = line.trim().slice(3).trim();
          codeBuf = [];
        } else {
          html.push(`<pre class="md-pre" data-lang="${esc(codeLang)}"><code>${esc(codeBuf.join('\n'))}</code></pre>`);
          inCode = false;
          codeLang = '';
          codeBuf = [];
        }
        continue;
      }

      if (inCode) {
        codeBuf.push(line);
        continue;
      }

      const trimmed = line.trim();
      if (!trimmed) {
        closeList();
        continue;
      }

      if (/^---+$/.test(trimmed) || /^\*\*\*+$/.test(trimmed)) {
        closeList();
        html.push('<hr class="md-hr" />');
        continue;
      }

      const hMatch = line.match(/^(#{1,4})\s+(.+)$/);
      if (hMatch) {
        closeList();
        const lvl = hMatch[1].length;
        html.push(`<h${lvl} class="md-h${lvl}">${formatInline(hMatch[2])}</h${lvl}>`);
        continue;
      }

      const bqMatch = line.match(/^>\s?(.*)$/);
      if (bqMatch) {
        closeList();
        html.push(`<blockquote class="md-quote">${formatInline(bqMatch[1])}</blockquote>`);
        continue;
      }

      const taskMatch = line.match(/^\s*[-*]\s+\[([ xX])\]\s+(.+)$/);
      if (taskMatch) {
        if (!inList) { html.push('<ul class="md-list md-task-list">'); inList = true; }
        const checked = taskMatch[1].toLowerCase() === 'x';
        html.push(`<li class="md-task${checked ? ' done' : ''}"><span class="md-chk">${checked ? '&#10003;' : ''}</span><span>${formatInline(taskMatch[2])}</span></li>`);
        continue;
      }

      const liMatch = line.match(/^\s*(?:[-*]|\d+\.)\s+(.+)$/);
      if (liMatch) {
        if (!inList) { html.push('<ul class="md-list">'); inList = true; }
        html.push(`<li>${formatInline(liMatch[1])}</li>`);
        continue;
      }

      closeList();
      html.push(`<p class="md-p">${formatInline(line)}</p>`);
    }

    if (inCode && codeBuf.length) {
      html.push(`<pre class="md-pre"><code>${esc(codeBuf.join('\n'))}</code></pre>`);
    }
    closeList();
    return html.join('');
  }

  function renderUnifiedDiff(diffText) {
    const lines = String(diffText || '').replace(/\r\n/g, '\n').split('\n');
    if (!lines.length || (lines.length === 1 && !lines[0])) {
      return '<div class="diff-empty">No diff snapshot available for this step.</div>';
    }
    const rows = lines.map((line) => {
      let cls = 'diff-ctx';
      if (line.startsWith('+++') || line.startsWith('---')) cls = 'diff-file';
      else if (line.startsWith('@@')) cls = 'diff-hunk';
      else if (line.startsWith('+')) cls = 'diff-add-line';
      else if (line.startsWith('-')) cls = 'diff-del-line';
      return `<div class="diff-line ${cls}">${esc(line || ' ')}</div>`;
    });
    return `<div class="diff-viewer">${rows.join('')}</div>`;
  }

  global.LatchRender = { renderMarkdown, renderUnifiedDiff };
})(window);
