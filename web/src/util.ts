import { useCallback, useEffect, useMemo, useState, useSyncExternalStore } from 'react';
import type { Facts, Machine } from './types';

// ---------- routing (hash based: the server only has to serve "/") ----------

export interface Route {
  page: 'machines' | 'machine' | 'files' | 'transfer' | 'run' | 'trust' | 'releases' | 'docs';
  key?: string;
  params: URLSearchParams;
}

function parseRoute(): Route {
  const h = location.hash.replace(/^#\/?/, '');
  const [p, qs] = h.split('?');
  const parts = p.split('/').filter(Boolean).map(decodeURIComponent);
  const params = new URLSearchParams(qs ?? '');
  switch (parts[0]) {
    case 'machines':
      return parts[1] ? { page: 'machine', key: parts[1], params } : { page: 'machines', params };
    case 'docs':
      return { page: 'docs', key: parts[1], params };
    case 'files':
    case 'transfer':
    case 'run':
    case 'trust':
    case 'releases':
      return { page: parts[0], params };
    default:
      return { page: 'machines', params };
  }
}

function subscribeHash(fn: () => void) {
  window.addEventListener('hashchange', fn);
  return () => window.removeEventListener('hashchange', fn);
}

export function useRoute(): Route {
  const hash = useSyncExternalStore(subscribeHash, () => location.hash);
  // eslint-disable-next-line react-hooks/exhaustive-deps
  return useMemo(parseRoute, [hash]);
}

export function go(to: string): void {
  location.hash = to.startsWith('#') ? to : `#${to}`;
}

// ---------- media ----------

export function useMedia(query: string): boolean {
  const get = () => window.matchMedia(query).matches;
  const [m, setM] = useState(get);
  useEffect(() => {
    const mq = window.matchMedia(query);
    const fn = () => setM(mq.matches);
    mq.addEventListener('change', fn);
    fn();
    return () => mq.removeEventListener('change', fn);
  }, [query]);
  return m;
}

/** Phone layout: one view, one top bar. */
export const NARROW = '(max-width: 760px)';
export const useNarrow = () => useMedia(NARROW);

// ---------- theme ----------

export type ThemeChoice = 'light' | 'dark' | 'system';
const THEME_KEY = 'mush.theme';

function systemDark() {
  return window.matchMedia('(prefers-color-scheme: dark)').matches;
}

export function applyTheme(choice: ThemeChoice = loadTheme()): void {
  const dark = choice === 'dark' || (choice === 'system' && systemDark());
  document.documentElement.dataset.theme = dark ? 'dark' : 'light';
}

export function loadTheme(): ThemeChoice {
  const v = localStorage.getItem(THEME_KEY);
  return v === 'light' || v === 'dark' ? v : 'system';
}

export function useTheme(): [ThemeChoice, (c: ThemeChoice) => void] {
  const [choice, setChoice] = useState<ThemeChoice>(loadTheme);
  useEffect(() => {
    applyTheme(choice);
    if (choice !== 'system') return;
    const mq = window.matchMedia('(prefers-color-scheme: dark)');
    const fn = () => applyTheme('system');
    mq.addEventListener('change', fn);
    return () => mq.removeEventListener('change', fn);
  }, [choice]);
  const set = useCallback((c: ThemeChoice) => {
    if (c === 'system') localStorage.removeItem(THEME_KEY);
    else localStorage.setItem(THEME_KEY, c);
    setChoice(c);
  }, []);
  return [choice, set];
}

// ---------- formatting ----------

export function ago(ms: number | null | undefined, now = Date.now()): string {
  if (!ms) return 'never';
  const s = Math.max(0, Math.round((now - ms) / 1000));
  if (s < 45) return 'now';
  const m = Math.round(s / 60);
  if (m < 60) return `${m} min ago`;
  const h = Math.round(m / 60);
  if (h < 24) return `${h} ${h === 1 ? 'hour' : 'hours'} ago`;
  const d = Math.round(h / 24);
  return `${d} ${d === 1 ? 'day' : 'days'} ago`;
}

export function when(ms: number): string {
  const d = new Date(ms);
  const today = new Date();
  const time = d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });
  if (d.toDateString() === today.toDateString()) return `today ${time}`;
  return `${d.toLocaleDateString(undefined, { day: 'numeric', month: 'short' })} ${time}`;
}

