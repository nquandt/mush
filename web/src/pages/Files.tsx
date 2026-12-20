import { useCallback, useEffect, useRef, useState } from 'react';
import {
  ArrowLeft, ArrowRight, ArrowUp, Download, File, Folder, FolderPlus, Link2, Pencil, RefreshCw, Trash2, Upload,
} from 'lucide-react';
import { api } from '../api';
import { useStore } from '../store';
import type { Entry, Listing, Machine, Who } from '../types';
import { ago, bytes, crumbs, join, parent, plural, useNarrow, type Route } from '../util';
import { ConfirmDialog, ErrorNote, PathBadge, PromptDialog, Spinner, WhoPicker } from '../components/ui';

interface Side {
  key: string;
  path: string;
  who: Who;
}

interface PaneData {
  listing: Listing | null;
  loading: boolean;
  error: string | null;
  sel: Set<string>;
}

const EMPTY: PaneData = { listing: null, loading: false, error: null, sel: new Set() };

function usable(m: Machine) {
  return m.reachable && m.state === 'ok';
}

function EntryIcon({ kind }: { kind: Entry['kind'] }) {
  if (kind === 'folder') return <Folder size={16} aria-hidden className="icon-folder" />;
  if (kind === 'link') return <Link2 size={16} aria-hidden className="muted" />;
  return <File size={16} aria-hidden className="muted" />;
}

function usePane(side: Side | null) {
  const [data, setData] = useState<PaneData>(EMPTY);
  const seq = useRef(0);
  const load = useCallback(async (s: Side | null = side) => {
    if (!s?.key) return;
    const n = ++seq.current;
    setData((d) => ({ ...d, loading: true, error: null }));
    try {
      const listing = await api.list(s.key, s.path, s.who);
      if (n === seq.current) setData({ listing, loading: false, error: null, sel: new Set() });
    } catch (e) {
      if (n === seq.current) setData((d) => ({ ...d, loading: false, error: (e as Error).message }));
    }
  }, [side]);
  useEffect(() => { load(side); }, [side, load]);
  return { data, setData, load };
}

