// Client for the local portal API (docs/portal-api.md). Same origin, relative URLs.
import type {
  Entry, ExecResult, Invite, Listing, Machine, Releases, State, Trust, Who,
} from './types';
import { grant, passkeyMode, signOrders, signOut, type Need } from './passkey';

const TOKEN_KEY = 'mush.token';

/** Reads `#token=...` once, keeps it in sessionStorage and removes the fragment. */
export function takeToken(): void {
  const m = /(?:^#|&)token=([^&]+)/.exec(location.hash);
  if (m) {
    sessionStorage.setItem(TOKEN_KEY, decodeURIComponent(m[1]));
    history.replaceState(null, '', location.pathname + location.search + '#/');
  }
}

export function token(): string {
  return sessionStorage.getItem(TOKEN_KEY) ?? '';
}

export class ApiError extends Error {
  status: number;
  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}

type AuthListener = () => void;
const authListeners = new Set<AuthListener>();
export function onUnauthorized(fn: AuthListener): () => void {
  authListeners.add(fn);
  return () => authListeners.delete(fn);
}

async function send(path: string, init: RequestInit, orders?: string): Promise<Response> {
  const headers = new Headers(init.headers);
  const t = token();
  if (t) headers.set('Authorization', `Bearer ${t}`);
  if (passkeyMode() && grant()) headers.set('x-mush-grant', grant());
  if (orders) headers.set('x-mush-orders', orders);
  try {
    return await fetch(path, { ...init, headers });
  } catch {
    throw new ApiError(0, passkeyMode()
      ? 'The machine that serves this page does not answer.'
      : 'The portal does not answer. Is `mush ui` still running?');
  }
}

async function raw(path: string, init: RequestInit = {}): Promise<Response> {
  let res = await send(path, init);
  if (res.status === 428) {
    // mushd asks for signed orders: the session key signs them, or the passkey for `root`.
    const body = (await res.json()) as { need: Need[] };
    let orders: string;
    try {
      orders = await signOrders(body.need);
    } catch (e) {
      throw new ApiError(428, e instanceof Error ? e.message : 'The browser did not sign.');
    }
    res = await send(path, init, orders);
  }
  if (res.status === 401) {
    if (passkeyMode()) signOut();
    authListeners.forEach((fn) => fn());
    // Behind Cloudflare Access there is no token: the login is old. A new load signs in again.
    throw new ApiError(401, token() ? 'Open the portal again with `mush ui`.' : 'Your login is old. Load the page again to sign in.');
  }
  if (!res.ok) {
    let msg = `${res.status} ${res.statusText}`;
    try {
      const body = await res.json();
      if (body && typeof body.error === 'string') msg = body.error;
    } catch { /* not JSON */ }
    throw new ApiError(res.status, msg);
  }
  return res;
}

async function getJson<T>(path: string): Promise<T> {
  return (await raw(path)).json() as Promise<T>;
}

async function postJson<T>(path: string, body: unknown): Promise<T> {
  const res = await raw(path, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  });
  const text = await res.text();
  return (text ? JSON.parse(text) : {}) as T;
}

/** The default account is sent as no `who` at all. */
export function whoIsDefault(who: Who): boolean {
  return !who.root && !who.user;
}

export function whoJson(who: Who): Who {
  if (who.root) return { root: true };
  if (who.user) return { user: who.user };
  return { root: false, user: null };
}

function fileQuery(key: string, path: string, who: Who): string {
  const q = new URLSearchParams({ key, path });
  if (!whoIsDefault(who)) q.set('who', JSON.stringify(whoJson(who)));
  return q.toString();
}

export const api = {
  state: () => getJson<State>('/api/state'),
  machines: (quick = false) => getJson<Machine[]>(quick ? '/api/machines?quick=true' : '/api/machines'),
  confirm: (keys: string[]) => postJson<{ confirmed: number }>('/api/machines/confirm', { keys }),
  rename: (key: string, name: string) => postJson('/api/machines/rename', { key, name }),
  setTags: (key: string, tags: string[]) => postJson('/api/machines/tags', { key, tags }),
  remove: (key: string) => postJson('/api/machines/remove', { key }),
  invite: (uses: number, hours: number, tags: string[]) =>
    postJson<Invite>('/api/invite', { uses, hours, tags }),
  closeInvites: () => postJson('/api/invites/close', {}),
  trust: () => getJson<Trust>('/api/trust'),
  exec: (keys: string[], command: string, who: Who, timeout: number) =>
    postJson<ExecResult[]>('/api/exec', { keys, command, who: whoJson(who), timeout }),

  list: (key: string, path: string, who: Who) =>
    getJson<Listing>(`/api/files/list?${fileQuery(key, path, who)}`),
  read: async (key: string, path: string, who: Who): Promise<Blob> =>
    (await raw(`/api/files/read?${fileQuery(key, path, who)}`)).blob(),
  write: async (key: string, path: string, who: Who, body: Blob): Promise<void> => {
    await raw(`/api/files/write?${fileQuery(key, path, who)}`, { method: 'PUT', body });
  },
  mkdir: (key: string, path: string, who: Who) =>
    postJson('/api/files/mkdir', { key, path, who: whoJson(who) }),
  removeFile: (key: string, path: string, all: boolean, who: Who) =>
    postJson('/api/files/remove', { key, path, all, who: whoJson(who) }),
  renameFile: (key: string, from: string, to: string, who: Who) =>
    postJson('/api/files/rename', { key, from, to, who: whoJson(who) }),
  copy: (from: { key: string; path: string }, to: { key: string; path: string }, who: Who, toWho: Who = who) =>
    postJson('/api/files/copy', { from, to, who: whoJson(who), to_who: whoJson(toWho) }),

  releases: () => getJson<Releases>('/api/releases'),
  approve: (version: string | null) => postJson('/api/releases/approve', { version }),
};

/**
 * Opens the WebSocket of a terminal. With a passkey, the page signs the order first, and sends
 * the grant and the order as the first message, because a WebSocket sends no headers.
 */
export async function openTerm(key: string, cols: number, rows: number, who: Who): Promise<WebSocket> {
  const url = termUrl(key, cols, rows, who);
  if (!passkeyMode()) return new WebSocket(url);
  const q = url.slice(url.indexOf('?'));
  const { need } = await getJson<{ need: Need[] }>(`/api/term/need${q}`);
  const orders = await signOrders(need);
  const ws = new WebSocket(url);
  ws.addEventListener('open', () => ws.send(JSON.stringify({ grant: grant(), orders })), { once: true });
  return ws;
}

/** WebSocket URL for /api/term. The token goes in the query because a WebSocket sends no headers. */
export function termUrl(key: string, cols: number, rows: number, who: Who): string {
  const q = new URLSearchParams({ key, cols: String(cols), rows: String(rows) });
  if (who.root) q.set('root', 'true');
  if (!who.root && who.user) q.set('user', who.user);
  if (token()) q.set('token', token());
  const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
  return `${proto}//${location.host}/api/term?${q.toString()}`;
}

export type { Entry };
