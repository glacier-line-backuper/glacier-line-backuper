import { useCallback, useEffect, useRef, useState } from 'react';
import { api, CollectorConfig, CollectorStatus, RemoteChatEntry } from '../api';
import { sourcesOf } from '../lib/sources';

const BUSY_POLL_MS = 1500;
const IDLE_POLL_MS = 10_000;

export interface CollectorController {
  collector: CollectorStatus | null;
  remoteChats: RemoteChatEntry[];
  loadingRemoteChats: boolean;
  /** Run an API call that returns the new status, e.g. login or sync. */
  runAction: (action: () => Promise<CollectorStatus>) => Promise<void>;
  updateConfig: (patch: Partial<CollectorConfig>) => Promise<void>;
  toggleRemoteChat: (title: string, checked: boolean) => Promise<void>;
  refreshRemoteChats: () => Promise<void>;
}

export function isCollectorBusy(status: CollectorStatus | null): boolean {
  return (
    status !== null &&
    ['provisioning', 'waiting_for_qr', 'waiting_for_pin', 'syncing'].includes(status.phase)
  );
}

export function useCollector(
  enabled: boolean,
  run: (action: () => Promise<unknown>) => Promise<void>,
  load: (action: () => Promise<unknown>) => Promise<void>,
  /** Changes with the chats in the backup, which are among those to choose from. */
  dataRevision: number
): CollectorController {
  const [collector, setCollector] = useState<CollectorStatus | null>(null);
  const [remoteChats, setRemoteChats] = useState<RemoteChatEntry[]>([]);
  const [loadingRemoteChats, setLoadingRemoteChats] = useState(false);
  /** Latest configuration including changes whose request is still running. */
  const configRef = useRef<CollectorConfig | null>(null);
  /** Counts local changes, so that a status requested earlier does not undo them. */
  const revisionRef = useRef(0);

  const applyStatus = useCallback((status: CollectorStatus) => {
    revisionRef.current += 1;
    configRef.current = status.config;
    setCollector(status);
  }, []);

  const busy = isCollectorBusy(collector);
  useEffect(() => {
    if (!enabled) return;
    let cancelled = false;
    let timer: number | undefined;
    const poll = async () => {
      const revision = revisionRef.current;
      try {
        const status = await api.getCollectorStatus();
        if (!cancelled && revision === revisionRef.current) applyStatus(status);
      } catch {
        // Retried below. Errors of user actions are reported where they happen.
      }
      if (!cancelled) timer = window.setTimeout(poll, busy ? BUSY_POLL_MS : IDLE_POLL_MS);
    };
    void poll();
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [enabled, busy, applyStatus]);

  const loggedIn = collector?.phase === 'logged_in';
  const fromLineApp = collector !== null && sourcesOf(collector.config).includes('line_app');
  useEffect(() => {
    if (!enabled || !(loggedIn || fromLineApp)) return;
    let stale = false;
    void load(async () => {
      const chats = await api.listCollectorChats();
      if (!stale) setRemoteChats(chats);
    });
    return () => {
      stale = true;
    };
  }, [enabled, loggedIn, fromLineApp, dataRevision, load]);

  const runAction = useCallback(
    (action: () => Promise<CollectorStatus>) => run(async () => applyStatus(await action())),
    [run, applyStatus]
  );

  const updateConfig = useCallback(
    (patch: Partial<CollectorConfig>) =>
      run(async () => {
        if (!configRef.current) return;
        const next = { ...configRef.current, ...patch };
        configRef.current = next;
        revisionRef.current += 1;
        setCollector((prev) => prev && { ...prev, config: next });
        try {
          await api.saveCollectorConfig(next);
        } catch (err) {
          applyStatus(await api.getCollectorStatus());
          throw err;
        }
        setRemoteChats(await api.listCollectorChats());
      }),
    [run, applyStatus]
  );

  const toggleRemoteChat = useCallback(
    async (title: string, checked: boolean) => {
      const config = configRef.current;
      if (!config) return;
      const key = config.select_all_chats ? 'excluded_chat_titles' : 'selected_chat_titles';
      const listed = checked !== config.select_all_chats;
      const others = config[key].filter((other) => other !== title);
      await updateConfig({ [key]: listed ? [...others, title] : others });
    },
    [updateConfig]
  );

  const refreshRemoteChats = useCallback(async () => {
    setLoadingRemoteChats(true);
    await run(async () => setRemoteChats(await api.listCollectorChats(true)));
    setLoadingRemoteChats(false);
  }, [run]);

  return {
    collector,
    remoteChats,
    loadingRemoteChats,
    runAction,
    updateConfig,
    toggleRemoteChat,
    refreshRemoteChats,
  };
}
