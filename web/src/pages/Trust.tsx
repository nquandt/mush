import { useCallback, useEffect, useState } from 'react';
import { Check, Minus, Plus, XCircle } from 'lucide-react';
import { api } from '../api';
import { useStore } from '../store';
import type { Cap, Invite, Trust } from '../types';
import { osLabel, plural, shortKey, until, useNarrow, useRoute, when } from '../util';
import { ConfirmDialog, CopyButton, Dialog, ErrorNote, Spinner } from '../components/ui';
import { ConfirmNew } from '../components/MachineDetail';

const CAPS: { cap: Cap; label: string }[] = [
  { cap: 'view', label: 'View' },
  { cap: 'user', label: 'User' },
  { cap: 'root', label: 'Root' },
  { cap: 'manage', label: 'Manage' },
];

function InviteDialog({ onClose, onMade }: { onClose: () => void; onMade: () => void }) {
  const { toast } = useStore();
  const [uses, setUses] = useState(1);
  const [hours, setHours] = useState(1);
  const [tags, setTags] = useState('');
  const [busy, setBusy] = useState(false);
  const [made, setMade] = useState<Invite | null>(null);

  const make = async () => {
    setBusy(true);
    try {
      const inv = await api.invite(uses, hours, tags.split(',').map((t) => t.trim()).filter(Boolean));
      setMade(inv);
      onMade();
    } catch (e) { toast((e as Error).message, 'error'); } finally { setBusy(false); }
  };

  if (made) {
    return (
      <Dialog wide title="Add a machine" onClose={onClose}
        actions={<button type="button" className="btn btn-primary" onClick={onClose}>Done</button>}>
        <div className="stack">
          <p className="muted-p">Run one of these commands on the new machine. The invite works {until(made.expires)}
            {uses > 1 ? ` for ${uses} machines` : ' for one machine'}. The machine then shows a check code; confirm it here.</p>
          <div className="cmd">
            <div className="cmd-head"><strong>Linux and macOS</strong><CopyButton text={made.linux} /></div>
            <pre className="out">{made.linux}</pre>
          </div>
          <div className="cmd">
            <div className="cmd-head"><strong>Windows (PowerShell as Administrator)</strong><CopyButton text={made.windows} /></div>
            <pre className="out">{made.windows}</pre>
          </div>
          <div className="cmd">
            <div className="cmd-head"><strong>The invite alone</strong><CopyButton text={made.invite} /></div>
            <pre className="out">{made.invite}</pre>
          </div>
        </div>
      </Dialog>
    );
  }

  return (
    <Dialog title="Make an invite" onClose={onClose} actions={<>
      <button type="button" className="btn" onClick={onClose}>Cancel</button>
      <button type="button" className="btn btn-primary" disabled={busy} onClick={make}>
        {busy && <Spinner />}Make the invite
      </button>
    </>}>
      <div className="stack">
        <div className="row-gap">
          <label className="field">
            <span>Machines it can add</span>
            <input className="input input-num" type="number" min={1} max={100} value={uses}
              onChange={(e) => setUses(Math.max(1, Number(e.target.value) || 1))} />
          </label>
          <label className="field">
            <span>Works for (hours)</span>
            <input className="input input-num" type="number" min={1} max={168} value={hours}
              onChange={(e) => setHours(Math.max(1, Number(e.target.value) || 1))} />
          </label>
        </div>
        <label className="field">
          <span>Tags for the new machines (commas between)</span>
          <input className="input" value={tags} placeholder="lab, linux" onChange={(e) => setTags(e.target.value)} />
        </label>
      </div>
    </Dialog>
  );
}

