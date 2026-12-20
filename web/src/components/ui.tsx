import { useEffect, useRef, useState, type ReactNode } from 'react';
import { Check, Copy, X } from 'lucide-react';
import type { Machine, Who } from '../types';
import { copyText, pathOf, type PathLabel } from '../util';

// ---------- path (local / direct / relay / no answer) ----------

const PATH_TEXT: Record<PathLabel, string> = {
  local: 'Local',
  direct: 'Direct',
  relay: 'Relay',
  none: 'No answer',
  checking: 'Checking',
};

const PATH_TITLE: Record<PathLabel, string> = {
  local: 'This machine',
  direct: 'A direct connection',
  relay: 'Through a relay. No direct path now; this is slower.',
  none: 'The machine does not answer now',
  checking: 'The portal asks the machine now',
};

/** Small line icon: thick = local, thin = direct, dashed with box = relay, open = none. */
function PathIcon({ kind }: { kind: PathLabel }) {
  const c = kind === 'relay' ? 'var(--warn-text)' : kind === 'none' || kind === 'checking' ? 'var(--text-muted)' : 'var(--accent)';
  return (
    <svg width="28" height="12" viewBox="0 0 28 12" aria-hidden="true" className="path-icon">
      {kind === 'none' || kind === 'checking' ? (
        <>
          <circle cx="4.5" cy="6" r="3" fill="none" stroke={c} strokeWidth="1.5" />
          <circle cx="23.5" cy="6" r="3" fill="none" stroke={c} strokeWidth="1.5" />
        </>
      ) : (
        <>
          <line x1="4.5" y1="6" x2="23.5" y2="6" stroke={c}
            strokeWidth={kind === 'local' ? 4 : 1.5}
            strokeDasharray={kind === 'relay' ? '2 2' : undefined} />
          {kind === 'relay' && (
            <rect x="10.5" y="2.5" width="7" height="7" fill="var(--surface)" stroke={c} strokeWidth="1.5" />
          )}
          <circle cx="4.5" cy="6" r="3" fill={c} />
          <circle cx="23.5" cy="6" r="3" fill={c} />
        </>
      )}
    </svg>
  );
}

export function PathBadge({ machine }: { machine: Machine }) {
  const kind = pathOf(machine);
  return (
    <span className={`path path-${kind}`} title={PATH_TITLE[kind]}>
      <PathIcon kind={kind} />
      {PATH_TEXT[kind]}
    </span>
  );
}

export function StateBadge({ machine }: { machine: Machine }) {
  if (machine.state === 'new') return <span className="badge badge-warn">New</span>;
  if (machine.state === 'hold') return <span className="badge badge-hold" title="On hold: the machine takes no commands">On hold</span>;
  return null;
}

// ---------- buttons ----------

export function CopyButton({ text, label = 'Copy' }: { text: string; label?: string }) {
  const [done, setDone] = useState(false);
  return (
    <button type="button" className="btn btn-sm" onClick={async () => {
      if (await copyText(text)) { setDone(true); setTimeout(() => setDone(false), 1500); }
    }}>
      {done ? <Check size={15} aria-hidden /> : <Copy size={15} aria-hidden />}
      {done ? 'Copied' : label}
    </button>
  );
}

// ---------- account picker ----------

export function WhoPicker({ who, onChange, id, disabledRoot }: {
  who: Who; onChange: (w: Who) => void; id?: string; disabledRoot?: boolean;
}) {
  const mode = who.root ? 'root' : who.user ? 'user' : 'default';
  const [name, setName] = useState(who.user ?? '');
  return (
    <span className="who">
      <select id={id} className="input" value={mode} aria-label="Account" onChange={(e) => {
        const v = e.target.value;
        if (v === 'root') onChange({ root: true });
        else if (v === 'user') onChange({ user: name || null });
        else onChange({});
      }}>
        <option value="default">Default account</option>
        <option value="root" disabled={disabledRoot}>root</option>
        <option value="user">Named account…</option>
      </select>
      {mode === 'user' && (
        <input className="input input-mono who-name" aria-label="Account name" placeholder="name"
          value={name} onChange={(e) => { setName(e.target.value); onChange({ user: e.target.value || null }); }} />
      )}
    </span>
  );
}

// ---------- dialog ----------

export function Dialog({ title, children, onClose, actions, wide }: {
  title: string; children?: ReactNode; onClose: () => void; actions: ReactNode; wide?: boolean;
}) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const d = ref.current;
    if (d && !d.open) d.showModal();
  }, []);
  return (
    <dialog ref={ref} className={`dialog${wide ? ' dialog-wide' : ''}`} onClose={onClose}
      onCancel={(e) => { e.preventDefault(); onClose(); }} aria-label={title}>
      <div className="dialog-head">
        <h2>{title}</h2>
        <button type="button" className="btn btn-icon btn-ghost" aria-label="Close" onClick={onClose}>
          <X size={18} aria-hidden />
        </button>
      </div>
      <div className="dialog-body">{children}</div>
      <div className="dialog-actions">{actions}</div>
    </dialog>
  );
}

/** Ask a short text (name of a folder, a new name). */
export function PromptDialog({ title, label, initial = '', okText, onOk, onClose, mono, allowEmpty }: {
  title: string; label: string; initial?: string; okText: string;
  onOk: (v: string) => void | Promise<void>; onClose: () => void; mono?: boolean; allowEmpty?: boolean;
}) {
  const [v, setV] = useState(initial);
  const [busy, setBusy] = useState(false);
  const submit = async () => {
    if (!v.trim() && !allowEmpty) return;
    setBusy(true);
    try { await onOk(v.trim()); onClose(); } finally { setBusy(false); }
  };
  return (
    <Dialog title={title} onClose={onClose} actions={<>
      <button type="button" className="btn" onClick={onClose}>Cancel</button>
      <button type="button" className="btn btn-primary" disabled={busy || (!v.trim() && !allowEmpty)} onClick={submit}>{okText}</button>
    </>}>
      <label className="field">
        <span>{label}</span>
        <input autoFocus className={`input${mono ? ' input-mono' : ''}`} value={v}
          onChange={(e) => setV(e.target.value)}
          onKeyDown={(e) => { if (e.key === 'Enter') submit(); }} />
      </label>
    </Dialog>
  );
}

export function ConfirmDialog({ title, text, okText, danger, onOk, onClose }: {
  title: string; text: ReactNode; okText: string; danger?: boolean;
  onOk: () => void | Promise<void>; onClose: () => void;
}) {
  const [busy, setBusy] = useState(false);
  return (
    <Dialog title={title} onClose={onClose} actions={<>
      <button type="button" className="btn" onClick={onClose} autoFocus>Cancel</button>
      <button type="button" className={`btn ${danger ? 'btn-danger' : 'btn-strong'}`} disabled={busy}
        onClick={async () => { setBusy(true); try { await onOk(); onClose(); } finally { setBusy(false); } }}>
        {okText}
      </button>
    </>}>
      <p className="muted-p">{text}</p>
    </Dialog>
  );
}

export function ErrorNote({ text }: { text: string | null | undefined }) {
  if (!text) return null;
  return <div className="note note-error" role="alert">{text}</div>;
}

export function Spinner({ label = 'Loading' }: { label?: string }) {
  return <span className="spinner" role="status" aria-label={label} />;
}
