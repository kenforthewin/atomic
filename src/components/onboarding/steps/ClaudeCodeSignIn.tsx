import { useCallback, useEffect, useState } from 'react';
import { Button } from '../../ui/Button';

type AuthAction = 'status' | 'login';
type AuthStatus = 'not_installed' | 'signed_out' | 'signed_in';

export function ClaudeCodeSignIn() {
  const [status, setStatus] = useState<AuthStatus | null>(null);
  const [pending, setPending] = useState<AuthAction | null>('status');
  const [error, setError] = useState<string | null>(null);

  const checkAuth = useCallback(async (action: AuthAction) => {
    setPending(action);
    setError(null);
    try {
      const { invoke } = await import('@tauri-apps/api/core');
      setStatus(await invoke<AuthStatus>('claude_code_auth', { action }));
    } catch (error) {
      setError(typeof error === 'string' ? error : 'Could not check Claude Code sign-in.');
    } finally {
      setPending(null);
    }
  }, []);

  useEffect(() => {
    void checkAuth('status');
  }, [checkAuth]);

  return (
    <>
      <p className="text-sm text-[var(--color-text-secondary)]">
        Claude Code opens your browser for sign-in. You’ll choose Atomic’s AI provider in the next step.
      </p>
      <div role="status" className="text-sm text-[var(--color-text-primary)]">
        {pending === 'status' && 'Checking Claude Code sign-in…'}
        {pending === 'login' && 'Complete sign-in in your browser…'}
        {!pending && status === 'signed_in' && 'Signed in to Claude Code.'}
        {!pending && status === 'signed_out' && 'Claude Code is signed out.'}
        {!pending && status === 'not_installed' && (
          <a
            href="https://code.claude.com/docs/en/setup"
            target="_blank"
            rel="noopener noreferrer"
            className="text-[var(--color-accent)] hover:underline"
          >
            Install Claude Code
          </a>
        )}
      </div>
      {error && (
        <p role="alert" className="text-xs text-red-500">
          {error} You can also run <code>claude auth login</code> in your terminal and check again.
        </p>
      )}
      <div className="flex flex-wrap gap-2">
        {status === 'signed_out' && (
          <Button onClick={() => void checkAuth('login')} disabled={pending !== null}>
            Sign in to Claude Code
          </Button>
        )}
        <Button variant="secondary" onClick={() => void checkAuth('status')} disabled={pending !== null}>
          Check status
        </Button>
      </div>
    </>
  );
}
