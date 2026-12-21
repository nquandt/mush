// Dev-only mock of the portal API (docs/portal-api.md). Used with `npm run dev` and `?mock` in the URL.
// `?mock=401` shows the "no valid key" screen. Not part of the production build.
import type { Controller, Entry, ExecResult, Facts, InviteInfo, Machine, State, Who } from './types';

const now = Date.now();
const MIN = 60_000;
const HOUR = 60 * MIN;
const DAY = 24 * HOUR;

function hex(seed: number): string {
  let s = seed * 2654435761 >>> 0;
  let out = '';
  for (let i = 0; i < 64; i++) {
    s = (s * 1103515245 + 12345) >>> 0;
    out += ((s >>> 16) & 15).toString(16);
  }
  return out;
}

const state: State = {
  version: '0.1.0',
  mesh: { name: 'home', id: hex(1) },
  me: { key: hex(2), name: 'laptop', caps: ['view', 'user', 'root', 'manage'] },
};

function machine(i: number, m: Partial<Machine> & { name: string }): Machine {
  const key = hex(100 + i);
  return {
    key, short: key.slice(0, 10), tags: [], state: 'ok', code: 'otter-lamp-42', reachable: true,
    path: 'direct', heard: now - 20_000, os: 'linux x86_64', version: '0.1.0', checked: true, facts: null, caps: ['facts', 'worker', 'helper', 'portal', 'names'], ...m,
  };
}

const GB = 1024 ** 3;
function facts(system: string, cpu: string, cores: number, memGb: number, usedGb: number, diskGb: number, freeGb: number, mount = '/'): Facts {
  return {
    at: now - 6 * 60_000, host: 'host', system, kernel: '6.8.0', arch: cpu.includes('Apple') || cpu.includes('Cortex') ? 'aarch64' : 'x86_64',
    cpu, cores, threads: cores * 2, memory: memGb * GB, memory_used: usedGb * GB, swap: 2 * GB, swap_used: 0,
    disks: [{ mount, fs: mount === '/' ? 'ext4' : 'NTFS', total: diskGb * GB, free: freeGb * GB, removable: false }],
    boot: Math.round(now / 1000) - 9 * 86_400, load: mount === '/' ? [0.42, 0.35, 0.3] : [0, 0, 0], more: {},
  };
}

let machines: Machine[] = [
  machine(1, { name: 'nas', tags: ['storage', 'linux'], os: 'linux x86_64', facts: facts('Debian GNU/Linux 12', 'Intel Core i3-10100', 4, 16, 5, 7400, 820) }),
  machine(2, { name: 'pi-kitchen', tags: ['pi', 'linux'], os: 'linux aarch64', path: 'relay', facts: facts('Raspberry Pi OS 12', 'Cortex-A76', 4, 8, 2, 58, 31) }),
  machine(3, { name: 'build-01', tags: ['linux', 'ci'], os: 'linux x86_64', version: '0.1.1', facts: facts('Ubuntu 24.04.1 LTS', 'AMD Ryzen 9 7950X 16-Core Processor', 16, 64, 41, 1900, 600) }),
  machine(4, { name: 'win-desk', tags: ['desk'], os: 'windows x86_64', facts: facts('Windows 11 Pro', 'AMD Ryzen 5 3600 6-Core Processor', 6, 32, 21, 930, 9, 'C:\\') }),
  machine(5, { name: 'win-media', tags: ['media'], os: 'windows x86_64', path: 'relay', state: 'hold' }),
  machine(6, { name: 'mini-1', tags: ['mac'], os: 'macos aarch64', version: '0.1.1', caps: ['facts', 'worker', 'portal', 'names'] }),
  machine(7, { name: 'pi-attic', tags: [], os: 'linux aarch64', state: 'new', code: 'charge-three-29' }),
  machine(8, { name: 'linux-lab', tags: ['linux'], os: 'linux x86_64', reachable: false, path: null, heard: now - 3 * DAY, version: null }),
];

const controllers: Controller[] = [
  { key: state.me.key ?? hex(2), name: 'laptop', caps: ['view', 'user', 'root', 'manage'], removed: false, me: true },
  { key: hex(3), name: 'win-desk', caps: ['view', 'user', 'root'], removed: false, me: false },
  { key: hex(4), name: 'phone', caps: ['view', 'user'], removed: false, me: false },
  { key: hex(5), name: 'old-tablet', caps: ['view'], removed: true, me: false },
];

