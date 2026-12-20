import { ArrowLeft } from 'lucide-react';
import { useStore } from '../store';
import { useNarrow, useRoute } from '../util';
import { MachineDetail } from '../components/MachineDetail';
import { Spinner } from '../components/ui';

/** Full page view of one machine, with its shell. */
export function MachinePage({ machineKey }: { machineKey: string }) {
  const { machines, machinesError } = useStore();
  const route = useRoute();
  const narrow = useNarrow();
  const m = machines?.find((x) => x.key === machineKey);
  const shell = route.params.get('shell');
  const initialShell = shell === 'root' ? { root: true } : shell === 'default' ? {} : null;

  return (
    <div className="page">
      <a className="back" href="#/machines"><ArrowLeft size={16} aria-hidden />Machines</a>
      {!m ? (
        machines === null && !machinesError
          ? <div className="card pad muted"><Spinner /> Asking each machine…</div>
          : <div className="card pad">This machine is not in the mesh.</div>
      ) : (
        <div className={`card pad${narrow ? '' : ' machine-page'}`}>
          <MachineDetail key={`${m.key}:${shell ?? ''}`} machine={m} initialShell={initialShell} />
        </div>
      )}
    </div>
  );
}
