// Regression: card rendering must never produce an active tag.
// Run: node --test tests/js/render.test.mjs
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { renderMarkdown } from '../../ui/markdown.js';

// Tags the renderer may emit (the rest of the HTML must come out escaped).
const OK_TAGS = new Set(['p', 'br', 'hr', 'ul', 'ol', 'li', 'code', 'pre', 'em', 'strong', 'del', 'h1', 'h2', 'h3',
  'h4', 'h5', 'h6', 'blockquote', 'table', 'thead', 'tbody', 'tr', 'th', 'td', 'a', 'span']);

/** All opening tags actually emitted, with their raw attributes. */
function tags(html) {
  return [...html.matchAll(/<([a-zA-Z][\w-]*)([^>]*)>/g)].map(([, name, attrs]) => ({ name: name.toLowerCase(), attrs }));
}

function assertInert(src) {
  const html = renderMarkdown(src);
  for (const { name, attrs } of tags(html)) {
    assert.ok(OK_TAGS.has(name), `tag <${name}> emitted for ${JSON.stringify(src)}:\n${html}`);
    if (name === 'a') {
      assert.match(attrs, /^ href="#" class="mc-wikilink" data-target="[^"<>]*"$/, `link not internal:\n${html}`);
    } else {
      assert.match(attrs, /^( class="(mc-extlink|mc-rawhtml|language-[\w-]+)")?$/, `unexpected attribute on <${name}>:\n${html}`);
    }
  }
  return html;
}

const PAYLOADS = {
  'raw script': '<script>alert(1)</script>',
  'inline img onerror': 'text <img src=x onerror=alert(2)> end',
  'code then img (raw block state)': 'x <code><img/src="x"/onerror="alert(1)"></code> y',
  'code then full-screen link': 'x <code><a/href="//evil.example/p"/style="position:fixed;inset:0;z-index:999">ok</a></code>',
  'kbd then link': 'x <kbd><a/href="//evil.example/k">click</a></kbd> y',
  'pre then img': 'x <pre><img src=x onerror=alert(3)></pre> y',
  'inline script then img': 'x <script>1</script><img src=x onerror=alert(4)> y',
  'booby-trapped wikilink': '[[a"><img src=x>]]',
  'lien javascript:': '[clic](javascript:alert(5))',
  'external link': '[site](https://evil.example/) and https://evil.example/auto',
  'remote image': '![img](https://evil.example/x.png)',
  'html block': '<div style="position:fixed">block</div>\n\nnext',
  'list with html': '- a <img src=x onerror=alert(6)>\n- <code><b>b</b></code>',
};

for (const [name, src] of Object.entries(PAYLOADS)) {
  test(`inert: ${name}`, () => { assertInert(src); });
}

test('tag text stays readable', () => {
  const html = assertInert('x <code><img/src="x"/onerror="alert(1)"></code> y');
  assert.ok(html.includes('&lt;img/src=&quot;x&quot;/onerror=&quot;alert(1)&quot;&gt;'), html);
});

test('[[x]] becomes an internal link, the rest of the markdown is rendered', () => {
  const html = assertInert('See **[[cleanup-rule]]** and `code`.');
  assert.ok(html.includes('<a href="#" class="mc-wikilink" data-target="cleanup-rule">cleanup-rule</a>'), html);
  assert.ok(html.includes('<strong>') && html.includes('<code>code</code>'), html);
});
