import { useEffect, useRef, useState } from 'react';
import { ArrowLeft, ArrowRight, Check, CircleAlert, Clock, X } from 'lucide-react';
import { api } from '../api';
import { useStore } from '../store';
import type { Who } from '../types';
import { join, plural, useNarrow, type Route } from '../util';
import { Explorer, usable, usePane, type DragFiles, type Side } from '../components/Explorer';
import { Spinner } from '../components/ui';

type JobState = 'waiting' | 'copying' | 'done' | 'failed';

interface Job {
  id: number;
  name: string;
  from: { key: string; path: string; who: Who };
  to: { key: string; dir: string; who: Who };
  /** The side that gets the file: its list is read again after the copy. */
  target: 'a' | 'b';
  state: JobState;
  error?: string;
}

function JobIcon({ state }: { state: JobState }) {
  if (state === 'copying') return <Spinner />;
  if (state === 'done') return <Check size={16} aria-hidden className="icon-ok" />;
  if (state === 'failed') return <CircleAlert size={16} aria-hidden className="text-danger" />;
  return <Clock size={16} aria-hidden className="muted" />;
}

const LABEL: Record<JobState, string> = { waiting: 'Waits', copying: 'Copies', done: 'Done', failed: 'Failed' };

/** Two explorers side by side, and a queue of copies between the two machines. */
export function TransferPage({ route }: { route: Route }) {
  const { machines, toast } = useStore();
  const narrow = useNarrow();
  const [a, setA] = useState<Side | null>(null);
  const [b, setB] = useState<Side | null>(null);
  const [jobs, setJobs] = useState<Job[]>([]);
  const nextId = useRef(1);
  const running = useRef(false);
  const sorted = [...(machines ?? [])].sort((x, y) => x.name.localeCompare(y.name));

  // Start with the machines in the link, else the first two that answer.
  const pa = route.params.get('a');
  const pb = route.params.get('b');
  const pathA = route.params.get('pa') ?? '~';
  useEffect(() => {
    if (!machines) return;
    const ok = machines.filter(usable).sort((x, y) => x.name.localeCompare(y.name));
    const left = pa ?? ok[0]?.key;
    const right = pb ?? ok.find((m) => m.key !== left)?.key;
    setA((cur) => cur ?? (left ? { key: left, path: pa ? pathA : '~', who: {} } : null));
    setB((cur) => cur ?? (right ? { key: right, path: '~', who: {} } : null));
  }, [machines, pa, pb, pathA]);

  const paneA = usePane(a);
  const paneB = usePane(b);
  const nameOf = (key: string | undefined) => machines?.find((m) => m.key === key)?.name ?? 'the machine';

  // One copy at a time, in the sequence of the queue.
  useEffect(() => {
    if (running.current) return;
    const job = jobs.find((j) => j.state === 'waiting');
    if (!job) return;
    running.current = true;
    const set = (patch: Partial<Job>) => setJobs((js) => js.map((j) => (j.id === job.id ? { ...j, ...patch } : j)));
    set({ state: 'copying' });
    api.copy({ key: job.from.key, path: job.from.path }, { key: job.to.key, path: job.to.dir }, job.from.who, job.to.who)
      .then(() => set({ state: 'done' }))
      .catch((e: Error) => set({ state: 'failed', error: e.message }))
      .finally(() => {
        running.current = false;
        // Read the target folder again when it shows the folder of the copy.
        const pane = job.target === 'a' ? paneA : paneB;
        if (pane.data.listing?.path === job.to.dir) pane.load();
        setJobs((js) => [...js]);
      });
  }, [jobs, paneA, paneB]);

  const queue = (d: DragFiles, target: 'a' | 'b') => {
    const to = target === 'a' ? a : b;
    const toDir = (target === 'a' ? paneA : paneB).data.listing?.path;
    if (!to || !toDir) return;
    const files = d.entries.filter((e) => e.kind === 'file');
    const skipped = d.entries.length - files.length;
    if (skipped) toast(`${plural(skipped, 'folder')} not copied: the transfer copies files only.`, 'error');
    if (!files.length) return;
    setJobs((js) => [...js, ...files.map((f) => ({
      id: nextId.current++,
      name: f.name,
      from: { key: d.key, path: join(d.dir, f.name), who: d.who },
      to: { key: to.key, dir: toDir, who: to.who },
      target,
      state: 'waiting' as JobState,
    }))]);
  };

  const send = (from: 'a' | 'b') => {
    const side = from === 'a' ? a : b;
    const pane = from === 'a' ? paneA : paneB;
    const listing = pane.data.listing;
    if (!side || !listing) return;
    const entries = listing.entries.filter((e) => pane.data.sel.has(e.name));
    queue({ key: side.key, dir: listing.path, who: side.who, entries }, from === 'a' ? 'b' : 'a');
    pane.setData({ ...pane.data, sel: new Set() });
  };

  const selCount = (p: typeof paneA) => (p.data.listing?.entries ?? [])
    .filter((e) => p.data.sel.has(e.name) && e.kind === 'file').length;
  const ready = !!paneA.data.listing && !!paneB.data.listing;
  const nA = selCount(paneA);
  const nB = selCount(paneB);
  const open = jobs.filter((j) => j.state === 'waiting' || j.state === 'copying').length;
  const finished = jobs.length - open;

  return (
    <div className="page">
      <header className="page-head">
        <div>
          {!narrow && <h1>Transfer</h1>}
          <div className="muted">
            Copy files between two machines. Select files and use the arrows, or drag them to the other side.
          </div>
        </div>
      </header>

      <div className="transfer">
        <Explorer label="Left machine" side={a} setSide={setA} pane={paneA} machines={sorted}
          onDropFiles={(d) => queue(d, 'a')} />
        <div className="transfer-mid" role="group" aria-label="Copy">
          <button type="button" className="btn btn-primary" disabled={!ready || nA === 0}
            onClick={() => send('a')} title={`Copy the selected files to ${nameOf(b?.key)}`}
            aria-label={`Copy ${plural(nA, 'file')} to ${nameOf(b?.key)}`}>
            {narrow ? <><ArrowRight size={16} aria-hidden />Copy {nA || ''} to {nameOf(b?.key)}</> : <ArrowRight size={18} aria-hidden />}
          </button>
          <button type="button" className="btn btn-primary" disabled={!ready || nB === 0}
            onClick={() => send('b')} title={`Copy the selected files to ${nameOf(a?.key)}`}
            aria-label={`Copy ${plural(nB, 'file')} to ${nameOf(a?.key)}`}>
            {narrow ? <><ArrowLeft size={16} aria-hidden />Copy {nB || ''} to {nameOf(a?.key)}</> : <ArrowLeft size={18} aria-hidden />}
          </button>
        </div>
        <Explorer label="Right machine" side={b} setSide={setB} pane={paneB} machines={sorted}
          onDropFiles={(d) => queue(d, 'b')} />
      </div>

      <section className="card queue" aria-label="Transfer queue">
        <div className="queue-head">
          <strong>Queue</strong>
          <span className="muted">
            {jobs.length === 0 ? 'No copies yet.' : `${open} to do, ${finished} finished.`}
          </span>
          <span className="grow" />
          {finished > 0 && (
            <button type="button" className="btn btn-sm"
              onClick={() => setJobs((js) => js.filter((j) => j.state === 'waiting' || j.state === 'copying'))}>
              <X size={15} aria-hidden />Clear finished
            </button>
          )}
        </div>
        {jobs.length > 0 && (
          <div className="table-wrap queue-list">
            <table className="table table-compact">
              <thead>
                <tr>
                  <th scope="col">File</th>
                  <th scope="col">From</th>
                  <th scope="col">To</th>
                  <th scope="col">State</th>
                </tr>
              </thead>
              <tbody>
                {jobs.map((j) => (
                  <tr key={j.id}>
                    <th scope="row" className="entry-name">{j.name}</th>
                    <td>{nameOf(j.from.key)}</td>
                    <td><span>{nameOf(j.to.key)}</span> <span className="muted mono">{j.to.dir}</span></td>
                    <td>
                      <span className="row-gap" title={j.error}>
                        <JobIcon state={j.state} />{LABEL[j.state]}
                        {j.error && <span className="muted">{j.error}</span>}
                      </span>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>
    </div>
  );
}
