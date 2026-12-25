import { Suspense, lazy, useEffect, useState } from 'react';
import {
  ArrowLeftRight, BookOpen, FolderOpen, KeyRound, Menu, Monitor, Moon, Package, Server, Sun, Terminal as TermIcon, X,
} from 'lucide-react';
import { useStore } from './store';
import { go, useNarrow, useRoute, useTheme, type Route, type ThemeChoice } from './util';
import { MachinesPage } from './pages/Machines';
import { MachinePage } from './pages/MachinePage';
import { RunPage } from './pages/Run';
import { FilesPage } from './pages/Files';
import { TransferPage } from './pages/Transfer';
import { TrustPage } from './pages/Trust';
import { ReleasesPage } from './pages/Releases';
import { SignIn } from './components/SignIn';
import { forget, grant, passkeyHello } from './passkey';

// The documents load only when a person opens them.
const DocsPage = lazy(() => import('./pages/Docs'));

const NAV = [
  { id: 'machines', label: 'Machines', icon: Server, href: '#/machines' },
  { id: 'files', label: 'Files', icon: FolderOpen, href: '#/files' },
  { id: 'transfer', label: 'Transfer', icon: ArrowLeftRight, href: '#/transfer' },
  { id: 'run', label: 'Run', icon: TermIcon, href: '#/run' },
  { id: 'trust', label: 'Trust', icon: KeyRound, href: '#/trust' },
  { id: 'releases', label: 'Releases', icon: Package, href: '#/releases' },
  { id: 'docs', label: 'Documents', icon: BookOpen, href: '#/docs' },
] as const;

const TITLES: Record<Route['page'], string> = {
  machines: 'Machines', machine: 'Machine', files: 'Files', transfer: 'Transfer', run: 'Run', trust: 'Trust', releases: 'Releases', docs: 'Documents',
};

function activeNav(r: Route) {
  return r.page === 'machine' ? 'machines' : r.page;
}

function ThemeSwitch({ choice, set }: { choice: ThemeChoice; set: (c: ThemeChoice) => void }) {
  const opts: { v: ThemeChoice; label: string; Icon: typeof Sun }[] = [
    { v: 'light', label: 'Light', Icon: Sun },
    { v: 'dark', label: 'Dark', Icon: Moon },
    { v: 'system', label: 'System', Icon: Monitor },
  ];
  return (
    <div className="seg" role="group" aria-label="Appearance">
      {opts.map(({ v, label, Icon }) => (
        <button key={v} type="button" aria-pressed={choice === v} onClick={() => set(v)}>
          <Icon size={14} aria-hidden />{label}
        </button>
      ))}
    </div>
  );
}

function Nav({ route, onPick }: { route: Route; onPick?: () => void }) {
  const cur = activeNav(route);
  return (
    <nav aria-label="Main" className="nav">
      {NAV.map(({ id, label, icon: Icon, href }) => (
        <a key={id} href={href} aria-current={cur === id ? 'page' : undefined} onClick={onPick}>
          <Icon size={18} aria-hidden className="nav-icon" />
          {label}
        </a>
      ))}
    </nav>
  );
}

function Identity() {
  const { state } = useStore();
  if (!state) return null;
  if (state.me.passkey) {
    const until = state.until ? new Date(state.until).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }) : null;
    return (
      <div className="identity">
        This browser: <strong>{state.me.name}</strong><br />
        Rights: {state.me.caps.map((c) => (c === 'root' ? 'root (with a new tap)' : c)).join(', ') || 'none'}<br />
        {until && <>Session until {until}<br /></>}
        {state.served_by && <>Served by {state.served_by}<br /></>}
        <button type="button" className="btn btn-sm btn-ghost"
          onClick={() => { forget().finally(() => location.reload()); }}>Sign out</button>
      </div>
    );
  }
  return (
    <div className="identity">
      This device: <strong>{state.me.name}</strong><br />
      Rights: {state.me.caps.join(', ') || 'none'}
    </div>
  );
}

