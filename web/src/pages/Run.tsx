import { useMemo, useState } from 'react';
import { Play } from 'lucide-react';
import { api } from '../api';
import { useStore } from '../store';
import type { ExecResult, Machine, Who } from '../types';
import { go, plural, useNarrow, when, type Route } from '../util';
import { ErrorNote, PathBadge, Spinner, WhoPicker } from '../components/ui';

interface Group {
  sig: string;
  keys: string[];
  sample: ExecResult;
}

/** Machines with an identical answer (exit code, output, error) form one group. */
function groupResults(results: ExecResult[]): { answered: Group[]; failed: ExecResult[] } {
  const map = new Map<string, Group>();
  const failed: ExecResult[] = [];
  for (const r of results) {
    if (r.error !== null) { failed.push(r); continue; }
    const sig = JSON.stringify([r.code, r.stdout, r.stderr]);
    const g = map.get(sig);
    if (g) g.keys.push(r.key); else map.set(sig, { sig, keys: [r.key], sample: r });
  }
  const answered = [...map.values()].sort((a, b) => b.keys.length - a.keys.length);
  return { answered, failed };
}

function Output({ r }: { r: ExecResult }) {
  return (
    <>
      {r.stdout && <pre className="out">{r.stdout}</pre>}
      {r.stderr && <pre className="out out-err" aria-label="Error output">{r.stderr}</pre>}
      {!r.stdout && !r.stderr && <div className="out out-empty muted-small">No output.</div>}
    </>
  );
}

