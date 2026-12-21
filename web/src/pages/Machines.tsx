import { useMemo, useState } from 'react';
import { ArrowLeftRight, ChevronRight, FolderOpen, Play, Plus, RefreshCw } from 'lucide-react';
import { api } from '../api';
import { useStore } from '../store';
import type { Machine } from '../types';
import { ago, go, hardware, osLabel, plural, useNarrow } from '../util';
import { ErrorNote, PathBadge, Spinner, StateBadge } from '../components/ui';
import { MachineDetail } from '../components/MachineDetail';

function matches(m: Machine, q: string): boolean {
  if (!q) return true;
  const s = q.toLowerCase();
  return m.name.toLowerCase().includes(s) || m.tags.some((t) => t.toLowerCase().includes(s))
    || (m.os ?? '').toLowerCase().includes(s) || m.short.includes(s);
}

/** New machines first (they wait for the owner), then by name. */
function order(a: Machine, b: Machine): number {
  const r = (m: Machine) => (m.state === 'new' ? 0 : 1);
  return r(a) - r(b) || a.name.localeCompare(b.name);
}

export function MachinesPage() {
  const { machines, machinesError, loadingMachines, refreshMachines, selected, setSelected, can, toast } = useStore();
  const narrow = useNarrow();
  const [q, setQ] = useState('');
  const [cur, setCur] = useState<string | null>(null);

  const list = useMemo(() => (machines ?? []).filter((m) => matches(m, q)).sort(order), [machines, q]);
  const current = (machines ?? []).find((m) => m.key === cur) ?? list[0] ?? null;
  const answering = (machines ?? []).filter((m) => m.reachable).length;
  const newCount = (machines ?? []).filter((m) => m.state === 'new').length;
  const sel = [...selected].filter((k) => machines?.some((m) => m.key === k));
  const selNew = (machines ?? []).filter((m) => selected.has(m.key) && m.state === 'new');
  const allOn = list.length > 0 && list.every((m) => selected.has(m.key));

  const toggle = (key: string) => {
    const s = new Set(selected);
    if (s.has(key)) s.delete(key); else s.add(key);
    setSelected(s);
  };
  const toggleAll = () => setSelected(allOn ? new Set() : new Set(list.map((m) => m.key)));
  const pick = (key: string) => {
    if (narrow) go(`/machines/${encodeURIComponent(key)}`);
    else setCur(key);
  };

  const checking = (machines ?? []).some((m) => !m.checked);
  const summary = machines
    ? `${checking ? `${machines.length} machines. ${answering} sent news in the last 3 minutes; the portal checks each one now.` : `${answering} of ${machines.length} answer now.`}${newCount ? ` ${plural(newCount, 'new machine')} to confirm.` : ''}`
    : 'Asking each machine…';

  return (
    <div className="page">
      <header className="page-head">
        <div>
          {!narrow && <h1>Machines</h1>}
          <div className="muted">{summary}</div>
        </div>
        <div className="row-gap">
          <label className="find">
            <span className="sr-only">Find</span>
            <input type="search" className="input" placeholder="Find by name, tag or system"
              value={q} onChange={(e) => setQ(e.target.value)} />
          </label>
          <button type="button" className="btn" onClick={() => refreshMachines()} disabled={loadingMachines}
            aria-label="Ask the machines again" title="Ask the machines again">
            {loadingMachines ? <Spinner /> : <RefreshCw size={16} aria-hidden />}
            {!narrow && 'Refresh'}
          </button>
          {can('manage') && (
            <a className="btn" href="#/trust?invite=1"><Plus size={16} aria-hidden />Add a machine</a>
          )}
        </div>
      </header>

      <ErrorNote text={machinesError} />

      <div className="split">
        <div className="split-main">
          {machines === null && !machinesError ? (
            <div className="card pad muted"><Spinner /> Asking each machine. This can take some seconds.</div>
          ) : narrow ? (
            <ul className="mlist card" aria-label="Machines">
              {list.map((m) => (
                <li key={m.key} className={selected.has(m.key) ? 'on' : undefined}>
                  <label className="check-cell">
                    <input type="checkbox" checked={selected.has(m.key)} onChange={() => toggle(m.key)}
                      aria-label={`Select ${m.name}`} />
                  </label>
                  <button type="button" className="mlist-main" onClick={() => pick(m.key)}>
                    <span className="mlist-name">{m.name} <StateBadge machine={m} /></span>
                    <span className="mlist-sub">
                      <PathBadge machine={m} />
                      <span className="muted-small">{osLabel(m.os)}</span>
                    </span>
                  </button>
                  <ChevronRight size={18} aria-hidden className="muted" />
                </li>
              ))}
              {list.length === 0 && <li className="pad muted">No machine matches.</li>}
            </ul>
          ) : (
            <div className="card table-wrap">
              <table className="table">
                <thead>
                  <tr>
                    <th scope="col" className="col-check">
                      <input type="checkbox" checked={allOn} onChange={toggleAll} aria-label="Select all machines" />
                    </th>
                    <th scope="col">Name</th>
                    <th scope="col">Path</th>
                    <th scope="col">System</th>
                    <th scope="col">Hardware</th>
                    <th scope="col">Tags</th>
                    <th scope="col">Version</th>
                    <th scope="col">Last contact</th>
                  </tr>
                </thead>
                <tbody>
                  {list.map((m) => (
                    <tr key={m.key} className={`clickable${current?.key === m.key ? ' current' : ''}`}
                      onClick={() => pick(m.key)}>
                      <td className="col-check" onClick={(e) => e.stopPropagation()}>
                        <label className="check-cell">
                          <input type="checkbox" checked={selected.has(m.key)} onChange={() => toggle(m.key)}
                            aria-label={`Select ${m.name}`} />
                        </label>
                      </td>
                      <th scope="row">
                        <button type="button" className="link-btn" aria-current={current?.key === m.key ? 'true' : undefined}
                          onClick={(e) => { e.stopPropagation(); pick(m.key); }}>
                          {m.name}
                        </button>{' '}
                        <StateBadge machine={m} />
                      </th>
                      <td><PathBadge machine={m} /></td>
                      <td>{m.facts?.system || osLabel(m.os)}</td>
                      <td>{hardware(m.facts) ?? <span className="muted">Unknown</span>}</td>
                      <td>{m.tags.length ? m.tags.join(', ') : <span className="muted">None</span>}</td>
                      <td>{m.version ?? <span className="muted">Unknown</span>}</td>
                      <td>{ago(m.heard)}</td>
                    </tr>
                  ))}
                  {list.length === 0 && (
                    <tr><td colSpan={8} className="pad muted">No machine matches.</td></tr>
                  )}
                </tbody>
              </table>
            </div>
          )}

          {sel.length > 0 ? (
            <div className="selbar" role="region" aria-label="Selected machines">
              <strong>{sel.length} selected</strong>
              <button type="button" className="btn btn-primary" onClick={() => go('/run')}>
                <Play size={16} aria-hidden />Run a command
              </button>
              {sel.length === 1 ? (
                <button type="button" className="btn" onClick={() => go(`/files?a=${encodeURIComponent(sel[0])}`)}>
                  <FolderOpen size={16} aria-hidden />Files
                </button>
              ) : (
                <button type="button" className="btn" onClick={() => {
                  const [a, b] = sel;
                  go(`/transfer?a=${encodeURIComponent(a)}&b=${encodeURIComponent(b)}`);
                }}>
                  <ArrowLeftRight size={16} aria-hidden />Transfer
                </button>
              )}
              {selNew.length > 0 && can('manage') && (
                <button type="button" className="btn" onClick={async () => {
                  try {
                    const r = await api.confirm(selNew.map((m) => m.key));
                    toast(`${plural(r.confirmed, 'machine')} confirmed.`);
                    await refreshMachines();
                  } catch (e) { toast((e as Error).message, 'error'); }
                }}>Confirm {plural(selNew.length, 'new machine')}</button>
              )}
              <button type="button" className="btn btn-ghost" onClick={() => setSelected(new Set())}>Clear the selection</button>
            </div>
          ) : (
            <div className="selbar muted">Select machines to act on more than one.</div>
          )}
        </div>

        {!narrow && current && (
          <aside className="split-side card pad" aria-label="Machine detail">
            <MachineDetail key={current.key} machine={current} panel />
          </aside>
        )}
      </div>
    </div>
  );
}
