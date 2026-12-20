import { Suspense, useState } from 'react';
import { ArrowUpRight, FolderOpen, Pencil, Play, ShieldAlert, Tag, TerminalSquare, Trash2 } from 'lucide-react';
import { api } from '../api';
import { useStore } from '../store';
import type { Machine, Who } from '../types';
import { ago, go, osLabel, pathOf } from '../util';
import { ConfirmDialog, PathBadge, PromptDialog, StateBadge } from './ui';
import { LazyTerminal } from './LazyTerminal';

/** Check code and Confirm button for a new machine. */
export function ConfirmNew({ machine }: { machine: Machine }) {
  const { can, refreshMachines, toast } = useStore();
  const [ask, setAsk] = useState<'remove' | null>(null);
  const [busy, setBusy] = useState(false);
  return (
    <div className="confirm-new">
      <div>
        <div className="muted-small">Check code</div>
        <div className="code-big">{machine.code}</div>
      </div>
      <p className="muted-p">Is this your machine? Its installer showed the same code on its screen.</p>
      {can('manage') ? (
        <div className="row-gap">
          <button type="button" className="btn btn-primary" disabled={busy} onClick={async () => {
            setBusy(true);
            try {
              await api.confirm([machine.key]);
              toast(`${machine.name} is confirmed.`);
              await refreshMachines();
            } catch (e) { toast((e as Error).message, 'error'); } finally { setBusy(false); }
          }}>Confirm</button>
          <button type="button" className="btn btn-danger-outline" onClick={() => setAsk('remove')}>No, remove it</button>
        </div>
      ) : <p className="muted-p">Only a device with the Manage right can confirm it.</p>}
      {ask === 'remove' && <RemoveDialog machine={machine} onClose={() => setAsk(null)} />}
    </div>
  );
}

function RemoveDialog({ machine, onClose }: { machine: Machine; onClose: () => void }) {
  const { refreshMachines, toast } = useStore();
  return (
    <ConfirmDialog title={`Remove ${machine.name}?`} danger okText={`Remove ${machine.name}`}
      text="Its key never works again. To come back, it must join as a new machine."
      onClose={onClose}
      onOk={async () => {
        try {
          await api.remove(machine.key);
          toast(`${machine.name} is removed.`);
          await refreshMachines();
          go('/machines');
        } catch (e) { toast((e as Error).message, 'error'); }
      }} />
  );
}

/**
 * Detail of one machine. `panel` is the side panel beside the list (with the corner
 * arrow to the full page); otherwise the full page with its shell.
 */
export function MachineDetail({ machine, panel, initialShell }: { machine: Machine; panel?: boolean; initialShell?: Who | null }) {
  const { can, refreshMachines, toast, setSelected } = useStore();
  const [dialog, setDialog] = useState<'rename' | 'tags' | 'remove' | 'root' | null>(null);
  const [shellWho, setShellWho] = useState<Who | null>(initialShell ?? null);
  const usable = machine.reachable && machine.state === 'ok';
  const kind = pathOf(machine);

  const openShell = (who: Who) => {
    if (panel) go(`/machines/${encodeURIComponent(machine.key)}?shell=${who.root ? 'root' : 'default'}`);
    else setShellWho(who);
  };

  return (
    <div className="detail">
      <div className="detail-head">
        <div className="min0">
          <h2 className="detail-title">{machine.name} <StateBadge machine={machine} /></h2>
          <div className="muted">{osLabel(machine.os)}</div>
        </div>
        {panel && (
          <a className="btn btn-icon" href={`#/machines/${encodeURIComponent(machine.key)}`}
            aria-label="Open the full page" title="Open the full page">
            <ArrowUpRight size={18} aria-hidden />
          </a>
        )}
      </div>

      {machine.state === 'new' && <ConfirmNew machine={machine} />}

      <div>
        <PathBadge machine={machine} />
        {kind === 'relay' && <div className="muted-small mt4">No direct path now. This is slower.</div>}
        {kind === 'none' && <div className="muted-small mt4">Last contact {ago(machine.heard)}.</div>}
      </div>

      <dl className="dl">
        <dt>Key</dt><dd className="mono">{machine.short}</dd>
        <dt>Version</dt><dd>{machine.version ?? 'Unknown'}</dd>
        <dt>Tags</dt><dd>{machine.tags.length ? machine.tags.join(', ') : 'None'}</dd>
        <dt>Last contact</dt><dd>{ago(machine.heard)}</dd>
        <dt>State</dt><dd>{machine.state === 'ok' ? 'Confirmed' : machine.state === 'new' ? 'Waits for you to confirm' : 'On hold'}</dd>
      </dl>

      {machine.state === 'hold' && (
        <p className="note">This machine is on hold. It takes no commands until it is confirmed again.</p>
      )}

      <div className="actions-grid">
        <button type="button" className="btn btn-primary" disabled={!usable || !can('user')}
          onClick={() => openShell({})}>
          <TerminalSquare size={16} aria-hidden />Open a shell
        </button>
        <button type="button" className="btn btn-root" disabled={!usable || !can('root')}
          onClick={() => setDialog('root')}>
          <ShieldAlert size={16} aria-hidden />Root shell
        </button>
        <button type="button" className="btn" disabled={!usable}
          onClick={() => go(`/files?a=${encodeURIComponent(machine.key)}`)}>
          <FolderOpen size={16} aria-hidden />Files
        </button>
        <button type="button" className="btn" disabled={!usable}
          onClick={() => { setSelected(new Set([machine.key])); go('/run'); }}>
          <Play size={16} aria-hidden />Run a command
        </button>
      </div>

      {can('manage') && (
        <div className="row-gap">
          <button type="button" className="btn btn-sm" onClick={() => setDialog('rename')}><Pencil size={14} aria-hidden />Rename</button>
          <button type="button" className="btn btn-sm" onClick={() => setDialog('tags')}><Tag size={14} aria-hidden />Tags</button>
          <button type="button" className="btn btn-sm btn-danger-outline" onClick={() => setDialog('remove')}><Trash2 size={14} aria-hidden />Remove</button>
        </div>
      )}

      {!panel && shellWho && (
        <Suspense fallback={<div className="muted">Loading the terminal…</div>}>
          <LazyTerminal key={JSON.stringify(shellWho)} machine={machine} initialWho={shellWho} />
        </Suspense>
      )}

      {dialog === 'root' && (
        <ConfirmDialog title={`Open a root shell on ${machine.name}?`} okText="Open the root shell"
          text="The shell can change everything on this machine."
          onClose={() => setDialog(null)} onOk={() => openShell({ root: true })} />
      )}
      {dialog === 'rename' && (
        <PromptDialog title={`Rename ${machine.name}`} label="New name" initial={machine.name} okText="Rename"
          onClose={() => setDialog(null)}
          onOk={async (name) => {
            try { await api.rename(machine.key, name); await refreshMachines(); } catch (e) { toast((e as Error).message, 'error'); }
          }} />
      )}
      {dialog === 'tags' && (
        <PromptDialog title={`Tags of ${machine.name}`} label="Tags, with commas between them" allowEmpty
          initial={machine.tags.join(', ')} okText="Save the tags"
          onClose={() => setDialog(null)}
          onOk={async (v) => {
            const tags = v.split(',').map((t) => t.trim()).filter(Boolean);
            try { await api.setTags(machine.key, tags); await refreshMachines(); } catch (e) { toast((e as Error).message, 'error'); }
          }} />
      )}
      {dialog === 'remove' && <RemoveDialog machine={machine} onClose={() => setDialog(null)} />}
    </div>
  );
}