let invites: InviteInfo[] = [
  { key: hex(20), uses: 1, used: 1, expires: now - 2 * DAY, tags: [], closed: false },
  { key: hex(21), uses: 3, used: 1, expires: now + 5 * HOUR, tags: ['lab'], closed: false },
];

let approved: string | null = '0.1.0';

// ---------- files ----------

type Node = { kind: Entry['kind']; size: number; changed: number; children?: Map<string, Node>; text?: string };

function dir(entries: Record<string, Node>): Node {
  return { kind: 'folder', size: 0, changed: now - 3 * DAY, children: new Map(Object.entries(entries)) };
}
function file(size: number, ago = DAY, text?: string): Node {
  return { kind: 'file', size, changed: now - ago, text };
}

function homeTree(name: string): Node {
  return dir({
    Documents: dir({ 'notes.txt': file(4_096, 2 * HOUR, `notes on ${name}\n`), 'plan.md': file(2_210, 3 * DAY) }),
    Downloads: dir({ 'image.iso': file(1_900_000_000, 5 * DAY) }),
    projects: dir({ mush: dir({ 'Cargo.toml': file(812, HOUR) }) }),
    'backup-2026-12-18.tar.gz': file(1_850_000_000, DAY),
    '.profile': file(807, 30 * DAY),
    latest: { kind: 'link', size: 0, changed: now - DAY },
  });
}

interface Fs { root: Node; home: string; rootHome: string; win: boolean }
const fss = new Map<string, Fs>();

function fsOf(key: string): Fs {
  let f = fss.get(key);
  if (f) return f;
  const m = machines.find((x) => x.key === key)!;
  const win = (m.os ?? '').startsWith('windows');
  const mac = (m.os ?? '').startsWith('macos');
  const user = 'user';
  const root = win
    ? dir({ 'C:': dir({ Users: dir({ [user]: homeTree(m.name), Public: dir({}) }), Windows: dir({ System32: dir({}) }) }) })
    : dir({
      [mac ? 'Users' : 'home']: dir({ [user]: homeTree(m.name) }),
      root: dir({ '.bashrc': file(3_100, 90 * DAY) }),
      etc: dir({ hostname: file(m.name.length + 1, 40 * DAY, `${m.name}\n`), hosts: file(220, 40 * DAY) }),
      srv: dir({ backup: dir({ 'db-2026-12-18.bak': file(1_900_000_000, DAY), 'db-2026-12-11.bak': file(1_800_000_000, 8 * DAY) }) }),
    });
  f = {
    root,
    home: win ? `C:\\Users\\${user}` : `/${mac ? 'Users' : 'home'}/${user}`,
    rootHome: win ? 'C:\\Windows\\System32' : mac ? '/var/root' : '/root',
    win,
  };
  fss.set(key, f);
  return f;
}

function norm(f: Fs, path: string, who: Who): string {
  let p = path.trim();
  const home = who.root ? f.rootHome : f.home;
  if (p === '~' || p === '') p = home;
  else if (p.startsWith('~/') || p.startsWith('~\\')) p = home + (f.win ? '\\' : '/') + p.slice(2);
  return p;
}

