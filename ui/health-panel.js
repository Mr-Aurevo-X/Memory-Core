// "Health" tab: one problem per line, grouped by kind, with a prompt to paste into Claude.
// All dynamic text goes through textContent. The clipboard is only touched in the click handler.

export const KINDS = [
  { kind: 'notRecalled', title: 'Never or no longer recalled' },
  { kind: 'brokenLink', title: 'Broken links' },
  { kind: 'orphan', title: 'Orphans' },
  { kind: 'notInIndex', title: 'Missing from MEMORY.md' },
  { kind: 'duplicate', title: 'Likely duplicates' },
  { kind: 'missingPath', title: 'Missing paths' },
];
const DEFAULT_OPEN = new Set(['brokenLink', 'missingPath']);
const STALE_DAYS = 30;

const baseName = (p) => String(p ?? '').split(/[\\/]/).pop();
const stemOf = (p) => baseName(p).replace(/\.md$/i, '');

/** Badge total: all kinds, except "never recalled" while the history is too short. */
export function badgeCount(h) {
  if (!h) return 0;
  return KINDS.reduce((n, { kind }) => n + (kind === 'notRecalled' && !h.notRecalledActive ? 0 : (h.counts?.[kind] ?? 0)), 0);
}

/** The rows shown for a kind (none for "never recalled" if the history is too short). */
export function itemsOf(h, kind) {
  if (!h || (kind === 'notRecalled' && !h.notRecalledActive)) return [];
  return h.items.filter((i) => i.kind === kind);
}

/** Short reason shown under the memory name. */
export function reasonOf(it) {
  switch (it.kind) {
    case 'notRecalled': return `Not recalled for over ${STALE_DAYS} days.`;
    case 'brokenLink': return `Link [[${it.detail}]] has no matching memory.`;
    case 'orphan': return 'No incoming or outgoing links.';
    case 'notInIndex': return `${it.detail || 'This file'} does not appear in MEMORY.md.`;
    case 'duplicate': return `Description very close to "${it.detail}".`;
    case 'missingPath': return `Cited path not found: ${it.detail}`;
    default: return it.detail ?? '';
  }
}

/** English text to paste into Claude: one template per kind, with the name and path. */
export function consigne(it) {
  const name = it.name || stemOf(it.id);
  const m = `\`${name}\``;
  const path = it.id;
  switch (it.kind) {
    case 'notRecalled':
      return `The memory ${m} (${path}) has not been recalled for over ${STALE_DAYS} days: check whether it is still useful; if not, delete it and remove it from MEMORY.md.`;
    case 'brokenLink':
      return `The memory ${m} (${path}) contains the link [[${it.detail}]] which points to no memory: fix the link name, create the missing memory, or remove the link.`;
    case 'orphan':
      return `The memory ${m} (${path}) has no incoming or outgoing links: link it to neighboring memories with [[…]], or delete it if it is no longer useful (and remove it from MEMORY.md).`;
    case 'notInIndex':
      return `The memory ${m} (${path}) does not appear in MEMORY.md: add a line for ${it.detail || baseName(path)} to the project index.`;
    case 'duplicate': {
      const other = it.other ? ` (${it.other})` : '';
      return `The memories ${m} (${path}) and \`${it.detail}\`${other} have nearly identical descriptions: compare them, merge them into one, then delete the other and update MEMORY.md.`;
    }
    case 'missingPath':
      return `The memory ${m} (${path}) cites the path \`${it.detail}\` which no longer exists: update the path, or remove the mention if it is outdated.`;
    default:
      return `Check the memory ${m} (${path}): ${it.detail ?? ''}`;
  }
}

/**
 * Builds the tab in `root`.
 * deps : { onOpen(id), toast(text, isError), setBadge(n) }
 */
export function createHealthPanel(root, deps) {
  const open = new Set(DEFAULT_OPEN);
  let health = null;
  let fallbackFor = null;   // key of the row whose textarea fallback is shown

  const el = (tag, cls, text) => {
    const e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text != null) e.textContent = text;
    return e;
  };

  async function copy(it, row, key) {
    const text = consigne(it);
    try {
      await navigator.clipboard.writeText(text);
      fallbackFor = null;
      deps.toast('Prompt copied: paste it into Claude.');
    } catch (_) {
      fallbackFor = key;
      render();
      const ta = root.querySelector('textarea.mc-h-fallback');
      if (ta) { ta.focus(); ta.select(); }
    }
  }

  function renderRow(it, i) {
    const key = `${it.kind}:${it.id}:${it.detail}:${i}`;
    const nameBtn = el('button', 'mc-h-name', it.name || stemOf(it.id));
    nameBtn.type = 'button';
    nameBtn.title = it.id;
    nameBtn.addEventListener('click', () => deps.onOpen(it.id));
    const copyBtn = el('button', 'mc-btn mc-h-copy', 'Prompt for Claude');
    copyBtn.type = 'button';
    copyBtn.addEventListener('click', (ev) => copy(it, ev.currentTarget.closest('li'), key));
    const li = el('li', 'mc-h-row');
    li.append(nameBtn, el('p', 'mc-h-reason', reasonOf(it)), copyBtn);
    if (fallbackFor === key) {
      const ta = el('textarea', 'mc-h-fallback');
      ta.readOnly = true;
      ta.rows = 4;
      ta.value = consigne(it);
      li.append(el('p', 'mc-h-warn', 'Copy failed: Ctrl+C'), ta);
    }
    return li;
  }

  function renderSection({ kind, title }) {
    const active = kind !== 'notRecalled' || health.notRecalledActive;
    const items = itemsOf(health, kind);
    const det = el('details', 'mc-h-sec');
    det.open = open.has(kind) && active && items.length > 0;
    const sum = el('summary');
    sum.append(el('span', null, title), el('b', 'mc-h-count', active ? String(items.length) : '—'));
    det.append(sum);
    if (!active) {
      det.append(el('p', 'mc-muted mc-h-note', `History too short (${health.coverageDays} day${health.coverageDays > 1 ? 's' : ''}): this check needs ${STALE_DAYS} days of journal.`));
    } else if (!items.length) {
      det.append(el('p', 'mc-muted mc-h-note', 'Nothing to report.'));
    } else {
      const ul = el('ul', 'mc-h-list');
      items.forEach((it, i) => ul.append(renderRow(it, i)));
      det.append(ul);
    }
    det.addEventListener('toggle', () => { if (det.open) open.add(kind); else open.delete(kind); });
    return det;
  }

  function render() {
    if (!health) { root.replaceChildren(el('p', 'mc-empty', 'Analyzing…')); return; }
    const n = badgeCount(health);
    deps.setBadge(n);
    const head = el('p', n ? 'mc-h-head' : 'mc-h-head is-ok',
      n ? `${n} item${n > 1 ? 's' : ''} to review.` : 'All clear.');
    root.replaceChildren(head, ...KINDS.map(renderSection));
  }

  render();
  return {
    update(h) { health = h; render(); },
  };
}
