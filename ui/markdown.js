// Markdown rendering for cards (no DOM, testable under node) and sanitizing of the produced HTML.
import { Marked } from './vendor/marked/marked.esm.js';

export const esc = (s) => String(s).replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

// [[x]] becomes an internal link; raw HTML is escaped; external links and images become text.
// After an inline <code>/<pre>/<kbd>/<script> tag, marked switches to "raw block" and marks
// the following text `escaped: true` (it would render it as is): the text is therefore always escaped
// here, and walkTokens clears that flag everywhere.
const md = new Marked({
  gfm: true,
  async: false,
  walkTokens(tok) { if ('escaped' in tok) tok.escaped = false; },
  extensions: [{
    name: 'wikilink',
    level: 'inline',
    start(src) { const i = src.indexOf('[['); return i < 0 ? undefined : i; },
    tokenizer(src) {
      const m = /^\[\[([^\]\n]+)\]\]/.exec(src);
      if (m) return { type: 'wikilink', raw: m[0], target: m[1].trim() };
      return undefined;
    },
    renderer(tok) { return `<a href="#" class="mc-wikilink" data-target="${esc(tok.target)}">${esc(tok.target)}</a>`; },
  }],
  renderer: {
    text(tok) { return tok.tokens ? this.parser.parseInline(tok.tokens) : esc(tok.text); },
    html({ text, block }) { return block ? `<p class="mc-rawhtml">${esc(text)}</p>` : esc(text); },
    link({ tokens }) { return `<span class="mc-extlink">${this.parser.parseInline(tokens)}</span>`; },
    image({ text }) { return `<span class="mc-extlink">[image: ${esc(text)}]</span>`; },
  },
});

/** Markdown -> HTML string. Insert only via `sanitizeHtml`. */
export const renderMarkdown = (src) => md.parse(String(src ?? ''));

// ------------------------------------------------------------------ sanitizing (defense in depth)
const KEEP = new Set(['P', 'BR', 'HR', 'UL', 'OL', 'LI', 'CODE', 'PRE', 'EM', 'STRONG', 'DEL', 'H1', 'H2', 'H3', 'H4',
  'H5', 'H6', 'BLOCKQUOTE', 'TABLE', 'THEAD', 'TBODY', 'TR', 'TH', 'TD', 'A', 'SPAN']);
const KEEP_CLASS = /^(mc-wikilink|mc-extlink|mc-rawhtml|language-[\w-]+)$/;

/**
 * HTML -> fragment keeping only formatting tags, with no attribute other than `class`
 * (known values); `a.mc-wikilink` keeps `data-target` and gets `href="#"`. Any other tag
 * becomes its text. The <template> is inert: nothing is loaded or run during parsing.
 */
export function sanitizeHtml(html, doc = document) {
  const tpl = doc.createElement('template');
  tpl.innerHTML = html;
  const out = doc.createDocumentFragment();
  for (const n of tpl.content.childNodes) { const c = cleanNode(n, doc); if (c) out.append(c); }
  return out;
}

function cleanNode(node, doc) {
  if (node.nodeType === 3) return doc.createTextNode(node.data);
  if (node.nodeType !== 1) return null;
  const tag = node.tagName.toUpperCase();
  const wiki = tag === 'A' && node.classList.contains('mc-wikilink') && node.hasAttribute('data-target');
  if (!KEEP.has(tag) || (tag === 'A' && !wiki)) return doc.createTextNode(node.textContent);
  const e = doc.createElement(tag.toLowerCase());
  const cls = (node.getAttribute('class') || '').split(/\s+/).filter((c) => KEEP_CLASS.test(c));
  if (cls.length) e.setAttribute('class', cls.join(' '));
  if (wiki) { e.setAttribute('href', '#'); e.setAttribute('data-target', node.getAttribute('data-target')); }
  for (const c of node.childNodes) { const k = cleanNode(c, doc); if (k) e.append(k); }
  return e;
}