function parts(f: Fs, p: string): string[] {
  return p.split(f.win ? /[\\/]/ : /\//).filter(Boolean);
}

function show(f: Fs, ps: string[]): string {
  if (f.win) return ps.length === 1 ? `${ps[0]}\\` : ps.join('\\');
  return '/' + ps.join('/');
}

function find(f: Fs, ps: string[]): Node | null {
  let n: Node | undefined = f.root;
  for (const p of ps) {
    n = n?.children?.get(p);
    if (!n) return null;
  }
  return n ?? null;
}

class Fail extends Error { status: number; constructor(s: number, m: string) { super(m); this.status = s; } }

function need(m: Machine | undefined): Machine {
  if (!m) throw new Fail(404, 'No machine has this key.');
  if (!m.reachable) throw new Fail(502, `${m.name} does not answer.`);
  if (m.state !== 'ok') throw new Fail(409, `${m.name} is not confirmed.`);
  return m;
}

// ---------- exec ----------

function execOne(m: Machine, command: string, who: Who): ExecResult {
  const ms = 300 + Math.round(Math.random() * 900);
  const res = (code: number | null, stdout = '', stderr = '', error: string | null = null): ExecResult =>
    ({ key: m.key, code, stdout, stderr, error, ms });
  if (!m.reachable) return res(null, '', '', 'not reachable');
  if (m.state === 'hold') return res(null, '', '', 'the machine is on hold');
  if (m.state === 'new') return res(null, '', '', 'the machine is not confirmed');
  const win = (m.os ?? '').startsWith('windows');
  const mac = (m.os ?? '').startsWith('macos');
  const c = command.trim();
  if (who.root && m.name === 'win-desk') return res(null, '', '', 'no rights for root on this machine');
  if (/^uname\b/.test(c)) {
    if (win) return res(1, '', `'uname' is not recognized as an internal or external command,\r\noperable program or batch file.\r\n`);
    return res(0, mac ? 'Darwin\n' : 'Linux\n');
  }
  if (/is-active/.test(c)) {
    if (win || mac) return res(127, '', 'systemctl: command not found\n');
    return m.name === 'pi-kitchen' ? res(3, 'inactive\n') : res(0, 'active\n');
  }
  if (/^whoami/.test(c)) return res(0, who.root ? (win ? 'nt authority\\system\n' : 'root\n') : `${who.user ?? 'user'}\n`);
  if (/^hostname/.test(c)) return res(0, `${m.name}\n`);
  if (/^ver\b/.test(c)) return win ? res(0, '\r\nMicrosoft Windows [Version 10.0.26100]\r\n') : res(127, '', 'sh: ver: not found\n');
  return res(0, `mush ${m.version ?? '0.1.0'}\n`);
}

// ---------- HTTP ----------

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function handle(url: URL, init: RequestInit): Promise<Response> {
  const method = (init.method ?? 'GET').toUpperCase();
  const body = typeof init.body === 'string' ? JSON.parse(init.body || '{}') : null;
  const q = url.searchParams;
  const p = url.pathname;
  const qWho: Who = q.get('who') ? JSON.parse(q.get('who')!) : {};
  await sleep(p === '/api/machines' ? 700 : 120);

  switch (`${method} ${p}`) {
    case 'GET /api/state': return json(state);
    case 'GET /api/machines':
      machines = machines.map((m) => (m.reachable ? { ...m, heard: Date.now() - Math.round(Math.random() * 30_000) } : m));
      return json(machines);
    case 'POST /api/machines/confirm': {
      let n = 0;
      machines = machines.map((m) => (body.keys.includes(m.key) && m.state === 'new' ? (n++, { ...m, state: 'ok' as const }) : m));
      return json({ confirmed: n });
    }
    case 'POST /api/machines/rename':
      machines = machines.map((m) => (m.key === body.key ? { ...m, name: body.name } : m));
      return json({});
    case 'POST /api/machines/tags':
      machines = machines.map((m) => (m.key === body.key ? { ...m, tags: body.tags } : m));
      return json({});
    case 'POST /api/machines/remove':
      machines = machines.filter((m) => m.key !== body.key);
      return json({});
    case 'POST /api/invite': {
      const inv = 'mush1-' + hex(Date.now() % 997).slice(0, 40);
      invites = [...invites, { key: hex(Date.now() % 991), uses: body.uses, used: 0, expires: Date.now() + body.hours * HOUR, tags: body.tags, closed: false }];
      return json({
        invite: inv,
        linux: `curl -fsSL https://get.mush.example/install.sh | sh -s -- ${inv}`,
        windows: `& ([scriptblock]::Create((irm https://get.mush.example/install.ps1))) ${inv}`,
        expires: Date.now() + body.hours * HOUR,
      });
    }
    case 'POST /api/invites/close':
      invites = invites.map((i) => ({ ...i, closed: true }));
      return json({});
    case 'GET /api/trust': return json({ root: hex(9), controllers, invites });
    case 'POST /api/exec': {
      const ms = machines.filter((m) => body.keys.includes(m.key));
      await sleep(900);
      return json(ms.map((m) => execOne(m, body.command, body.who ?? {})));
    }
    case 'GET /api/releases':
      return json({ approved, machines: machines.filter((m) => m.state !== 'new').map((m) => ({ key: m.key, name: m.name, version: m.version })) });
    case 'POST /api/releases/approve':
      approved = body.version ?? '0.1.1';
      return json({});
  }

  if (p.startsWith('/api/files/')) {
    const op = p.slice('/api/files/'.length);
    const key = (q.get('key') ?? body?.key ?? body?.from?.key) as string;
    const m = need(machines.find((x) => x.key === key));
    const f = fsOf(m.key);
    const who: Who = body?.who ?? qWho;
    if (who.user && who.user !== 'user') throw new Fail(403, `No account named ${who.user} on ${m.name}.`);
    if (op === 'list') {
      const ps = parts(f, norm(f, q.get('path') ?? '~', who));
      const n = find(f, ps);
      if (!n) throw new Fail(404, 'No such folder.');
      if (n.kind !== 'folder') throw new Fail(400, 'This is not a folder.');
      const entries: Entry[] = [...n.children!.entries()].map(([name, c]) => ({ name, kind: c.kind, size: c.size, changed: c.changed }))
        .sort((a, b) => (a.kind === 'folder' ? 0 : 1) - (b.kind === 'folder' ? 0 : 1) || a.name.localeCompare(b.name));
      return json({ path: show(f, ps), entries });
    }
    if (op === 'read') {
      const n = find(f, parts(f, norm(f, q.get('path') ?? '', who)));
      if (!n || n.kind !== 'file') throw new Fail(404, 'No such file.');
      return new Response(n.text ?? `mock content (${n.size} bytes on the machine)\n`, {
        headers: { 'Content-Disposition': 'attachment', 'Content-Type': 'application/octet-stream' },
      });
    }
    const at = (path: string) => {
      const ps = parts(f, norm(f, path, who));
      const par = find(f, ps.slice(0, -1));
      if (!par || par.kind !== 'folder') throw new Fail(404, 'The folder does not exist.');
      return { par, name: ps[ps.length - 1] };
    };
    if (op === 'write' && method === 'PUT') {
      const { par, name } = at(q.get('path') ?? '');
      const blob = init.body as Blob;
      par.children!.set(name, file(blob?.size ?? 0, 0));
      return json({});
    }
    if (op === 'mkdir') {
      const { par, name } = at(body.path);
      if (par.children!.has(name)) throw new Fail(409, 'This name exists.');
      par.children!.set(name, { ...dir({}), changed: Date.now() });
      return json({});
    }
    if (op === 'remove') {
      const { par, name } = at(body.path);
      const n = par.children!.get(name);
      if (!n) throw new Fail(404, 'No such file.');
      if (n.kind === 'folder' && n.children!.size && !body.all) throw new Fail(409, 'The folder is not empty.');
      par.children!.delete(name);
      return json({});
    }
    if (op === 'rename') {
      const a = at(body.from);
      const b = at(body.to);
      const n = a.par.children!.get(a.name);
      if (!n) throw new Fail(404, 'No such file.');
      a.par.children!.delete(a.name);
      b.par.children!.set(b.name, n);
      return json({});
    }
    if (op === 'copy') {
      const src = find(f, parts(f, norm(f, body.from.path, who)));
      if (!src || src.kind !== 'file') throw new Fail(400, 'Only a file can be copied.');
      const tm = need(machines.find((x) => x.key === body.to.key));
      const tf = fsOf(tm.key);
      const dst = find(tf, parts(tf, norm(tf, body.to.path, who)));
      if (!dst || dst.kind !== 'folder') throw new Fail(404, 'The target folder does not exist.');
      const name = parts(f, norm(f, body.from.path, who)).pop()!;
      await sleep(600);
      dst.children!.set(name, { ...src, changed: Date.now() });
      return json({});
    }
  }
  return json({ error: `The mock has no ${method} ${p}.` }, 404);
}

// ---------- WebSocket /api/term ----------

class MockTerm extends EventTarget {
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSING = 2;
  static readonly CLOSED = 3;
  readonly CONNECTING = 0;
  readonly OPEN = 1;
  readonly CLOSING = 2;
  readonly CLOSED = 3;
  readyState = 0;
  binaryType: BinaryType = 'blob';
  url: string;
  onopen: ((e: Event) => void) | null = null;
  onmessage: ((e: MessageEvent) => void) | null = null;
  onclose: ((e: CloseEvent) => void) | null = null;
  onerror: ((e: Event) => void) | null = null;
  private line = '';
  private prompt = '';
  private enc = new TextEncoder();
  private dec = new TextDecoder();

  constructor(url: string) {
    super();
    this.url = url;
    const q = new URL(url).searchParams;
    const m = machines.find((x) => x.key === q.get('key'));
    setTimeout(() => {
      if (!m || !m.reachable || m.state !== 'ok') {
        this.readyState = 1;
        this.onopen?.(new Event('open'));
        this.text({ error: m ? `${m.name} does not answer` : 'no such machine' });
        this.close();
        return;
      }
      const root = q.get('root') === 'true';
      const user = root ? 'root' : q.get('user') || 'user';
      const win = (m.os ?? '').startsWith('windows');
      this.prompt = win
        ? (root ? `C:\\Windows\\System32> ` : `C:\\Users\\${user}> `)
        : root ? `\x1b[1mroot@${m.name}\x1b[0m:~# ` : `\x1b[1m${user}@${m.name}\x1b[0m:~$ `;
      this.readyState = 1;
      this.onopen?.(new Event('open'));
      this.bin(`mush shell on ${m.name} (${m.os}), as ${user}. Type "exit" to end.\r\n\r\n${this.prompt}`);
    }, 400);
  }

  private bin(s: string) {
    const data = this.enc.encode(s).buffer;
    this.onmessage?.(new MessageEvent('message', { data }));
  }
  private text(o: unknown) {
    this.onmessage?.(new MessageEvent('message', { data: JSON.stringify(o) }));
  }

  send(data: string | ArrayBufferLike | Blob | ArrayBufferView) {
    if (typeof data === 'string') return; // resize {cols, rows}
    const s = this.dec.decode(data instanceof ArrayBuffer ? data : (data as ArrayBufferView));
    for (const ch of s) {
      if (ch === '\r') {
        const cmd = this.line.trim();
        this.line = '';
        this.bin('\r\n');
        if (cmd === 'exit') { this.text({ exit: 0 }); this.close(); return; }
        if (cmd) this.bin(`${this.reply(cmd)}`);
        this.bin(this.prompt);
      } else if (ch === '\x7f') {
        if (this.line) { this.line = this.line.slice(0, -1); this.bin('\b \b'); }
      } else if (ch === '\x03') {
        this.line = ''; this.bin(`^C\r\n${this.prompt}`);
      } else if (ch >= ' ') {
        this.line += ch; this.bin(ch);
      }
    }
  }

  private reply(cmd: string): string {
    if (cmd === 'ls') return 'Documents  Downloads  projects  backup-2026-12-18.tar.gz\r\n';
    if (cmd === 'uptime') return ' 10:21:07 up 41 days,  2 users,  load average: 0.08, 0.05, 0.01\r\n';
    if (cmd === 'whoami') return `${this.prompt.includes('root') ? 'root' : 'user'}\r\n`;
    return `${cmd.split(' ')[0]}: this is a mock shell\r\n`;
  }

  close() {
    if (this.readyState === 3) return;
    this.readyState = 3;
    setTimeout(() => this.onclose?.(new CloseEvent('close')), 0);
  }
}

export function installMock(): void {
  const realFetch = window.fetch.bind(window);
  const unauth = new URLSearchParams(location.search).get('mock') === '401';
  window.fetch = async (input: RequestInfo | URL, init: RequestInit = {}) => {
    const url = new URL(typeof input === 'string' ? input : input instanceof URL ? input.href : input.url, location.href);
    if (!url.pathname.startsWith('/api/')) return realFetch(input, init);
    if (unauth) return json({ error: 'bad token' }, 401);
    try {
      return await handle(url, init);
    } catch (e) {
      return json({ error: (e as Error).message }, e instanceof Fail ? e.status : 500);
    }
  };
  const RealWS = window.WebSocket;
  const Patched = function (this: unknown, url: string | URL, protocols?: string | string[]) {
    const u = String(url);
    if (u.includes('/api/term')) return new MockTerm(u) as unknown as WebSocket;
    return new RealWS(u, protocols);
  } as unknown as typeof WebSocket;
  Object.assign(Patched, { CONNECTING: 0, OPEN: 1, CLOSING: 2, CLOSED: 3 });
  window.WebSocket = Patched;
  if (!sessionStorage.getItem('mush.token')) sessionStorage.setItem('mush.token', 'mock');
  console.info('[mush] mock API is on');
}
