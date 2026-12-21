// Shapes from docs/portal-api.md.

export type Cap = 'view' | 'user' | 'root' | 'manage';

export interface State {
  version: string;
  mesh: { name: string; id: string };
  me: { key: string | null; name: string; caps: Cap[]; passkey?: boolean };
  /** The portal in mushd: the machine that serves the page, and the end of the session. */
  served_by?: string | null;
  until?: number;
}

export type MachineState = 'new' | 'ok' | 'hold';
export type PathKind = 'direct' | 'relay' | null;

export interface Machine {
  key: string;
  short: string;
  name: string;
  tags: string[];
  state: MachineState;
  code: string;
  reachable: boolean;
  path: PathKind;
  heard: number | null;
  os: string | null;
  version: string | null;
  /** false: `reachable` is a guess from the last news, and `path` is not known yet. */
  checked: boolean;
  /** The hardware and the system, from the machine itself. null before version 0.1.3. */
  facts: Facts | null;
  /** What the machine can do: facts, worker, helper, portal, names. Empty before version 0.1.3. */
  caps: string[];
}

export interface Disk {
  mount: string;
  fs: string;
  total: number;
  free: number;
  removable: boolean;
}

export interface Facts {
  /** When the machine collected the facts, in ms. */
  at: number;
  host: string;
  system: string;
  kernel: string;
  arch: string;
  cpu: string;
  cores: number;
  threads: number;
  memory: number;
  memory_used: number;
  swap: number;
  swap_used: number;
  disks: Disk[];
  /** Seconds since 1970. */
  boot: number;
  load: [number, number, number];
  more: Record<string, string>;
}

export interface Who {
  root?: boolean;
  user?: string | null;
}

export interface Invite {
  invite: string;
  linux: string;
  windows: string;
  expires: number;
}

export interface Controller {
  key: string;
  name: string;
  caps: Cap[];
  removed: boolean;
  me: boolean;
}

export interface InviteInfo {
  key: string;
  uses: number;
  used: number;
  expires: number;
  tags: string[];
  closed: boolean;
}

export interface Trust {
  root: string;
  controllers: Controller[];
  invites: InviteInfo[];
}

export interface ExecResult {
  key: string;
  code: number | null;
  stdout: string;
  stderr: string;
  error: string | null;
  ms: number;
}

export type EntryKind = 'file' | 'folder' | 'link' | 'other';

export interface Entry {
  name: string;
  kind: EntryKind;
  size: number;
  changed: number;
}

export interface Listing {
  path: string;
  entries: Entry[];
}

export interface Releases {
  approved: string | null;
  machines: { key: string; name: string; version: string | null }[];
}