export function TrustPage() {
  const { state, machines, can, toast } = useStore();
  const route = useRoute();
  const narrow = useNarrow();
  const [trust, setTrust] = useState<Trust | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [dialog, setDialog] = useState<'invite' | 'close' | null>(route.params.get('invite') ? 'invite' : null);

  const load = useCallback(() => {
    api.trust().then((t) => { setTrust(t); setErr(null); }).catch((e: Error) => setErr(e.message));
  }, []);
  useEffect(load, [load]);

  const fresh = (machines ?? []).filter((m) => m.state === 'new');
  const now = Date.now();
  const openInvites = (trust?.invites ?? []).filter((i) => !i.closed && i.expires > now && i.used < i.uses);
  const manage = can('manage');

  return (
    <div className="page">
      <header className="page-head">
        <div>
          {!narrow && <h1>Trust</h1>}
          <div className="muted">The keys that own and control this mesh.</div>
        </div>
        {manage && (
          <div className="row-gap">
            <button type="button" className="btn btn-primary" onClick={() => setDialog('invite')}>
              <Plus size={16} aria-hidden />Make an invite
            </button>
            <button type="button" className="btn" disabled={openInvites.length === 0} onClick={() => setDialog('close')}>
              <XCircle size={16} aria-hidden />Close the invites
            </button>
          </div>
        )}
      </header>

      <ErrorNote text={err} />

      {fresh.length > 0 && (
        <section className="card pad stack" aria-label="New machines">
          <h2>New machines to confirm</h2>
          <div className="new-grid">
            {fresh.map((m) => (
              <div key={m.key} className="new-item">
                <div><strong>{m.name}</strong> <span className="muted-small">{osLabel(m.os)} · {m.short}</span></div>
                <ConfirmNew machine={m} />
              </div>
            ))}
          </div>
        </section>
      )}

      <section className="card" aria-label="Controllers">
        <div className="card-head">
          <h2>Devices that can control machines</h2>
        </div>
        {!trust ? <div className="pad muted"><Spinner /> Loading…</div> : (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th scope="col">Device</th>
                  {CAPS.map((c) => <th key={c.cap} scope="col" className="center">{c.label}</th>)}
                  <th scope="col">Key</th>
                </tr>
              </thead>
              <tbody>
                {trust.controllers.map((c) => (
                  <tr key={c.key} className={c.removed ? 'removed' : undefined}>
                    <th scope="row">
                      {c.name}{' '}
                      {c.me && <span className="badge badge-ok">This device</span>}{' '}
                      {c.removed && <span className="badge badge-hold">Removed</span>}
                    </th>
                    {CAPS.map(({ cap, label }) => (
                      <td key={cap} className="center">
                        {c.caps.includes(cap)
                          ? <Check size={18} aria-label={`${label}: yes`} className="icon-yes" />
                          : <Minus size={18} aria-label={`${label}: no`} className="muted" />}
                      </td>
                    ))}
                    <td className="mono" title={c.key}>{shortKey(c.key)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>

      <section className="card" aria-label="Invites">
        <div className="card-head">
          <h2>Invites</h2>
          <span className="muted-small">{plural(openInvites.length, 'open invite')}</span>
        </div>
        {!trust ? null : trust.invites.length === 0 ? (
          <div className="pad muted">No invites yet.</div>
        ) : (
          <div className="table-wrap">
            <table className="table">
              <thead>
                <tr>
                  <th scope="col">Invite</th>
                  <th scope="col">Used</th>
                  <th scope="col">Ends</th>
                  <th scope="col">Tags</th>
                  <th scope="col">State</th>
                </tr>
              </thead>
              <tbody>
                {[...trust.invites].sort((x, y) => y.expires - x.expires).map((i) => {
                  const st = i.closed ? 'Closed' : i.expires <= now ? 'Ended' : i.used >= i.uses ? 'Used up' : 'Open';
                  return (
                    <tr key={i.key}>
                      <td className="mono" title={i.key}>{shortKey(i.key)}</td>
                      <td>{i.used} of {i.uses}</td>
                      <td>{i.expires > now ? until(i.expires) : when(i.expires)}</td>
                      <td>{i.tags.length ? i.tags.join(', ') : <span className="muted">None</span>}</td>
                      <td>{st === 'Open' ? <span className="badge badge-ok">Open</span> : <span className="muted">{st}</span>}</td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
      </section>

      <section className="card pad stack" aria-label="Mesh">
        <h2>Mesh</h2>
        <dl className="dl">
          <dt>Name</dt><dd>{state?.mesh.name ?? '…'}</dd>
          <dt>Mesh ID</dt><dd className="mono wrap">{state?.mesh.id ?? '…'}</dd>
          <dt>Root key</dt>
          <dd className="key-row">
            <span className="mono wrap">{trust?.root ?? '…'}</span>
            {trust && <CopyButton text={trust.root} />}
          </dd>
        </dl>
        <p className="muted-p">The root key owns the mesh. Its 24 words are on no machine.</p>
      </section>

      {dialog === 'invite' && <InviteDialog onClose={() => setDialog(null)} onMade={load} />}
      {dialog === 'close' && (
        <ConfirmDialog title="Close all open invites?" okText="Close the invites"
          text={`${plural(openInvites.length, 'open invite')} stop working. Machines that joined stay.`}
          onClose={() => setDialog(null)}
          onOk={async () => {
            try { await api.closeInvites(); toast('The invites are closed.'); load(); } catch (e) { toast((e as Error).message, 'error'); }
          }} />
      )}
    </div>
  );
}
