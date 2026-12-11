import { useCallback, useEffect, useState } from 'react';
import { Button } from '../../ui/Button';
import { localCliProviders, type LocalCliProvider } from '../../../lib/localCli';

type AuthAction = 'status' | 'login';
type AuthStatus = 'not_installed' | 'signed_out' | 'signed_in';

export function LocalCliSignIn({
  provider,
  onSignedIn,
}: {
  provider: LocalCliProvider;
  onSignedIn?: (provider: LocalCliProvider, signedIn: boolean) => void;
}) {
  const { label, authCommand, installUrl, loginCommand } = localCliProviders[provider];
  const [status, setStatus] = useState<AuthStatus | null>(null);
  const [pending, setPending] = useState<AuthAction | null>('status');
  const [error, setError] = useState<string | null>(null);

  const checkAuth = useCallback(async (action: AuthAction) => {
    setPending(action);
    setError(null);
    try {
      const { invoke } = await import('@tauri-apps/api/core');
      const nextStatus = await invoke<AuthStatus>(authCommand, { action });
      setStatus(nextStatus);
      onSignedIn?.(provider, nextStatus === 'signed_in');
    } catch (error) {
      onSignedIn?.(provider, false);
      setError(typeof error === 'string' ? error : `Could not check ${label} sign-in.`);
    } finally {
      setPending(null);
    }
  }, [authCommand, label, onSignedIn, provider]);

  useEffect(() => {
    void checkAuth('status');
  }, [checkAuth]);

  return (
    <>
      <p className="text-sm text-[var(--color-text-secondary)]">
        Atomic uses your installed {label} for chat, wiki, and automatic tags. Sign-in opens in your browser.
      </p>
      <div role="status" className="text-sm text-[var(--color-text-primary)]">
        {pending === 'status' && `Checking ${label} sign-in…`}
        {pending === 'login' && 'Complete sign-in in your browser…'}
        {!pending && status === 'signed_in' && `Signed in to ${label}.`}
        {!pending && status === 'signed_out' && `${label} is signed out.`}
        {!pending && status === 'not_installed' && (
          <a
            href={installUrl}
            target="_blank"
            rel="noopener noreferrer"
            className="text-[var(--color-accent)] hover:underline"
          >
            Install {label}
          </a>
        )}
      </div>
      {error && (
        <p role="alert" className="text-xs text-red-500">
          {error} You can also run <code>{loginCommand}</code> in your terminal and check again.
        </p>
      )}
      <div className="flex flex-wrap gap-2">
        {status === 'signed_out' && (
          <Button onClick={() => void checkAuth('login')} disabled={pending !== null}>
            Sign in to {label}
          </Button>
        )}
        <Button variant="secondary" onClick={() => void checkAuth('status')} disabled={pending !== null}>
          Check status
        </Button>
      </div>
    </>
  );
}
