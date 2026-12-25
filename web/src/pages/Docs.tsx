import { useEffect, useMemo, useState } from 'react';
import { DOCS } from 'virtual:docs';
import '../docs.css';
import { go, useMedia, type Route } from '../util';

const GROUPS = [...new Set(DOCS.map((d) => d.group))];

/** The text of each section, for the search. */
const TEXT = DOCS.flatMap((d) => d.sections.map((s) => {
  const el = new DOMParser().parseFromString(s.html, 'text/html');
  return { doc: d, section: s, text: (el.body.textContent ?? '').toLowerCase() };
}));

function find(query: string) {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  return words.length ? TEXT.filter((t) => words.every((w) => t.text.includes(w))) : null;
}

export default function DocsPage({ route }: { route: Route }) {
  const doc = DOCS.find((d) => d.id === route.key) ?? DOCS.find((d) => d.id === 'using-mush') ?? DOCS[0];
  const at = route.params.get('at');
  const [query, setQuery] = useState('');
  const hits = useMemo(() => find(query), [query]);
  const small = useMedia('(max-width: 960px)');

  // `route` changes with each link, so a second click on the same heading of a new page works.
  useEffect(() => {
    setQuery('');
    const el = at ? document.getElementById(at) : null;
    if (el) {
      el.scrollIntoView();
      el.focus({ preventScroll: true });
    } else {
      window.scrollTo(0, 0);
    }
  }, [doc, at, route]);

  return (
    <div className="docs">
      <nav className="docs-nav" aria-label="Documents">
        <label>
          <span className="sr-only">Search the documents</span>
          <input className="input" type="search" placeholder="Search" value={query} style={{ width: '100%' }}
            onChange={(e) => setQuery(e.target.value)} />
        </label>
        {small ? (
          <label className="field mt8">
            <span>Page</span>
            <select className="input" value={doc.id} onChange={(e) => go(`/docs/${e.target.value}`)}>
              {DOCS.map((d) => <option key={d.id} value={d.id}>{d.title}</option>)}
            </select>
          </label>
        ) : GROUPS.map((g) => (
          <section key={g}>
            <h2>{g}</h2>
            <ul>
              {DOCS.filter((d) => d.group === g).map((d) => (
                <li key={d.id}>
                  <a href={`#/docs/${d.id}`} aria-current={d === doc ? 'page' : undefined} onClick={() => setQuery('')}>{d.title}</a>
                </li>
              ))}
            </ul>
          </section>
        ))}
      </nav>
      {hits ? (
        <div className="doc">
          <p role="status">{hits.length === 0 ? 'No section contains all these words.' : `${hits.length} ${hits.length === 1 ? 'section' : 'sections'}`}</p>
          <ul className="docs-hits">
            {hits.map(({ doc: d, section: s }) => (
              <li key={`${d.id}/${s.slug}`}>
                <a href={`#/docs/${d.id}?at=${s.slug}`} onClick={() => setQuery('')}>{s.title}</a>
                <div className="muted-small">{d.title}</div>
              </li>
            ))}
          </ul>
        </div>
      ) : (
        // The HTML comes from docs/*.md at build time. It contains no data of a person or a machine.
        <article className="doc" dangerouslySetInnerHTML={{ __html: doc.sections.map((s) => s.html).join('') }} />
      )}
    </div>
  );
}
