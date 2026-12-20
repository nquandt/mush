import { useCallback, useEffect, useState } from 'react';
import { BadgeCheck } from 'lucide-react';
import { api } from '../api';
import { useStore } from '../store';
import type { Releases } from '../types';
import { useNarrow } from '../util';
import { ConfirmDialog, ErrorNote, Spinner } from '../components/ui';

/** Compare dotted versions; null sorts first. */
function cmp(a: string | null, b: string | null): number {
  if (a === b) return 0;
  if (a === null) return -1;
  if (b === null) return 1;
  const pa = a.split(/[.-]/).map((x) => Number(x) || 0);
  const pb = b.split(/[.-]/).map((x) => Number(x) || 0);
  for (let i = 0; i < Math.max(pa.length, pb.length); i++) {
    const d = (pa[i] ?? 0) - (pb[i] ?? 0);
    if (d) return d;
  }
  return 0;
}

export function ReleasesPage() {
  const { can, toast, refreshMachines } = useStore();
  const narrow = useNarrow();
  const [rel, setRel] = useState<Releases | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [version, setVersion] = useState('');
  const [ask, setAsk] = useState<string | null | undefined>(undefined);

  const load = useCallback(() => {
    api.releases().then((r) => { setRel(r); setErr(null); }).catch((e: Error) => setErr(e.message));
  }, []);
  useEffect(load, [load]);

  const approved = rel?.approved ?? null;
  const machines = [...(rel?.machines ?? [])].sort((a, b) => a.name.localeCompare(b.name));
  const onIt = machines.filter((m) => approved && m.version === approved).length;

  return (
    <div className="page">
      <header className="page-head">
        <div>
          {!narrow && <h1>Releases</h1>}
          <div className="muted">You approve a version one time. The machines then update to it.</div>
        </div>
      </header>

      <ErrorNote text={err} />

      <section className="card pad stack" aria-label="Approved version">
        <div className="approved">
          <BadgeCheck size={28} aria-hidden className="icon-yes" />
          <div>
            <div className="muted-small">Approved version</div>
            <div className="big">{rel ? (approved ?? 'None yet') : '…'}</div>
          </div>
          {approved && rel && <div className="muted">{onIt} of {machines.length} machines have it.</div>}
        </div>
        {can('manage') ? (
          <div className="row-gap align-end">
            <label className="field">
              <span>Version to approve</span>
              <input className="input input-mono" placeholder="newest" value={version}
                onChange={(e) => setVersion(e.target.value)} spellCheck={false} />
            </label>
            <button type="button" className="btn btn-primary" onClick={() => setAsk(version.trim() || null)}>
              {version.trim() ? `Approve ${version.trim()}` : 'Approve the newest release'}
            </button>
          </div>
        ) : <p className="muted-p">Only a device with the Manage right can approve a version.</p>}
      </section>

      <section className="card" aria-label="Machine versions">
        <div className="card-head"><h2>Version of each machine</h2></div>
        {!rel ? <div className="pad muted"><Spinner /> Loading…</div> : (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr><th scope="col">Machine</th><th scope="col">Version</th><th scope="col">State</th></tr>
              </thead>
              <tbody>
                {machines.map((m) => {
                  const c = approved ? cmp(m.version, approved) : 0;
                  return (
                    <tr key={m.key}>
                      <th scope="row">{m.name}</th>
                      <td className="mono">{m.version ?? <span className="muted">Unknown</span>}</td>
                      <td>
                        {!approved ? <span className="muted">No version approved</span>
                          : m.version === null ? <span className="muted">Unknown</span>
                            : c === 0 ? <span className="badge badge-ok">Approved version</span>
                              : c < 0 ? <span className="badge badge-warn">Older, waits to update</span>
                                : <span className="muted">Newer than approved</span>}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </section>

      {ask !== undefined && (
        <ConfirmDialog title={ask ? `Approve ${ask}?` : 'Approve the newest release?'}
          okText="Approve"
          text="Each machine installs it only when it carries the signature of the project and your approval."
          onClose={() => setAsk(undefined)}
          onOk={async () => {
            try {
              await api.approve(ask);
              toast('The version is approved.');
              setVersion('');
              load();
              refreshMachines();
            } catch (e) { toast((e as Error).message, 'error'); }
          }} />
      )}
    </div>
  );
}
