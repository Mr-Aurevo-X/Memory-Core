// Pure routing of a memory event in the overview (no three.js or DOM),
// tested by tests/js/overview-route.test.mjs.

/** Forward slashes, lowercase (like memcore_core::events::norm_path). */
export const normPath = (p) => String(p ?? '').replace(/\\/g, '/').toLowerCase();
const baseName = (p) => normPath(p).split('/').filter(Boolean).pop() || '';

/** `./projects/<slug>/memory/<file>` -> slug (lowercase), otherwise null. */
export function slugOfMemoryPath(p) {
  const parts = normPath(p).split('/');
  const i = parts.lastIndexOf('memory');
  return i >= 1 && i === parts.length - 2 ? parts[i - 1] : null;
}

/** A project's index (MEMORY.md, case ignored): it is the vertebra body, never a rib. */
export const isIndexPath = (p) => baseName(p) === 'memory.md';

/**
 * Where a recall / write / create / delete event goes:
 *   { type: 'body', slug }        vertebra body (MEMORY.md);
 *   { type: 'rib', key }          existing rib (key = normalized path);
 *   { type: 'provisional', slug } new provisional rib (write/create of a memory not yet in the graph);
 *   { type: 'hop' }               the mascot alone (unknown or hidden project, missing path).
 * ctx: hasRib(norm) -> bool, indexSlug(norm) -> slug | undefined, hasVertebra(slug) -> bool.
 */
export function routeMemoryPath(kind, path, ctx) {
  if (!path) return { type: 'hop' };
  const key = normPath(path);
  const known = ctx.indexSlug(key);
  if (known != null) return { type: 'body', slug: known };
  const slug = slugOfMemoryPath(path);
  if (isIndexPath(path)) return slug && ctx.hasVertebra(slug) ? { type: 'body', slug } : { type: 'hop' };
  if (ctx.hasRib(key)) return { type: 'rib', key };
  if ((kind === 'write' || kind === 'create') && slug && ctx.hasVertebra(slug)) return { type: 'provisional', slug };
  return { type: 'hop' };
}