function Pane({ label, side, setSide, pane, machines, other, otherName, onCopied, copyDir }: {
  label: string;
  side: Side | null;
  setSide: (s: Side) => void;
  pane: ReturnType<typeof usePane>;
  machines: Machine[];
  other: { side: Side | null; listing: Listing | null };
  otherName: string;
  onCopied: () => void;
  copyDir: 'right' | 'left';
}) {
  const { toast, can } = useStore();
  const narrow = useNarrow();
  const { data, setData, load } = pane;
  const [dialog, setDialog] = useState<'mkdir' | 'rename' | 'remove' | null>(null);
  const [pathText, setPathText] = useState('');
  const [busy, setBusy] = useState(false);
  const fileInput = useRef<HTMLInputElement>(null);
  const listing = data.listing;
  const dir = listing?.path ?? side?.path ?? '';
  const entries = listing?.entries ?? [];
  const selected = entries.filter((e) => data.sel.has(e.name));
  const selFiles = selected.filter((e) => e.kind === 'file');
  const machine = machines.find((m) => m.key === side?.key);

  useEffect(() => { setPathText(listing?.path ?? side?.path ?? ''); }, [listing?.path, side?.path]);

  const open = (path: string) => side && setSide({ ...side, path });
  const toggle = (name: string) => {
    const sel = new Set(data.sel);
    if (sel.has(name)) sel.delete(name); else sel.add(name);
    setData({ ...data, sel });
  };
  const allOn = entries.length > 0 && entries.every((e) => data.sel.has(e.name));

  const run = async (what: () => Promise<void>) => {
    setBusy(true);
    try { await what(); } catch (e) { toast((e as Error).message, 'error'); } finally { setBusy(false); }
  };

  const copy = () => run(async () => {
    if (!side || !other.side || !other.listing) return;
    for (const f of selFiles) {
      await api.copy({ key: side.key, path: join(dir, f.name) }, { key: other.side.key, path: other.listing.path }, side.who);
    }
    toast(`Copied ${plural(selFiles.length, 'file')} to ${otherName}.`);
    onCopied();
  });

  const download = () => run(async () => {
    if (!side) return;
    for (const f of selFiles) {
      const blob = await api.read(side.key, join(dir, f.name), side.who);
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url; a.download = f.name;
      document.body.appendChild(a); a.click(); a.remove();
      setTimeout(() => URL.revokeObjectURL(url), 10_000);
    }
  });

  const upload = (files: FileList | null) => run(async () => {
    if (!side || !files?.length) return;
    for (const f of Array.from(files)) {
      await api.write(side.key, join(dir, f.name), side.who, f);
    }
    toast(`Uploaded ${plural(files.length, 'file')} to ${machine?.name ?? 'the machine'}.`);
    if (fileInput.current) fileInput.current.value = '';
    await load();
  });

  const otherReady = !!other.side?.key && !!other.listing;
  const CopyIcon = narrow ? ArrowRight : copyDir === 'right' ? ArrowRight : ArrowLeft;

  return (
    <section className="card pane" aria-label={label}>
      <div className="pane-head">
        <div className="row-gap">
          <label className="field field-inline">
            <span>Machine</span>
            <select className="input" value={side?.key ?? ''} onChange={(e) => {
              setSide({ key: e.target.value, path: '~', who: side?.who ?? {} });
            }}>
              <option value="" disabled>Choose a machine</option>
              {machines.map((m) => (
                <option key={m.key} value={m.key} disabled={!usable(m)}>
                  {m.name}{usable(m) ? '' : m.state !== 'ok' ? ` (${m.state})` : ' (no answer)'}
                </option>
              ))}
            </select>
          </label>
          {machine && <PathBadge machine={machine} />}
          <span className="grow" />
          {side && <WhoPicker who={side.who} disabledRoot={!can('root')}
            onChange={(who) => setSide({ ...side, who, path: '~' })} />}
        </div>

        {side && (
          <div className="pathbar">
            <button type="button" className="btn btn-icon btn-sm" aria-label="Up one folder" title="Up one folder"
              disabled={!listing} onClick={() => open(parent(dir))}><ArrowUp size={16} aria-hidden /></button>
            <form className="grow" onSubmit={(e) => { e.preventDefault(); if (pathText.trim()) open(pathText.trim()); }}>
              <input className="input input-mono" aria-label="Folder" value={pathText}
                onChange={(e) => setPathText(e.target.value)} spellCheck={false} />
            </form>
            <button type="button" className="btn btn-icon btn-sm" aria-label="Refresh" title="Refresh"
              onClick={() => load()} disabled={data.loading}>
              {data.loading ? <Spinner /> : <RefreshCw size={16} aria-hidden />}
            </button>
          </div>
        )}
        {listing && (
          <nav className="crumbs" aria-label="Folder path">
            {crumbs(listing.path).map((c, i, arr) => (
              <span key={c.path}>
                {i === arr.length - 1
                  ? <span aria-current="location">{c.name}</span>
                  : <button type="button" className="link-btn" onClick={() => open(c.path)}>{c.name}</button>}
                {i < arr.length - 1 && c.name !== '/' && c.name !== '\\' && <span className="crumb-sep">/</span>}
              </span>
            ))}
          </nav>
        )}

        {side && (
          <div className="row-gap">
            <button type="button" className="btn btn-sm" disabled={!listing || busy} onClick={() => setDialog('mkdir')}>
              <FolderPlus size={15} aria-hidden />New folder
            </button>
            <button type="button" className="btn btn-sm" disabled={!listing || busy} onClick={() => fileInput.current?.click()}>
              <Upload size={15} aria-hidden />Upload
            </button>
            <input ref={fileInput} type="file" multiple hidden onChange={(e) => upload(e.target.files)} />
            <button type="button" className="btn btn-sm" disabled={selFiles.length === 0 || busy} onClick={download}>
              <Download size={15} aria-hidden />Download
            </button>
            <button type="button" className="btn btn-sm" disabled={selected.length !== 1 || busy} onClick={() => setDialog('rename')}>
              <Pencil size={15} aria-hidden />Rename
            </button>
            <button type="button" className="btn btn-sm btn-danger-outline" disabled={selected.length === 0 || busy} onClick={() => setDialog('remove')}>
              <Trash2 size={15} aria-hidden />Remove
            </button>
          </div>
        )}
      </div>

      <ErrorNote text={data.error} />

      {!side ? (
        <div className="pad muted">Choose a machine for this side.</div>
      ) : (
        <div className="table-wrap pane-list">
          <table className="table table-compact">
            <thead>
              <tr>
                <th scope="col" className="col-check">
                  <input type="checkbox" aria-label="Select all" checked={allOn} disabled={!entries.length}
                    onChange={() => setData({ ...data, sel: allOn ? new Set() : new Set(entries.map((e) => e.name)) })} />
                </th>
                <th scope="col">Name</th>
                <th scope="col" className="num">Size</th>
                {!narrow && <th scope="col">Changed</th>}
              </tr>
            </thead>
            <tbody>
              {entries.map((e) => (
                <tr key={e.name} className={`clickable${data.sel.has(e.name) ? ' current' : ''}`}
                  onClick={() => (e.kind === 'folder' ? open(join(dir, e.name)) : toggle(e.name))}>
                  <td className="col-check" onClick={(ev) => ev.stopPropagation()}>
                    <label className="check-cell">
                      <input type="checkbox" checked={data.sel.has(e.name)} onChange={() => toggle(e.name)}
                        aria-label={`Select ${e.name}`} />
                    </label>
                  </td>
                  <th scope="row">
                    <span className="entry">
                      <EntryIcon kind={e.kind} />
                      {e.kind === 'folder'
                        ? <button type="button" className="link-btn" onClick={(ev) => { ev.stopPropagation(); open(join(dir, e.name)); }}>{e.name}</button>
                        : <span className="entry-name">{e.name}</span>}
                    </span>
                  </th>
                  <td className="num">{e.kind === 'file' ? bytes(e.size) : ''}</td>
                  {!narrow && <td>{ago(e.changed)}</td>}
                </tr>
              ))}
              {listing && entries.length === 0 && (
                <tr><td colSpan={4} className="pad muted">This folder is empty.</td></tr>
              )}
              {!listing && data.loading && (
                <tr><td colSpan={4} className="pad muted"><Spinner /> Reading the folder…</td></tr>
              )}
            </tbody>
          </table>
        </div>
      )}

      {side && (
        <div className="pane-foot">
          <button type="button" className="btn btn-primary" disabled={selFiles.length === 0 || !otherReady || busy}
            onClick={copy} title={selected.length > selFiles.length ? 'Only files are copied; folders are left out.' : undefined}>
            {busy ? <Spinner /> : <CopyIcon size={16} aria-hidden />}
            {selFiles.length ? `Copy ${plural(selFiles.length, 'file')} to ${otherName}` : `Select files to copy to ${otherName}`}
          </button>
        </div>
      )}

      {dialog === 'mkdir' && side && (
        <PromptDialog title="New folder" label={`Name of the new folder in ${dir}`} okText="Make the folder" mono
          onClose={() => setDialog(null)}
          onOk={(name) => run(async () => { await api.mkdir(side.key, join(dir, name), side.who); await load(); })} />
      )}
      {dialog === 'rename' && side && selected[0] && (
        <PromptDialog title={`Rename ${selected[0].name}`} label="New name" initial={selected[0].name} okText="Rename" mono
          onClose={() => setDialog(null)}
          onOk={(name) => run(async () => {
            await api.renameFile(side.key, join(dir, selected[0].name), join(dir, name), side.who);
            await load();
          })} />
      )}
      {dialog === 'remove' && side && (
        <ConfirmDialog danger title={`Remove ${selected.length === 1 ? selected[0].name : plural(selected.length, 'item')}?`}
          okText="Remove"
          text={<>
            {selected.some((e) => e.kind === 'folder')
              ? 'Folders are removed with all their content. '
              : ''}
            This cannot be undone. On {machine?.name}: {selected.map((e) => e.name).join(', ')}
          </>}
          onClose={() => setDialog(null)}
          onOk={() => run(async () => {
            for (const e of selected) await api.removeFile(side.key, join(dir, e.name), e.kind === 'folder', side.who);
            await load();
          })} />
      )}
    </section>
  );
}

