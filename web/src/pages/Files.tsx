import { useEffect, useState } from 'react';
import { ArrowLeftRight } from 'lucide-react';
import { useStore } from '../store';
import { go, useNarrow, type Route } from '../util';
import { Explorer, usable, usePane, type Side } from '../components/Explorer';

/** One file explorer for one machine. Copies between machines are on the Transfer page. */
export function FilesPage({ route }: { route: Route }) {
  const { machines } = useStore();
  const narrow = useNarrow();
  const [side, setSide] = useState<Side | null>(null);
  const sorted = [...(machines ?? [])].sort((x, y) => x.name.localeCompare(y.name));

  // Start with the machine in the link, else the first one that answers.
  const pa = route.params.get('a');
  useEffect(() => {
    if (!machines) return;
    const first = machines.filter(usable).sort((x, y) => x.name.localeCompare(y.name))[0];
    setSide((cur) => cur ?? (pa ? { key: pa, path: '~', who: {} } : first ? { key: first.key, path: '~', who: {} } : null));
  }, [machines, pa]);
  // A new link (for example from a machine's panel) changes the machine.
  useEffect(() => {
    if (pa) setSide((cur) => (cur?.key === pa ? cur : { key: pa, path: '~', who: {} }));
  }, [pa]);

  const pane = usePane(side);
  const toTransfer = () => {
    const q = new URLSearchParams();
    if (side) {
      q.set('a', side.key);
      q.set('pa', pane.data.listing?.path ?? side.path);
    }
    go(`/transfer?${q}`);
  };

  return (
    <div className="page">
      <header className="page-head">
        <div>
          {!narrow && <h1>Files</h1>}
          <div className="muted">Look at the files of a machine. Drop files from this computer to upload them.</div>
        </div>
        <div className="row-gap">
          <button type="button" className="btn" onClick={toTransfer}>
            <ArrowLeftRight size={16} aria-hidden />Transfer to another machine
          </button>
        </div>
      </header>
      <Explorer label="Files" side={side} setSide={setSide} pane={pane} machines={sorted} tall />
    </div>
  );
}
