import { useCallback, useEffect, useRef, useState, type DragEvent, type ReactNode } from 'react';
import {
  ArrowUp, Download, File, Folder, FolderPlus, Link2, Pencil, RefreshCw, Trash2, Upload,
} from 'lucide-react';
import { api } from '../api';
import { useStore } from '../store';
import type { Entry, Listing, Machine, Who } from '../types';
import { ago, bytes, crumbs, join, parent, plural, useNarrow } from '../util';
import { ConfirmDialog, ErrorNote, PathBadge, PromptDialog, Spinner, WhoPicker } from './ui';

/** A machine, a folder on it, and the account that reads it. */
export interface Side {
  key: string;
  path: string;
  who: Who;
}

export interface PaneData {
  listing: Listing | null;
  loading: boolean;
  error: string | null;
  sel: Set<string>;
}

/** What a drag of rows from an explorer carries. */
export interface DragFiles {
  key: string;
  dir: string;
  who: Who;
  entries: Entry[];
}

const DRAG_TYPE = 'application/x-mush-files';
const EMPTY: PaneData = { listing: null, loading: false, error: null, sel: new Set() };

export function usable(m: Machine) {
  return m.reachable && m.state === 'ok';
}

function EntryIcon({ kind }: { kind: Entry['kind'] }) {
  if (kind === 'folder') return <Folder size={16} aria-hidden className="icon-folder" />;
  if (kind === 'link') return <Link2 size={16} aria-hidden className="muted" />;
  return <File size={16} aria-hidden className="muted" />;
}

export function usePane(side: Side | null) {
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

export type Pane = ReturnType<typeof usePane>;

/**
 * A file explorer for one machine: a folder list with a path bar and the usual actions.
 * Files from the computer can be dropped on it (upload). With `onDropFiles`, rows dragged
 * from another explorer can be dropped on it too.
 */
export function Explorer({ label, side, setSide, pane, machines, onDropFiles, tall, extra }: {
  label: string;
  side: Side | null;
  setSide: (s: Side) => void;
  pane: Pane;
  machines: Machine[];
  onDropFiles?: (d: DragFiles) => void;
  /** Use the height of the window (the Files page). */
  tall?: boolean;
  /** More buttons at the end of the action row. */
  extra?: ReactNode;
}) {
  const { toast, can } = useStore();
  const narrow = useNarrow();
  const { data, setData, load } = pane;
  const [dialog, setDialog] = useState<'mkdir' | 'rename' | 'remove' | null>(null);
  const [pathText, setPathText] = useState('');
  const [busy, setBusy] = useState(false);
  const [over, setOver] = useState(false);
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

  const upload = (files: FileList | File[] | null) => run(async () => {
    const list = Array.from(files ?? []);
    if (!side || !listing || !list.length) return;
    for (const f of list) {
      await api.write(side.key, join(dir, f.name), side.who, f);
    }
    toast(`Uploaded ${plural(list.length, 'file')} to ${machine?.name ?? 'the machine'}.`);
    if (fileInput.current) fileInput.current.value = '';
    await load();
  });

  // ---- drag and drop ----
  const dragRow = (ev: DragEvent, e: Entry) => {
    if (!side) return;
    // A drag of a row that is not selected moves only that row.
    const list = data.sel.has(e.name) ? selected : [e];
    const d: DragFiles = { key: side.key, dir, who: side.who, entries: list };
    ev.dataTransfer.setData(DRAG_TYPE, JSON.stringify(d));
    ev.dataTransfer.effectAllowed = 'copy';
  };
  const accepts = (ev: DragEvent) => {
    const types = Array.from(ev.dataTransfer.types);
    return types.includes('Files') || (!!onDropFiles && types.includes(DRAG_TYPE));
  };
  const dragOver = (ev: DragEvent) => {
    if (!listing || !accepts(ev)) return;
    ev.preventDefault();
    ev.dataTransfer.dropEffect = 'copy';
    setOver(true);
  };
  const drop = (ev: DragEvent) => {
    setOver(false);
    if (!listing || !accepts(ev)) return;
    ev.preventDefault();
    const own = ev.dataTransfer.getData(DRAG_TYPE);
    if (own) {
      const d = JSON.parse(own) as DragFiles;
      if (d.key === side?.key && d.dir === dir) return;
      onDropFiles?.(d);
    } else {
      upload(ev.dataTransfer.files);
    }
  };

  return (
    <section className={`card pane${over ? ' drop-over' : ''}`} aria-label={label}
      onDragOver={dragOver} onDragLeave={(ev) => {
        if (!ev.currentTarget.contains(ev.relatedTarget as Node | null)) setOver(false);
      }} onDrop={drop}>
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
            {busy && <Spinner />}
            {extra && <><span className="grow" />{extra}</>}
          </div>
        )}
      </div>

      <ErrorNote text={data.error} />

      {!side ? (
        <div className="pad muted">Choose a machine.</div>
      ) : (
        <div className={`table-wrap pane-list${tall ? ' pane-list-tall' : ''}`}>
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
                  draggable={!narrow} onDragStart={(ev) => dragRow(ev, e)}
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
                <tr><td colSpan={4} className="pad muted">This folder is empty. Drop files here to upload them.</td></tr>
              )}
              {!listing && data.loading && (
                <tr><td colSpan={4} className="pad muted"><Spinner /> Reading the folder…</td></tr>
              )}
            </tbody>
          </table>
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
