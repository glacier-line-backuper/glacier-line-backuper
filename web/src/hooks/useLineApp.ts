import { useCallback, useEffect, useState } from 'react';
import { api, LineAppStatus } from '../api';

const BUSY_POLL_MS = 2000;
const IDLE_POLL_MS = 15_000;

export interface LineAppController {
  /** `null` until it is known. */
  status: LineAppStatus | null;
  /** These throw what the backend says against it. */
  sync: (unchecked?: boolean) => Promise<void>;
  steer: (what: 'pause' | 'resume' | 'stop') => Promise<void>;
}

/** The backup from the LINE app itself: asked for once, and again and again while it is in use. */
export function useLineApp(enabled: boolean, inUse: boolean): LineAppController {
  const [status, setStatus] = useState<LineAppStatus | null>(null);
  const running = status?.running ?? false;

  useEffect(() => {
    if (!enabled) return;
    let stale = false;
    const refresh = async () => {
      try {
        const next = await api.getLineAppStatus();
        if (!stale) setStatus(next);
      } catch {
        // The status is shown when it can be had; the page works without it.
      }
    };
    void refresh();
    const timer = inUse
      ? window.setInterval(() => void refresh(), running ? BUSY_POLL_MS : IDLE_POLL_MS)
      : undefined;
    return () => {
      stale = true;
      window.clearInterval(timer);
    };
  }, [enabled, inUse, running]);

  const sync = useCallback(
    async (unchecked = false) => setStatus(await api.syncLineApp(unchecked)),
    []
  );
  const steer = useCallback(
    async (what: 'pause' | 'resume' | 'stop') => setStatus(await api.steerLineApp(what)),
    []
  );
  return { status, sync, steer };
}