export function FilesPage({ route }: { route: Route }) {
  const { machines } = useStore();
  const narrow = useNarrow();
  const [a, setA] = useState<Side | null>(null);
  const [b, setB] = useState<Side | null>(null);
  const sorted = [...(machines ?? [])].sort((x, y) => x.name.localeCompare(y.name));

  // Start with the machines given in the link, else the first two that answer.
  const pa = route.params.get('a');
  const pb = route.params.get('b');
  useEffect(() => {
    if (!machines) return;
    const ok = machines.filter(usable).sort((x, y) => x.name.localeCompare(y.name));
    setA((cur) => cur ?? (pa ? { key: pa, path: '~', who: {} } : ok[0] ? { key: ok[0].key, path: '~', who: {} } : null));
    setB((cur) => cur ?? (pb ? { key: pb, path: '~', who: {} }
      : ok.find((m) => m.key !== (pa ?? ok[0]?.key)) ? { key: ok.find((m) => m.key !== (pa ?? ok[0]?.key))!.key, path: '~', who: {} } : null));
  }, [machines, pa, pb]);

  const paneA = usePane(a);
  const paneB = usePane(b);
  const nameOf = (s: Side | null) => machines?.find((m) => m.key === s?.key)?.name ?? 'the other side';

  return (
    <div className="page">
      <header className="page-head">
        <div>
          {!narrow && <h1>Files</h1>}
          <div className="muted">Each side is a machine. A copy goes from one machine to the other.</div>
        </div>
      </header>
      <div className="panes">
        <Pane label="Left side" side={a} setSide={setA} pane={paneA} machines={sorted}
          other={{ side: b, listing: paneB.data.listing }} otherName={nameOf(b)}
          onCopied={() => paneB.load()} copyDir="right" />
        <Pane label="Right side" side={b} setSide={setB} pane={paneB} machines={sorted}
          other={{ side: a, listing: paneA.data.listing }} otherName={nameOf(a)}
          onCopied={() => paneA.load()} copyDir="left" />
      </div>
    </div>
  );
}
