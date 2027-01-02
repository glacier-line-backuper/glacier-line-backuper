import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  AccountProfile,
  api,
  Capabilities,
  ChatSummary,
  EncryptionStatus,
  hasInjectedDesktopToken,
  hasServerSessionToken,
  IS_DEMO,
  onUnauthorized,
  setServerSessionToken,
  SystemStatus,
} from './api';
import { AppContext, AppContextValue } from './AppContext';
import { Banner } from './components/Banner';
import { ImportWidget } from './components/ImportWidget';
import { Lightbox } from './components/Lightbox';
import { LoginScreen } from './components/LoginScreen';
import { Sidebar, Tab } from './components/Sidebar';
import { VaultUnlockScreen } from './components/VaultUnlockScreen';
import { Wizard } from './components/Wizard';
import { useCollector } from './hooks/useCollector';
import { useLineApp } from './hooks/useLineApp';
import { useSelfNames } from './hooks/useSelfNames';
import { usePhone } from './hooks/usePhone';
import { useStoredState } from './hooks/useStoredState';
import { Locale, messagesFor } from './i18n';
import { phoneBridge } from './lib/phone';
import { BACK_RANK, useBack } from './lib/back';
import { errorMessage } from './lib/format';
import type { KeptTarget } from './lib/keepsakes';
import { MediaRef } from './lib/media';
import { gapsToShow, sourcesOf } from './lib/sources';
import { AutoBackupPage } from './pages/AutoBackupPage';
import { ChatsPage, ChatTarget } from './pages/ChatsPage';
import { MediaPage } from './pages/MediaPage';
import { OverviewPage } from './pages/OverviewPage';
import { SearchPage } from './pages/SearchPage';
import { SettingsPage, ThemeMode } from './pages/SettingsPage';
import { TrashPage } from './pages/TrashPage';

const INFO_BANNER_MS = 4500;

