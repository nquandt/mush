import { useEffect, useRef, useState } from 'react';
import { Terminal as XTerm } from '@xterm/xterm';
import { FitAddon } from '@xterm/addon-fit';
import '@xterm/xterm/css/xterm.css';
import { Plug, RotateCcw, Unplug } from 'lucide-react';
import { openTerm } from '../api';
import type { Machine, Who } from '../types';
import { useStore } from '../store';
import { WhoPicker } from './ui';

type Status = 'idle' | 'connecting' | 'open' | 'ended';

function cssVar(name: string): string {
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim();
}

function whoText(who: Who): string {
  if (who.root) return 'root';
  if (who.user) return who.user;
  return 'the default account';
}

/**
 * A shell over WebSocket /api/term: binary in and out, text {cols,rows} on resize,
 * text {exit} or {error} at the end.
 */
export default function Terminal({ machine, initialWho, autoStart = true }: {
  machine: Machine; initialWho?: Who; autoStart?: boolean;
}) {
  const { can } = useStore();
  const [who, setWho] = useState<Who>(initialWho ?? {});
  const [session, setSession] = useState(autoStart ? 1 : 0);
  const [status, setStatus] = useState<Status>('idle');
  const [end, setEnd] = useState<string | null>(null);
  const [connectedAs, setConnectedAs] = useState<Who>(who);
  const box = useRef<HTMLDivElement>(null);
  const wsRef = useRef<WebSocket | null>(null);

  useEffect(() => {
    if (!session || !box.current) return;
    const term = new XTerm({
      fontFamily: cssVar('--mono') || 'monospace',
      fontSize: 14,
      lineHeight: 1.2,
      cursorBlink: true,
      scrollback: 5000,
      convertEol: false,
      theme: {
        background: cssVar('--term-bg'),
        foreground: cssVar('--term-text'),
        cursor: cssVar('--term-text'),
        selectionBackground: '#5a5a5a',
      },
    });
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(box.current);
    try { fit.fit(); } catch { /* not laid out yet */ }

    const as = { ...who };
    setConnectedAs(as);
    setStatus('connecting');
    setEnd(null);
    const enc = new TextEncoder();
    let finished = false;
    let cancelled = false;
    let ws: WebSocket | null = null;

    const attach = (sock: WebSocket) => {
    ws = sock;
    sock.binaryType = 'arraybuffer';
    wsRef.current = sock;
    sock.onopen = () => { setStatus('open'); term.focus(); };
    sock.onmessage = (ev) => {
      if (typeof ev.data === 'string') {
        try {
          const msg = JSON.parse(ev.data) as { exit?: number; error?: string };
          if (msg.error !== undefined) {
            finished = true;
            setEnd(`The shell stopped: ${msg.error}`);
            term.write(`\r\n\x1b[2m[${msg.error}]\x1b[0m\r\n`);
          } else if (msg.exit !== undefined) {
            finished = true;
            setEnd(`The shell ended with exit code ${msg.exit}.`);
            term.write(`\r\n\x1b[2m[exit ${msg.exit}]\x1b[0m\r\n`);
          }
        } catch {
          term.write(ev.data);
        }
        return;
      }
      term.write(new Uint8Array(ev.data as ArrayBuffer));
    };
    sock.onclose = () => {
      setStatus('ended');
      if (!finished) setEnd('The connection closed.');
    };
    sock.onerror = () => { if (!finished) setEnd('The connection failed.'); };

    };

    openTerm(machine.key, term.cols || 80, term.rows || 24, as)
      .then((sock) => { if (cancelled) sock.close(); else attach(sock); })
      .catch((e: unknown) => {
        setStatus('ended');
        setEnd(`The shell did not start: ${e instanceof Error ? e.message : String(e)}`);
      });

    const open = () => (ws && ws.readyState === WebSocket.OPEN ? ws : null);
    const send = (d: string) => { open()?.send(enc.encode(d)); };
    const d1 = term.onData(send);
    const d2 = term.onBinary((d) => {
      const b = new Uint8Array(d.length);
      for (let i = 0; i < d.length; i++) b[i] = d.charCodeAt(i) & 0xff;
      open()?.send(b);
    });
    const d3 = term.onResize(({ cols, rows }) => {
      open()?.send(JSON.stringify({ cols, rows }));
    });
    const ro = new ResizeObserver(() => { try { fit.fit(); } catch { /* hidden */ } });
    ro.observe(box.current);

    // Follow the theme (the terminal colors are tokens too).
    const mo = new MutationObserver(() => {
      term.options.theme = { ...term.options.theme, background: cssVar('--term-bg'), foreground: cssVar('--term-text') };
    });
    mo.observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });

    return () => {
      ro.disconnect(); mo.disconnect();
      d1.dispose(); d2.dispose(); d3.dispose();
      cancelled = true;
      if (ws) { ws.onclose = null; ws.close(); }
      wsRef.current = null;
      term.dispose();
    };
    // Reconnect only when a new session starts.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [session, machine.key]);

  const isRoot = !!connectedAs.root && session > 0;
  const title = session > 0
    ? `${isRoot ? 'Root shell' : 'Shell'} on ${machine.name}${connectedAs.user && !isRoot ? ` as ${connectedAs.user}` : ''}`
    : `Shell on ${machine.name}`;

  return (
    <section className="term" aria-label={title}>
      <div className="term-head">
        <strong className={isRoot ? 'root-title' : undefined}>{title}</strong>
        <span className="term-status muted-small">
          {status === 'connecting' && 'Connecting…'}
          {status === 'open' && 'Connected'}
          {status === 'ended' && (end ?? 'Ended')}
          {status === 'idle' && `Opens as ${whoText(who)}`}
        </span>
        <span className="grow" />
        <WhoPicker who={who} onChange={setWho} disabledRoot={!can('root')} />
        {status === 'open' || status === 'connecting' ? (
          <button type="button" className="btn" onClick={() => { wsRef.current?.close(); }}>
            <Unplug size={16} aria-hidden />Close
          </button>
        ) : (
          <button type="button" className={`btn ${who.root ? 'btn-root' : 'btn-primary'}`}
            onClick={() => setSession((s) => s + 1)}>
            {session ? <RotateCcw size={16} aria-hidden /> : <Plug size={16} aria-hidden />}
            {who.root ? 'Open a root shell' : session ? 'Open again' : 'Open a shell'}
          </button>
        )}
      </div>
      {session > 0 && status === 'open' && JSON.stringify(who) !== JSON.stringify(connectedAs) && (
        <div className="term-hint muted-small">The account changes at the next shell.</div>
      )}
      <div className="term-body">
        {session > 0 ? <div ref={box} className="term-screen" /> : (
          <div className="term-empty">Choose the account, then open a shell.</div>
        )}
      </div>
    </section>
  );
}
