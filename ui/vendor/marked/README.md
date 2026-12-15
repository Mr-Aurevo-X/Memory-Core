# marked (local copy)

- Package: `marked` 18.4.1 (npm registry, `npm pack marked`, 2026-12-15).
- Files taken as they are: `lib/marked.esm.js`, `lib/marked.esm.js.map`, `LICENSE`.
- Used by `ui/markdown.js` (renders the memory pages, then cleans the result with an allow-list). Raw HTML in
  the markdown is escaped, and external links and images are rendered as text: no remote resource is loaded.
