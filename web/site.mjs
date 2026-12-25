// Makes the documents a web site with no server: `npm run site` writes web/site.
import { mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { ROOT, escape, pages } from './docs.mjs';

const out = resolve(ROOT, 'web/site');
const file = (id) => (id === 'readme' ? 'index.html' : `${id}.html`);
const all = pages((id, at) => file(id) + (at && `#${at}`));

const css = `
*, *::before, *::after { box-sizing: border-box; }
body { margin: 0; background: var(--bg); color: var(--text); font-family: var(--font); }
a { color: var(--accent); } a:hover { color: var(--accent-hover); }
code, pre { font-family: var(--mono); font-size: 0.92em; }
:focus-visible { outline: 3px solid var(--accent); outline-offset: 2px; }
header { display: flex; justify-content: space-between; align-items: center; padding: 14px 24px; background: var(--bg-side); border-bottom: 1px solid var(--line); }
header a:first-child { font-size: 22px; font-weight: 800; color: var(--text); text-decoration: none; }
.docs { max-width: 1100px; margin: 0 auto; padding: 24px; }
`;

const menu = (cur) => [...new Set(all.map((d) => d.group))].map((g) => `<h2>${escape(g)}</h2><ul>${
  all.filter((d) => d.group === g).map((d) => `<li><a href="${file(d.id)}"${d === cur ? ' aria-current="page"' : ''}>${escape(d.title)}</a></li>`).join('')
}</ul>`).join('');

rmSync(out, { recursive: true, force: true });
mkdirSync(out);
writeFileSync(resolve(out, 'site.css'), ['tokens.css', 'docs.css'].map((f) => readFileSync(resolve(ROOT, 'web/src', f), 'utf8')).join('\n') + css);
for (const d of all) {
  writeFileSync(resolve(out, file(d.id)), `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light dark">
<meta name="description" content="${escape(d.about)}">
<title>${escape(d.title)} · mush</title>
<link rel="icon" href="data:,">
<script>if (matchMedia('(prefers-color-scheme: dark)').matches) document.documentElement.dataset.theme = 'dark';</script>
<link rel="stylesheet" href="site.css">
</head>
<body>
<header><a href="index.html">mush</a><a href="https://github.com/nquandt/mush">GitHub</a></header>
<div class="docs">
<nav class="docs-nav" aria-label="Documents">${menu(d)}</nav>
<main class="doc">${d.sections.map((s) => s.html).join('')}</main>
</div>
</body>
</html>
`);
  // The same page as Markdown, for agents. llms.txt lists them.
  writeFileSync(resolve(out, `${d.id}.md`), d.md);
}
writeFileSync(resolve(out, 'llms.txt'), `# mush\n\n> Manage the computers that you own.\n\n${all.map((d) => `- [${d.title}](${d.id}.md): ${d.about}`).join('\n')}\n`);
console.log(`${all.length} pages in ${out}`);