function Page({ route }: { route: Route }) {
  switch (route.page) {
    case 'machine': return <MachinePage machineKey={route.key!} />;
    case 'files': return <FilesPage route={route} />;
    case 'transfer': return <TransferPage route={route} />;
    case 'run': return <RunPage route={route} />;
    case 'trust': return <TrustPage />;
    case 'releases': return <ReleasesPage />;
    case 'docs': return <DocsPage route={route} />;
    default: return <MachinesPage />;
  }
}

function Unauthorized() {
  return (
    <div className="gate">
      <div className="gate-box" role="alert">
        <KeyRound size={28} aria-hidden className="gate-icon" />
        <h1>This page has no valid key</h1>
        <p>Open the portal again with <code>mush ui</code>.</p>
        <p className="muted-p">Each start of <code>mush ui</code> makes a new key, and the link it opens carries it.</p>
      </div>
    </div>
  );
}

function Toasts() {
  const { toasts } = useStore();
  return (
    <div className="toasts" aria-live="polite">
      {toasts.map((t) => (
        <div key={t.id} className={`toast toast-${t.kind}`} role={t.kind === 'error' ? 'alert' : 'status'}>{t.text}</div>
      ))}
    </div>
  );
}

export default function App() {
  const route = useRoute();
  const narrow = useNarrow();
  const { state, unauthorized } = useStore();
  const [theme, setTheme] = useTheme();
  const [menu, setMenu] = useState(false);

  useEffect(() => { setMenu(false); }, [route]);
  useEffect(() => {
    document.title = `${TITLES[route.page]} · mush`;
  }, [route.page]);

  const hello = passkeyHello();
  // The documents are public, and they help a person who cannot sign in.
  if (route.page === 'docs' && (unauthorized || (hello && !grant()))) {
    return (
      <main className="main">
        <a className="back" href="#/machines">Back to the sign-in</a>
        <Suspense fallback={null}><DocsPage route={route} /></Suspense>
      </main>
    );
  }
  if (hello && (unauthorized || !grant())) return <SignIn hello={hello} />;
  if (unauthorized) return <Unauthorized />;

  const version = state ? `mush ${state.version}` : 'mush';

  if (narrow) {
    return (
      <div className="phone">
        <header className="topbar">
          <button type="button" className="btn btn-icon btn-ghost" aria-label={menu ? 'Close the menu' : 'Open the menu'}
            aria-expanded={menu} onClick={() => setMenu(!menu)}>
            {menu ? <X size={20} aria-hidden /> : <Menu size={20} aria-hidden />}
          </button>
          <span className="topbar-title">{menu ? 'mush' : TITLES[route.page]}</span>
          <span className="version">{version}</span>
        </header>
        <main className="phone-main">
          {menu ? (
            <div className="phone-menu">
              {state && <div className="muted-p">Mesh: {state.mesh.name}</div>}
              <Nav route={route} onPick={() => setMenu(false)} />
              <ThemeSwitch choice={theme} set={setTheme} />
              <Identity />
            </div>
          ) : (
            <Suspense fallback={null}><Page route={route} /></Suspense>
          )}
        </main>
        <Toasts />
      </div>
    );
  }

  return (
    <div className="shell">
      <aside className="side">
        <div className="brand">
          <a href="#/machines" className="brand-name" onClick={() => go('/machines')}>mush</a>
          {state && <div className="muted-small">Mesh: {state.mesh.name}</div>}
        </div>
        <Nav route={route} />
        <div className="side-foot">
          <ThemeSwitch choice={theme} set={setTheme} />
          <Identity />
        </div>
      </aside>
      <main className="main">
        <div className="main-top"><span className="version">{version}</span></div>
        <Suspense fallback={null}>
          <Page route={route} />
        </Suspense>
      </main>
      <Toasts />
    </div>
  );
}

