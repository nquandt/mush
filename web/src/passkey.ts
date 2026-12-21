// The portal in mushd: this browser is the control device. See section 9.1 of the architecture.
//
// The browser keeps a session key (Ed25519, not extractable) in IndexedDB, for this tab. One
// passkey tap signs a grant for it. The session key then signs each order that mushd asks for.
// `root` needs a new tap: the passkey signs that order itself.

export interface Hello {
  version: string;
  mesh: { name: string; id: string };
  machine: string | null;
  rp: string;
  /** The IDs of the passkeys in the roster for this site. */
  passkeys: string[];
}

export interface Need {
  machine: string;
  order: string;
  bytes: string;
  challenge: string;
  root: boolean;
  what: string;
}

const TOKEN = 'mush.grant';
const KEY_ID = 'mush.session';

let hello: Hello | null = null;

/** Is this page served by mushd? `mush ui` has no `/api/b/hello`. */
export async function detect(): Promise<Hello | null> {
  try {
    const r = await fetch('/api/b/hello');
    if (!r.ok || !(r.headers.get('content-type') ?? '').includes('json')) return null;
    hello = (await r.json()) as Hello;
    return hello;
  } catch {
    return null;
  }
}

export function passkeyHello(): Hello | null {
  return hello;
}

export function passkeyMode(): boolean {
  return hello !== null;
}

export function grant(): string {
  return sessionStorage.getItem(TOKEN) ?? '';
}

export function signOut(): void {
  sessionStorage.removeItem(TOKEN);
}

export function supported(): boolean {
  return typeof PublicKeyCredential !== 'undefined' && window.isSecureContext;
}

// ---- base64url ----

export function b64(bytes: ArrayBuffer | Uint8Array): string {
  const u = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
  let s = '';
  for (const b of u) s += String.fromCharCode(b);
  return btoa(s).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

export function unb64(text: string): Uint8Array<ArrayBuffer> {
  const s = atob(text.replace(/-/g, '+').replace(/_/g, '/'));
  const u = new Uint8Array(new ArrayBuffer(s.length));
  for (let i = 0; i < s.length; i++) u[i] = s.charCodeAt(i);
  return u;
}

// ---- the session key, in IndexedDB ----

function db(): Promise<IDBDatabase> {
  return new Promise((ok, fail) => {
    const r = indexedDB.open('mush', 1);
    r.onupgradeneeded = () => r.result.createObjectStore('keys');
    r.onsuccess = () => ok(r.result);
    r.onerror = () => fail(r.error);
  });
}

async function store(name: string, value: CryptoKeyPair | null): Promise<void> {
  const d = await db();
  await new Promise<void>((ok, fail) => {
    const t = d.transaction('keys', 'readwrite');
    if (value) t.objectStore('keys').put(value, name);
    else t.objectStore('keys').delete(name);
    t.oncomplete = () => ok();
    t.onerror = () => fail(t.error);
  });
}

async function load(name: string): Promise<CryptoKeyPair | null> {
  const d = await db();
  return new Promise((ok, fail) => {
    const r = d.transaction('keys').objectStore('keys').get(name);
    r.onsuccess = () => ok((r.result as CryptoKeyPair | undefined) ?? null);
    r.onerror = () => fail(r.error);
  });
}

/** One key for each tab: the name is in sessionStorage. */
function keyName(): string {
  let n = sessionStorage.getItem(KEY_ID);
  if (!n) {
    n = b64(crypto.getRandomValues(new Uint8Array(12)));
    sessionStorage.setItem(KEY_ID, n);
  }
  return n;
}

// ---- WebAuthn ----

interface Signed {
  passkey: string;
  assertion: { auth_data: string; client_data: string; signature: string };
}

async function tap(challenge: string, verified: boolean): Promise<Signed> {
  const ids = hello?.passkeys ?? [];
  const c = (await navigator.credentials.get({
    publicKey: {
      challenge: unb64(challenge),
      rpId: location.hostname,
      allowCredentials: ids.map((id) => ({ type: 'public-key' as const, id: unb64(id) })),
      userVerification: verified ? 'required' : 'preferred',
      timeout: 120_000,
    },
  })) as PublicKeyCredential | null;
  if (!c) throw new Error('The passkey did not sign.');
  const r = c.response as AuthenticatorAssertionResponse;
  return {
    passkey: b64(c.rawId),
    assertion: {
      auth_data: b64(r.authenticatorData),
      client_data: b64(r.clientDataJSON),
      signature: b64(r.signature),
    },
  };
}

async function post<T>(path: string, body: unknown): Promise<T> {
  const r = await fetch(path, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  });
  const v = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(typeof v.error === 'string' ? v.error : `${r.status} ${r.statusText}`);
  return v as T;
}

export interface Request {
  request: string;
  code: string;
  command: string;
}

/** "Add this browser": makes a passkey, and gives the request for a control device. */
export async function addBrowser(name: string): Promise<Request> {
  const mesh = hello?.mesh.name ?? 'mesh';
  const c = (await navigator.credentials.create({
    publicKey: {
      rp: { id: location.hostname, name: `mush ${mesh}` },
      user: { id: crypto.getRandomValues(new Uint8Array(16)), name: `${name} (${mesh})`, displayName: name },
      challenge: crypto.getRandomValues(new Uint8Array(32)),
      pubKeyCredParams: [{ type: 'public-key', alg: -7 }],
      authenticatorSelection: { residentKey: 'preferred', userVerification: 'preferred' },
      attestation: 'none',
      timeout: 120_000,
    },
  })) as PublicKeyCredential | null;
  if (!c) throw new Error('The browser did not make a passkey.');
  const spki = (c.response as AuthenticatorAttestationResponse).getPublicKey();
  if (!spki) throw new Error('This browser does not give the public key. Use a newer browser.');
  return post<Request>('/api/b/request', { id: b64(c.rawId), public: b64(spki), name });
}

/** Signs in: a new session key, and one tap on the passkey for the grant. */
export async function signIn(): Promise<{ name: string | null; until: number }> {
  const pair = (await crypto.subtle.generateKey({ name: 'Ed25519' }, false, ['sign', 'verify'])) as CryptoKeyPair;
  const raw = await crypto.subtle.exportKey('raw', pair.publicKey);
  const start = await post<{ grant: string; challenge: string }>('/api/b/grant/start', { session: b64(raw) });
  const s = await tap(start.challenge, false);
  const done = await post<{ token: string; name: string | null; until: number }>('/api/b/grant/finish', {
    grant: start.grant, ...s,
  });
  await store(keyName(), pair);
  sessionStorage.setItem(TOKEN, done.token);
  return done;
}

/** Signs the orders that mushd asks for. Gives the value of `x-mush-orders`. */
export async function signOrders(need: Need[]): Promise<string> {
  const pair = await load(keyName());
  const out: unknown[] = [];
  for (const n of need) {
    if (n.root) {
      // A new tap, with the check of the person: a session key cannot do `root`.
      out.push({ order: n.order, ...(await tap(n.challenge, true)) });
    } else {
      if (!pair) throw new Error('The session key is missing: sign in again.');
      const sig = await crypto.subtle.sign({ name: 'Ed25519' }, pair.privateKey, unb64(n.bytes));
      out.push({ order: n.order, signature: b64(sig) });
    }
  }
  return b64(new TextEncoder().encode(JSON.stringify(out)));
}

export async function forget(): Promise<void> {
  signOut();
  await store(keyName(), null).catch(() => undefined);
}