export function RunPage({ route: _route }: { route: Route }) {
  const { machines, selected, setSelected, can } = useStore();
  const narrow = useNarrow();
  const [command, setCommand] = useState('');
  const [who, setWho] = useState<Who>({});
  const [timeout, setTimeoutS] = useState(60);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [run, setRun] = useState<{ command: string; who: Who; at: number; results: ExecResult[] } | null>(null);

  const all = useMemo(() => [...(machines ?? [])].sort((a, b) => a.name.localeCompare(b.name)), [machines]);
  const byKey = useMemo(() => new Map(all.map((m) => [m.key, m])), [all]);
  const keys = all.filter((m) => selected.has(m.key)).map((m) => m.key);
  const name = (k: string) => byKey.get(k)?.name ?? k.slice(0, 10);
  const tags = useMemo(() => [...new Set(all.flatMap((m) => m.tags))].sort(), [all]);

  const toggle = (k: string) => {
    const s = new Set(selected);
    if (s.has(k)) s.delete(k); else s.add(k);
    setSelected(s);
  };

  const exec = async (onKeys: string[]) => {
    if (!command.trim() || onKeys.length === 0) return;
    setBusy(true); setErr(null);
    try {
      const results = await api.exec(onKeys, command, who, timeout);
      setRun({ command, who, at: Date.now(), results });
    } catch (e) { setErr((e as Error).message); } finally { setBusy(false); }
  };

  const grouped = run ? groupResults(run.results) : null;
  const whoText = (w: Who) => (w.root ? 'root' : w.user ? w.user : 'the default account');

  return (
    <div className="page">
      <header className="page-head">
        <div>
          {!narrow && <h1>Run a command</h1>}
          <div className="muted">One command on many machines. Equal answers are in one group.</div>
        </div>
      </header>

      <section className="card pad stack" aria-label="Command">
        <div className="field">
          <span id="run-on">On {plural(keys.length, 'machine')}</span>
          <div className="pick-grid" role="group" aria-labelledby="run-on">
            {all.map((m: Machine) => (
              <label key={m.key} className={`pick${selected.has(m.key) ? ' on' : ''}`}>
                <input type="checkbox" checked={selected.has(m.key)} onChange={() => toggle(m.key)} />
                <span className="pick-name">{m.name}</span>
                <PathBadge machine={m} />
              </label>
            ))}
          </div>
          <div className="row-gap mt8">
            <button type="button" className="btn btn-sm" onClick={() => setSelected(new Set(all.filter((m) => m.reachable).map((m) => m.key)))}>All that answer</button>
            {tags.map((t) => (
              <button key={t} type="button" className="btn btn-sm" onClick={() => setSelected(new Set(all.filter((m) => m.tags.includes(t)).map((m) => m.key)))}>
                Tag {t}
              </button>
            ))}
            {keys.length > 0 && <button type="button" className="btn btn-sm btn-ghost" onClick={() => setSelected(new Set())}>None</button>}
          </div>
        </div>

        <label className="field">
          <span>Command</span>
          <input className="input input-mono" value={command} placeholder="uname -a" spellCheck={false}
            autoCapitalize="off" autoCorrect="off"
            onChange={(e) => setCommand(e.target.value)}
            onKeyDown={(e) => { if (e.key === 'Enter') exec(keys); }} />
          <span className="muted-small">It runs with <code>sh -c</code> on Linux and macOS and <code>cmd /c</code> on Windows.</span>
        </label>

        <div className="row-gap align-end">
          <label className="field">
            <span>Run as</span>
            <WhoPicker who={who} onChange={setWho} disabledRoot={!can('root')} />
          </label>
          <label className="field">
            <span>Wait at most (seconds)</span>
            <input className="input input-num" type="number" min={1} max={600} value={timeout}
              onChange={(e) => setTimeoutS(Math.max(1, Math.min(600, Number(e.target.value) || 60)))} />
          </label>
          <span className="grow" />
          <button type="button" className={`btn ${who.root ? 'btn-root-solid' : 'btn-primary'}`}
            disabled={busy || !command.trim() || keys.length === 0 || !can('user')}
            onClick={() => exec(keys)}>
            {busy ? <Spinner /> : <Play size={16} aria-hidden />}
            {who.root ? `Run as root on ${plural(keys.length, 'machine')}` : `Run on ${plural(keys.length, 'machine')}`}
          </button>
        </div>
        <ErrorNote text={err} />
      </section>

      {run && grouped && (
        <section className="stack" aria-label="Results">
          <div className="muted">
            {run.results.length - grouped.failed.length} of {plural(run.results.length, 'machine')} answered{' '}
            <code>{run.command}</code> as {whoText(run.who)}, {when(run.at)}.
            {grouped.answered.length === 1 && grouped.failed.length === 0 && run.results.length > 1 && ' All gave the same answer.'}
          </div>

          {grouped.answered.map((g, i) => {
            const different = i > 0;
            return (
              <article key={g.sig} className={`card result${different ? ' result-diff' : ''}`}>
                <div className="result-head">
                  {different
                    ? <span className="badge badge-warn">Different answer</span>
                    : grouped.answered.length > 1 || g.keys.length > 1
                      ? <span>Same answer:</span> : null}
                  <strong>{g.keys.map(name).join(', ')}</strong>
                  <span className={g.sample.code === 0 ? 'muted' : 'text-danger'}>Exit code {g.sample.code}</span>
                  <span className="muted-small">{(g.sample.ms / 1000).toFixed(1)} s</span>
                </div>
                <Output r={g.sample} />
                {different && g.keys.length === 1 && (
                  <div className="result-foot row-gap">
                    <button type="button" className="btn btn-sm" onClick={() => go(`/machines/${encodeURIComponent(g.keys[0])}?shell=${run.who.root ? 'root' : 'default'}`)}>
                      Open a shell on {name(g.keys[0])}
                    </button>
                    <button type="button" className="btn btn-sm" onClick={() => exec([g.keys[0]])}>Run again on {name(g.keys[0])}</button>
                  </div>
                )}
              </article>
            );
          })}

          {grouped.failed.map((r) => (
            <article key={r.key} className="card result result-fail">
              <div className="result-head">
                <span className="badge badge-hold">Did not run</span>
                <strong>{name(r.key)}</strong>
              </div>
              <div className="out out-empty">{r.error}</div>
            </article>
          ))}
        </section>
      )}
    </div>
  );
}
