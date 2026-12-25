// Makes HTML from docs/*.md, for the portal (vite.config.ts) and for the web site (site.mjs).
// A link to a page or a heading that does not exist stops the build.
import { readFileSync } from 'node:fs';
import { dirname, posix, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { Marked } from 'marked';

export const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
export const GITHUB = 'https://github.com/nquandt/mush/blob/main/';
const read = (f) => readFileSync(resolve(ROOT, f), 'utf8').replace(/\r\n/g, '\n');

export const escape = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');

/** The anchor of a heading, by the rule of GitHub. */
const slug = (s) => s.toLowerCase().replace(/`/g, '').replace(/[^\p{L}\p{N} _-]/gu, '').trim().replace(/ /g, '-');

export function files() {
  return ['docs/index.json', ...JSON.parse(read('docs/index.json')).map((d) => d.file)].map((f) => resolve(ROOT, f));
}

/**
 * `link(id, anchor)` gives the address of a page. Each page gets sections: the anchor, the title,
 * the depth and the HTML.
 */
export function pages(link) {
  const list = JSON.parse(read('docs/index.json')).map((d) => ({ ...d, md: read(d.file) }));
  const plain = new Marked();
  const anchors = new Map(list.map((d) => {
    const seen = new Map();
    const all = plain.lexer(d.md).filter((t) => t.type === 'heading').map((t) => {
      const s = slug(t.text);
      const n = seen.get(s) ?? 0;
      seen.set(s, n + 1);
      return n ? `${s}-${n}` : s;
    });
    return [d.id, all];
  }));

  return list.map((d) => {
    const target = (href) => {
      if (/^[a-z]+:/i.test(href)) return { href, outside: true };
      const [path, anchor = ''] = href.split('#');
      const file = path ? posix.normalize(posix.join(posix.dirname(d.file), path)) : d.file;
      const to = list.find((x) => x.file === file);
      if (!to) {
        read(file); // Stops if the file does not exist.
        return { href: GITHUB + file + (anchor && `#${anchor}`), outside: true };
      }
      if (anchor && !anchors.get(to.id).includes(anchor)) throw new Error(`${d.file}: no heading for the link ${href}`);
      return { href: link(to.id, anchor), outside: false };
    };
    const marked = new Marked({
      renderer: {
        // The documents contain no HTML. Show it as text.
        html: ({ text }) => escape(text),
        link({ href, tokens }) {
          const t = target(href);
          const more = t.outside ? ' target="_blank" rel="noreferrer"' : '';
          return `<a href="${escape(t.href)}"${more}>${this.parser.parseInline(tokens)}</a>`;
        },
        // A focus stop, so the keyboard can move a wide block.
        code: ({ text }) => `<pre tabindex="0"><code>${escape(text)}</code></pre>\n`,
      },
    });
    const tokens = marked.lexer(d.md);
    const groups = [];
    for (const t of tokens) {
      if (t.type === 'heading' || !groups.length) groups.push([]);
      groups.at(-1).push(t);
    }
    const names = [...anchors.get(d.id)];
    const sections = groups.map((g) => {
      const [h] = g;
      if (h.type !== 'heading') return { slug: '', title: d.title, depth: 1, html: marked.parser(g) };
      const s = names.shift();
      const html = `<h${h.depth} id="${s}" tabindex="-1">${marked.parser([h]).replace(/^<h\d>|<\/h\d>\s*$/g, '')}</h${h.depth}>\n${marked.parser(g.slice(1))}`
        .replaceAll('<table>', '<div class="doc-table" tabindex="0"><table>').replaceAll('</table>', '</table></div>');
      return { slug: s, title: h.text.replace(/[`*]/g, ''), depth: h.depth, html };
    });
    return { id: d.id, title: d.title, group: d.group, about: d.about, md: d.md, sections };
  });
}