export function until(ms: number, now = Date.now()): string {
  const s = Math.round((ms - now) / 1000);
  if (s <= 0) return 'ended';
  const m = Math.round(s / 60);
  if (m < 60) return `in ${m} min`;
  const h = Math.round(m / 60);
  if (h < 48) return `in ${h} ${h === 1 ? 'hour' : 'hours'}`;
  return `in ${Math.round(h / 24)} days`;
}

export function bytes(n: number): string {
  if (n < 1024) return `${n} B`;
  const u = ['KB', 'MB', 'GB', 'TB'];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < u.length - 1) { v /= 1024; i++; }
  return `${v < 10 ? v.toFixed(1) : Math.round(v)} ${u[i]}`;
}

/** True if the machine can do `cap`. A machine before 0.1.3 sends no list: then the answer is true. */
export function can(m: Machine, cap: string): boolean {
  return m.caps.length === 0 || m.caps.includes(cap);
}

/** "6 cores, 32 GB" for the machine list. */
export function hardware(f: Facts | null): string | null {
  if (!f) return null;
  return `${f.cores || f.threads} ${f.cores === 1 ? 'core' : 'cores'}, ${bytes(f.memory)}`;
}

/** How long since the boot, from seconds since 1970. */
export function upFor(boot: number, now = Date.now()): string {
  if (!boot) return 'Unknown';
  const m = Math.max(0, Math.round((now / 1000 - boot) / 60));
  if (m < 120) return `${m} min`;
  const h = Math.round(m / 60);
  if (h < 48) return `${h} hours`;
  return `${Math.round(h / 24)} days`;
}

export function shortKey(k: string): string {
  return k.length > 16 ? `${k.slice(0, 8)}…${k.slice(-4)}` : k;
}

/** "linux x86_64" -> "Linux x86_64", null -> "Unknown". */
export function osLabel(os: string | null): string {
  if (!os) return 'Unknown system';
  const [name, ...rest] = os.split(' ');
  const pretty: Record<string, string> = { linux: 'Linux', macos: 'macOS', windows: 'Windows' };
  return [pretty[name.toLowerCase()] ?? name, ...rest].join(' ');
}

export function osFamily(os: string | null): 'linux' | 'macos' | 'windows' | 'other' {
  const s = (os ?? '').toLowerCase();
  if (s.startsWith('windows')) return 'windows';
  if (s.startsWith('mac') || s.startsWith('darwin')) return 'macos';
  if (s.startsWith('linux')) return 'linux';
  return 'other';
}

export type PathLabel = 'local' | 'direct' | 'relay' | 'none' | 'checking';

/**
 * The contract gives `path: "direct" | "relay" | null` and `reachable`.
 * A reachable machine with no path is this machine itself ("local").
 */
export function pathOf(m: Machine): PathLabel {
  if (!m.checked) return 'checking';
  if (!m.reachable) return 'none';
  if (m.path === 'direct') return 'direct';
  if (m.path === 'relay') return 'relay';
  return 'local';
}

// ---------- file paths (machines may use / or \) ----------

export function sep(path: string): string {
  return path.includes('\\') && !path.includes('/') ? '\\' : '/';
}

export function join(dir: string, name: string): string {
  const s = sep(dir);
  return dir.endsWith(s) ? dir + name : dir + s + name;
}

export function parent(path: string): string {
  const s = sep(path);
  const trimmed = path.length > 1 && path.endsWith(s) ? path.slice(0, -1) : path;
  const i = trimmed.lastIndexOf(s);
  if (i < 0) return trimmed;
  if (i === 0) return s;
  const p = trimmed.slice(0, i);
  return /^[A-Za-z]:$/.test(p) ? p + s : p;
}

export function crumbs(path: string): { name: string; path: string }[] {
  const s = sep(path);
  const parts = path.split(s).filter(Boolean);
  const out: { name: string; path: string }[] = [];
  let acc = path.startsWith(s) ? s : '';
  if (acc) out.push({ name: s, path: s });
  for (const p of parts) {
    acc = acc === '' ? p + (/^[A-Za-z]:$/.test(p) ? s : '') : join(acc, p);
    out.push({ name: p, path: acc });
  }
  return out;
}

export async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    return false;
  }
}

export function plural(n: number, one: string, many = `${one}s`): string {
  return `${n} ${n === 1 ? one : many}`;
}
