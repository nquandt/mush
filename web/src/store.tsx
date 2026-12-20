import {
  createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, type ReactNode,
} from 'react';
import { api, onUnauthorized } from './api';
import type { Cap, Machine, State } from './types';

interface Toast { id: number; text: string; kind: 'ok' | 'error' }

interface Store {
  state: State | null;
  machines: Machine[] | null;
  machinesError: string | null;
  loadingMachines: boolean;
  refreshMachines: () => Promise<void>;
  unauthorized: boolean;
  can: (cap: Cap) => boolean;
  toast: (text: string, kind?: 'ok' | 'error') => void;
  toasts: Toast[];
  /** Machines picked on the list, carried to Run and Files. */
  selected: Set<string>;
  setSelected: (s: Set<string>) => void;
}

const Ctx = createContext<Store | null>(null);

/** The server dials every machine for /api/machines; ask every 15 s, not more. */
const POLL_MS = 15_000;

export function StoreProvider({ children }: { children: ReactNode }) {
  const [state, setState] = useState<State | null>(null);
  const [machines, setMachines] = useState<Machine[] | null>(null);
  const [machinesError, setMachinesError] = useState<string | null>(null);
  const [loadingMachines, setLoading] = useState(false);
  const [unauthorized, setUnauthorized] = useState(false);
  const [toasts, setToasts] = useState<Toast[]>([]);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const inFlight = useRef<Promise<void> | null>(null);
  const lastLoad = useRef(0);
  const loaded = useRef(false);

  useEffect(() => onUnauthorized(() => setUnauthorized(true)), []);

  const toast = useCallback((text: string, kind: 'ok' | 'error' = 'ok') => {
    const id = Date.now() + Math.random();
    setToasts((t) => [...t, { id, text, kind }]);
    setTimeout(() => setToasts((t) => t.filter((x) => x.id !== id)), kind === 'error' ? 8000 : 4000);
  }, []);

  const refreshMachines = useCallback(() => {
    if (inFlight.current) return inFlight.current;
    setLoading(true);
    // The first time: show the list from the roster at once, then the result of the dials.
    const first = !loaded.current;
    if (first) {
      api.machines(true)
        .then((m) => { if (!loaded.current) setMachines(m); })
        .catch(() => { /* the full answer gives the error */ });
    }
    const p = api.machines()
      .then((m) => { loaded.current = true; return m; })
      .then((m) => { setMachines(m); setMachinesError(null); })
      .catch((e: Error) => setMachinesError(e.message))
      .finally(() => { setLoading(false); inFlight.current = null; lastLoad.current = Date.now(); });
    inFlight.current = p;
    return p;
  }, []);

  useEffect(() => {
    api.state().then(setState).catch(() => { /* 401 handled globally */ });
    refreshMachines();
    // Poll no more than every 15 s, counted from the end of the last answer.
    const t = setInterval(() => {
      if (document.hidden || inFlight.current) return;
      if (Date.now() - lastLoad.current >= POLL_MS) refreshMachines();
    }, 1000);
    return () => clearInterval(t);
  }, [refreshMachines]);

  const can = useCallback((cap: Cap) => !!state?.me.caps.includes(cap), [state]);

  const value = useMemo<Store>(() => ({
    state, machines, machinesError, loadingMachines, refreshMachines, unauthorized, can,
    toast, toasts, selected, setSelected,
  }), [state, machines, machinesError, loadingMachines, refreshMachines, unauthorized, can,
    toast, toasts, selected]);

  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function useStore(): Store {
  const s = useContext(Ctx);
  if (!s) throw new Error('no store');
  return s;
}
