import { useState } from 'react';
import { KeyRound } from 'lucide-react';
import { addBrowser, signIn, supported, type Hello, type Request } from '../passkey';
import { CopyButton } from './ui';

/** The first screen of the portal in mushd: sign in with a passkey, or add this browser. */
export function SignIn({ hello }: { hello: Hello }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [adding, setAdding] = useState(hello.passkeys.length === 0);
  const [name, setName] = useState('');
  const [request, setRequest] = useState<Request | null>(null);
  // The browser used a passkey that the roster does not have now: it was removed.
  const [removed, setRemoved] = useState(false);

  const run = async (work: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    setRemoved(false);
    try {
      await work();
    } catch (e) {
      const text = e instanceof Error ? e.message : String(e);
      if (/not in the roster/.test(text)) {
        setRemoved(true);
      } else {
        setError(text);
      }
    } finally {
      setBusy(false);
    }
  };

  const where = hello.machine ? `${hello.machine}, ` : '';

  if (!supported()) {
    return (
      <div className="gate">
        <div className="gate-box" role="alert">
          <KeyRound size={28} aria-hidden className="gate-icon" />
          <h1>This page needs HTTPS</h1>
          <p>A passkey works only on an HTTPS address or on <code>localhost</code>.</p>
          <p className="muted-p">Open the portal through a door with HTTPS, or on this machine at <code>http://localhost:7120</code>.</p>
        </div>
      </div>
    );
  }

  return (
    <div className="gate">
      <div className="gate-box stack">
        <KeyRound size={28} aria-hidden className="gate-icon" />
        <h1>Mesh {hello.mesh.name}</h1>
        <p className="muted-p">Served by {where}mush {hello.version}, at {hello.rp}.</p>

        {!adding && (
          <>
            <p>Sign in with your passkey. The session stays for at most 12 hours. A root action asks for the passkey again.</p>
            <div className="row-gap">
              <button type="button" className="btn btn-primary" disabled={busy}
                onClick={() => run(async () => { await signIn(); location.reload(); })}>
                {busy ? 'Waiting for the passkey…' : 'Sign in with a passkey'}
              </button>
              <button type="button" className="btn btn-ghost" disabled={busy} onClick={() => setAdding(true)}>
                Add this browser
              </button>
            </div>
          </>
        )}

        {adding && !request && (
          <>
            <p>
              {hello.passkeys.length === 0
                ? `No passkey for ${hello.rp} is in the roster yet. `
                : ''}
              Make a passkey in this browser. Then a control device with the right <code>manage</code> must approve it.
            </p>
            <label className="field">
              <span>Name of this browser</span>
              <input className="input" value={name} maxLength={63} placeholder="laptop-chrome"
                autoCapitalize="none" spellCheck={false}
                onChange={(e) => setName(e.target.value.toLowerCase().replace(/[^a-z0-9-]+/g, '-'))} />
              <span className="muted-small">Use a-z, 0-9 and -.</span>
            </label>
            <div className="row-gap">
              <button type="button" className="btn btn-primary" disabled={busy || !name.trim()}
                onClick={() => run(async () => setRequest(await addBrowser(name.replace(/^-+|-+$/g, ''))))}>
                {busy ? 'Waiting for the passkey…' : 'Make a passkey'}
              </button>
              {hello.passkeys.length > 0 && (
                <button type="button" className="btn btn-ghost" disabled={busy} onClick={() => setAdding(false)}>
                  Back
                </button>
              )}
            </div>
          </>
        )}

        {request && (
          <>
            <p>Run this command on a control device:</p>
            <pre className="mono wrap-pre">{request.command}</pre>
            <div className="row-gap"><CopyButton text={request.command} label="Copy the command" /></div>
            <p>The control device shows a check code. Make sure that it is the same:</p>
            <p className="check-code"><strong className="mono">{request.code}</strong></p>
            <p className="muted-p">When the control device says that the passkey is ready, load this page again and sign in.</p>
            <div className="row-gap">
              <button type="button" className="btn btn-primary" onClick={() => location.reload()}>Load the page again</button>
            </div>
          </>
        )}

        {removed && !adding && (
          <div role="alert">
            <p className="error-text">The mesh does not accept this passkey. Someone removed it from the roster.</p>
            <p className="muted-p">Remove it from your browser or your password manager. Then make a new passkey for this browser.</p>
            <div className="row-gap">
              <button type="button" className="btn btn-primary" onClick={() => { setRemoved(false); setAdding(true); }}>
                Make a new passkey
              </button>
            </div>
          </div>
        )}

        {error && <p role="alert" className="error-text">{error}</p>}
        <p className="muted-p"><a href="#/docs/doors">Help: the doors and the passkeys</a></p>
      </div>
    </div>
  );
}