export function App() {
  const [locale, setLocale] = useStoredState<Locale>('glb.locale', 'zh-TW');
  const [themeMode, setThemeMode] = useStoredState<ThemeMode>('glb.theme', 'system');
  const [onboarded, setOnboarded] = useStoredState('glb.onboarded', '');
  const t = messagesFor(locale, phoneBridge() !== null);

  const [access, setAccess] = useState<'checking' | 'locked' | 'open'>('checking');
  const [encryption, setEncryption] = useState<EncryptionStatus | null>(null);
  const [accounts, setAccounts] = useState<AccountProfile[]>([]);
  const [tab, setTab] = useState<Tab>('overview');
  const [caps, setCaps] = useState<Capabilities | null>(null);
  const [status, setStatus] = useState<SystemStatus | null>(null);
  const [chats, setChats] = useState<ChatSummary[] | null>(null);
  const [chatTarget, setChatTarget] = useState<ChatTarget | null>(null);
  const [lightbox, setLightbox] = useState<MediaRef | null>(null);
  const [wizardOpen, setWizardOpen] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [dataRevision, setDataRevision] = useState(0);
  const selfNames = useSelfNames();

  useEffect(() => {
    document.documentElement.lang = locale;
  }, [locale]);

  useEffect(() => {
    if (themeMode === 'system') {
      document.documentElement.removeAttribute('data-theme');
    } else {
      document.documentElement.setAttribute('data-theme', themeMode);
    }
  }, [themeMode]);

  const load = useCallback(async (action: () => Promise<unknown>) => {
    try {
      await action();
    } catch (err) {
      setError(errorMessage(err));
    }
  }, []);
  const run = useCallback(
    (action: () => Promise<unknown>) => {
      setError(null);
      return load(action);
    },
    [load]
  );

  useEffect(() => {
    if (!info) return;
    const timer = window.setTimeout(() => setInfo(null), INFO_BANNER_MS);
    return () => window.clearTimeout(timer);
  }, [info]);

  // The stored token becomes invalid when the server password changes.
  useEffect(() => onUnauthorized(() => setAccess('locked')), []);

  useEffect(() => {
    const checkAccess = async () => {
      if (hasInjectedDesktopToken() || hasServerSessionToken()) return 'open';
      try {
        return (await api.checkAuthRequired()).required ? 'locked' : 'open';
      } catch {
        return 'open';
      }
    };
    void checkAccess().then(setAccess);
  }, []);

  const refreshCoreData = useCallback(async () => {
    const [nextEnc, nextAccounts] = await Promise.all([
      api.getEncryptionStatus(),
      api.listAccounts(),
    ]);
    setEncryption(nextEnc);
    setAccounts(nextAccounts);
    if (nextEnc.locked) {
      setChats([]);
      return;
    }
    const [nextCaps, nextStatus, nextChats] = await Promise.all([
      api.getCapabilities(),
      api.getStatus(),
      api.listChats(),
    ]);
    setCaps(nextCaps);
    setStatus(nextStatus);
    setChats(nextChats);
    setDataRevision((r) => r + 1);
    setChatTarget((prev) => {
      if (prev && nextChats.some((c) => c.chat_id === prev.chatId)) return prev;
      return nextChats[0] ? { chatId: nextChats[0].chat_id } : null;
    });
  }, []);

  const vaultUnlocked = access === 'open' && encryption !== null && !encryption.locked;
  const collectorCtl = useCollector(vaultUnlocked, run, load, dataRevision);
  const { collector } = collectorCtl;
  const lineApp = useLineApp(
    vaultUnlocked,
    collector !== null && sourcesOf(collector.config).includes('line_app')
  );
  const phone = usePhone(() => void load(refreshCoreData));
  const lastSyncAt = collector?.last_sync?.finished_at ?? null;
  const lineAppRunAt = lineApp.status?.run?.finished_at ?? null;
  const refreshKey = `${lastSyncAt ?? ''}:${dataRevision}`;

  // Initially, and whenever a backup has finished.
  useEffect(() => {
    if (access === 'open') void load(refreshCoreData);
  }, [access, lastSyncAt, lineAppRunAt, load, refreshCoreData]);

  const accountName = collector?.account_name;
  const { adoptDefaultSelf } = selfNames;
  useEffect(() => {
    if (accountName) adoptDefaultSelf(accountName);
  }, [accountName, adoptDefaultSelf]);

  // Offer the wizard once, if there is no backup yet and the vault is unlocked.
  const wizardOffered = useRef(false);
  useEffect(() => {
    if (vaultUnlocked && chats && !wizardOffered.current) {
      wizardOffered.current = true;
      if (!onboarded && chats.length === 0) setWizardOpen(true);
    }
  }, [vaultUnlocked, chats, onboarded]);

  /** The page a chat was opened from, and is left for again. */
  const [cameFrom, setCameFrom] = useState<Tab | null>(null);
  const tabRef = useRef(tab);
  tabRef.current = tab;
  const showChat = useCallback((target: ChatTarget) => {
    if (tabRef.current !== 'chats') setCameFrom(tabRef.current);
    setChatTarget(target);
    setTab('chats');
  }, []);
  const leaveChat = useCallback(() => {
    if (cameFrom) setTab(cameFrom);
    setCameFrom(null);
  }, [cameFrom]);
  useBack(BACK_RANK.page, tab !== 'overview', () => setTab('overview'));

  const openChat = useCallback(
    (chatId: string, seq?: number) => showChat({ chatId, seq, asked: true }),
    [showChat]
  );

  const openKept = useCallback(
    (chatId: string, kept: KeptTarget) => showChat({ chatId, kept, asked: true }),
    [showChat]
  );

  const openSourceSetting = useCallback(() => {
    setTab('auto');
    // Once the page is there.
    window.setTimeout(() => {
      const setting = document.getElementById('backup-source');
      setting?.scrollIntoView({ behavior: 'smooth', block: 'start' });
    }, 60);
  }, []);

  const appContext = useMemo<AppContextValue>(
    () => ({
      t,
      run,
      load,
      download: (save) =>
        run(async () => {
          const savedPath = await save();
          if (savedPath) setInfo(`${t.savedToDownloads}${savedPath}`);
        }),
      showInfo: setInfo,
      openChat,
      openKept,
      openSourceSetting,
      openLightbox: setLightbox,
    }),
    [t, run, load, openChat, openKept, openSourceSetting]
  );

  const selectTab = (next: Tab) => {
    // Opened from the menu, a chat shows its latest messages instead of the last search hit.
    if (next === 'chats') setChatTarget((prev) => prev && { chatId: prev.chatId });
    setCameFrom(null);
    setTab(next);
    // What the reader has brought so far; the end of its run is noticed by itself.
    if (lineApp.status?.running) void load(refreshCoreData);
  };

  const handleBackupDirChanged = async (next: SystemStatus) => {
    setStatus(next);
    setChatTarget(null);
    await refreshCoreData();
  };

  const handleAccountChange = async (action: () => Promise<AccountProfile[]>) => {
    await run(async () => {
      const nextAccounts = await action();
      setAccounts(nextAccounts);
      setChatTarget(null);
      setLightbox(null);
      await refreshCoreData();
      const nextEnc = await api.getEncryptionStatus();
      if (!nextEnc.locked) {
        await collectorCtl.runAction(api.getCollectorStatus);
      }
    });
  };

  if (access === 'checking') return null;
  if (access === 'locked') {
    return (
      <LoginScreen
        t={t}
        onLogin={(token) => {
          setServerSessionToken(token);
          setError(null);
          setAccess('open');
        }}
      />
    );
  }
  if (!encryption) return null;
  if (encryption.locked) {
    return (
      <VaultUnlockScreen
        t={t}
        accounts={accounts}
        onUnlocked={() => void load(refreshCoreData)}
        onSwitchAccount={(id) => handleAccountChange(() => api.switchAccount(id))}
      />
    );
  }

  const chatList = chats ?? [];
  const handleImported = async () => {
    await refreshCoreData();
    await collectorCtl.runAction(api.getCollectorStatus);
  };
  const handleRetryHistoryGap = (chatId: string) => {
    void collectorCtl.runAction(async () => {
      const res = await api.retryHistoryGap(chatId);
      await refreshCoreData();
      setInfo(
        res.bridged
          ? `${t.historyGapBridgedMsg}${res.backfilled_count}`
          : `${t.historyGapStillOpenMsg}${res.backfilled_count}）`
      );
      return res.status;
    });
  };
  const handleDismissHistoryGap = (chatId: string, afterTimestamp: string) => {
    void collectorCtl.runAction(() => api.dismissHistoryGap(chatId, afterTimestamp));
  };
  const importWidget = <ImportWidget onImported={handleImported} />;
  return (
    <AppContext.Provider value={appContext}>
      <div className="layout">
        <Sidebar
          tab={tab}
          onSelect={selectTab}
          caps={caps}
          collector={collector}
          lineApp={lineApp.status}
          phone={phone}
          accounts={accounts}
          onSwitchAccount={(id) => handleAccountChange(() => api.switchAccount(id))}
          onCreateAccount={(label) => handleAccountChange(() => api.createAccount(label))}
          onRemoveAccount={(id) => handleAccountChange(() => api.removeAccount(id))}
        />
        <main className="content">
          <Banner kind="info" message={info} onClose={() => setInfo(null)} />
          <Banner kind="error" message={error} onClose={() => setError(null)} />

          {tab === 'overview' && (
            <OverviewPage
              status={status}
              encryption={encryption}
              collectorCtl={collectorCtl}
              lineApp={lineApp}
              phone={phone}
              onOpenAutoBackup={() => setTab('auto')}
              chats={chatList}
            >
              {importWidget}
            </OverviewPage>
          )}
          {tab === 'auto' && (
            <AutoBackupPage
              collectorCtl={collectorCtl}
              lineApp={lineApp}
              phone={phone}
              onRetryGap={handleRetryHistoryGap}
              onDismissGap={handleDismissHistoryGap}
              onOpenImport={() => setTab('import')}
            />
          )}
          {tab === 'chats' && (
            <ChatsPage
              chats={chatList}
              target={chatTarget}
              cameFrom={cameFrom}
              onLeaveChat={leaveChat}
              avatarIds={status?.avatar_ids ?? []}
              gaps={gapsToShow(collector)}
              historyGaps={collector?.history_gaps ?? []}
              canRetryGap={collector?.phase === 'logged_in'}
              onRetryGap={handleRetryHistoryGap}
              onDismissGap={handleDismissHistoryGap}
              onOpenImport={() => setTab('import')}
              refreshKey={refreshKey}
              selfNames={selfNames}
              readingsMode={collector?.config.readings_mode ?? 'merge'}
              onMessageDeleted={refreshCoreData}
              onChatDeleted={async () => {
                setChatTarget(null);
                await refreshCoreData();
              }}
            />
          )}
          {tab === 'trash' && <TrashPage refreshKey={refreshKey} onChanged={refreshCoreData} />}
          {tab === 'media' && <MediaPage chats={chatList} refreshKey={refreshKey} />}
          {/* Stays mounted to keep the results while the user looks at a hit. */}
          <div style={{ display: tab === 'search' ? 'contents' : 'none' }}>
            <SearchPage chats={chatList} />
          </div>
          {tab === 'import' && (
            <div className="page-wrap">
              <h1 className="page-title">{t.navImport}</h1>
              {importWidget}
            </div>
          )}
          {tab === 'settings' && (
            <SettingsPage
              caps={caps}
              status={status}
              encryption={encryption}
              onEncryptionChanged={async (next) => {
                setEncryption(next);
                await refreshCoreData();
              }}
              selfNames={selfNames}
              locale={locale}
              onLocaleChange={(next) => {
                setLocale(next);
                // The made-up chats of the demo are in the language chosen when it loads.
                if (IS_DEMO) {
                  localStorage.setItem('glb.locale', next);
                  const url = new URL(location.href);
                  url.searchParams.delete('lang');
                  location.replace(url);
                }
              }}
              themeMode={themeMode}
              onThemeModeChange={setThemeMode}
              onBackupDirChanged={handleBackupDirChanged}
              onIndexRebuilt={refreshCoreData}
              onOpenWizard={() => setWizardOpen(true)}
              collectorCtl={collectorCtl}
            />
          )}
        </main>

        {wizardOpen && (
          <Wizard
            caps={caps}
            status={status}
            collectorCtl={collectorCtl}
            lineApp={lineApp.status}
            phone={phone}
            onBackupDirChanged={handleBackupDirChanged}
            onFinish={(nextTab) => {
              setOnboarded('1');
              setWizardOpen(false);
              if (nextTab) setTab(nextTab);
            }}
          />
        )}
        {lightbox && <Lightbox item={lightbox} onClose={() => setLightbox(null)} />}
      </div>
    </AppContext.Provider>
  );
}
