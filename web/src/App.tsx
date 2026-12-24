import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Archive,
  Download,
  ExternalLink,
  FileText,
  FileUp,
  FolderArchive,
  Image as ImageIcon,
  LayoutDashboard,
  MessageSquare,
  PanelRight,
  Paperclip,
  Pin,
  QrCode,
  RefreshCw,
  Search,
  Settings,
  ShieldCheck,
  Snowflake,
  UserCheck,
  X,
} from 'lucide-react';
import {
  api,
  buildMediaUrl,
  buildZipExportUrl,
  Capabilities,
  ChatInfo,
  ChatLinkItem,
  ChatSummary,
  CollectorConfig,
  CollectorStatus,
  hasInjectedDesktopToken,
  ImportResult,
  IntegrityReport,
  MediaItem,
  MessageRecord,
  RemoteChatEntry,
  SearchHit,
  setServerSessionToken,
  SystemStatus,
} from './api';
import { Locale, messages as i18n } from './i18n';

type Tab = 'overview' | 'auto' | 'chats' | 'media' | 'search' | 'import' | 'settings';
type ThemeMode = 'system' | 'light' | 'dark';

const LS_DEFAULT_SELF = 'glb.defaultSelfName';
const LS_CHAT_SELF_MAP = 'glb.chatSelfMap';
const LS_ONBOARDED = 'glb.onboarded';
const LS_LOCALE = 'glb.locale';
const LS_THEME = 'glb.theme';
const LS_PINNED_CHATS = 'glb.pinnedChats';

interface LightboxState {
  url: string;
  title: string;
  chatId: string;
  seq: number;
  mediaPath: string;
  fileName: string;
}

export function App() {
  const [locale, setLocale] = useState<Locale>(
    () => (localStorage.getItem(LS_LOCALE) as Locale) || 'zh-TW'
  );
  const [themeMode, setThemeMode] = useState<ThemeMode>(
    () => (localStorage.getItem(LS_THEME) as ThemeMode) || 'system'
  );
  const t = i18n[locale] ?? i18n['zh-TW'];

  useEffect(() => {
    localStorage.setItem(LS_LOCALE, locale);
  }, [locale]);

  useEffect(() => {
    localStorage.setItem(LS_THEME, themeMode);
    if (themeMode === 'system') {
      document.documentElement.removeAttribute('data-theme');
    } else {
      document.documentElement.setAttribute('data-theme', themeMode);
    }
  }, [themeMode]);

  const [tab, setTab] = useState<Tab>('overview');
  const [caps, setCaps] = useState<Capabilities | null>(null);
  const [status, setStatus] = useState<SystemStatus | null>(null);
  const [chats, setChats] = useState<ChatSummary[]>([]);

  const [selectedChatId, setSelectedChatId] = useState<string | null>(null);
  const [selectedChatInfo, setSelectedChatInfo] = useState<ChatInfo | null>(null);
  const [chatMessages, setChatMessages] = useState<MessageRecord[]>([]);
  const [highlightSeq, setHighlightSeq] = useState<number | null>(null);

  // "Who am I" perspective state (persisted in localStorage)
  const [defaultSelfName, setDefaultSelfName] = useState<string>(
    () => localStorage.getItem(LS_DEFAULT_SELF) ?? ''
  );
  const [chatSelfMap, setChatSelfMap] = useState<Record<string, string>>(() => {
    try {
      return JSON.parse(localStorage.getItem(LS_CHAT_SELF_MAP) ?? '{}');
    } catch {
      return {};
    }
  });

  // Media gallery & attachment state
  const [mediaItems, setMediaItems] = useState<MediaItem[]>([]);
  const [mediaFilterChatId, setMediaFilterChatId] = useState<string>('');
  const [attachTargetSeq, setAttachTargetSeq] = useState<number | undefined>(undefined);
  const [lightbox, setLightbox] = useState<LightboxState | null>(null);

  // Import state
  const [customTitle, setCustomTitle] = useState('');
  const [isDragging, setIsDragging] = useState(false);
  const [importing, setImporting] = useState(false);
  const [importResults, setImportResults] = useState<ImportResult[]>([]);
  const [errorBanner, setErrorBanner] = useState<string | null>(null);
  const [infoBanner, setInfoBanner] = useState<string | null>(null);

  // Search state
  const [searchQ, setSearchQ] = useState('');
  const [searchChatId, setSearchChatId] = useState('');
  const [searchType, setSearchType] = useState('');
  const [searchDateFrom, setSearchDateFrom] = useState('');
  const [searchDateTo, setSearchDateTo] = useState('');
  const [searchHits, setSearchHits] = useState<SearchHit[]>([]);
  const [searchedOnce, setSearchedOnce] = useState(false);

  // M2 Collector state
  const [collector, setCollector] = useState<CollectorStatus | null>(null);
  const [remoteChats, setRemoteChats] = useState<RemoteChatEntry[]>([]);
  const [loadingRemoteChats, setLoadingRemoteChats] = useState(false);
  const prevSyncAtRef = useRef<string | null>(null);
  const prevPhaseRef = useRef<string | null>(null);

  // M3 Autostart & Rule Pack & Server Auth state
  const [autostart, setAutostart] = useState<{ supported: boolean; enabled: boolean }>({
    supported: false,
    enabled: false,
  });
  const [rulePack, setRulePack] = useState<{
    rule_version: number;
    min_app_version?: string;
    target_extension_version: string;
  } | null>(null);
  const [ruleUrlInput, setRuleUrlInput] = useState('');
  const [updateMsg, setUpdateMsg] = useState<string | null>(null);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [authLocked, setAuthLocked] = useState(false);
  const [loginPassword, setLoginPassword] = useState('');
  const [loginError, setLoginError] = useState<string | null>(null);
  const [backupDirInput, setBackupDirInput] = useState('');
  const [showWizard, setShowWizard] = useState(false);
  const [wizardStep, setWizardStep] = useState<1 | 2 | 3 | 4>(1);
  const [chatFilter, setChatFilter] = useState('');
  const [pinnedChats, setPinnedChats] = useState<string[]>(() => {
    try {
      return JSON.parse(localStorage.getItem(LS_PINNED_CHATS) ?? '[]');
    } catch {
      return [];
    }
  });
  const [showCabinet, setShowCabinet] = useState(false);
  const [cabinetTab, setCabinetTab] = useState<'photos' | 'files' | 'links'>('photos');
  const [cabinetMedia, setCabinetMedia] = useState<MediaItem[]>([]);
  const [cabinetLinks, setCabinetLinks] = useState<ChatLinkItem[]>([]);
  const [integrityReport, setIntegrityReport] = useState<IntegrityReport | null>(null);
  const [verifyingIntegrity, setVerifyingIntegrity] = useState(false);

  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const mediaInputRef = useRef<HTMLInputElement | null>(null);
  const scrollContainerRef = useRef<HTMLDivElement | null>(null);

  const saveDefaultSelf = (name: string) => {
    setDefaultSelfName(name);
    localStorage.setItem(LS_DEFAULT_SELF, name);
  };

  const setSelfForChat = (chatId: string, name: string) => {
    const next = { ...chatSelfMap, [chatId]: name };
    setChatSelfMap(next);
    localStorage.setItem(LS_CHAT_SELF_MAP, JSON.stringify(next));
    // If user hasn't set a global default yet, adopt their first choice automatically!
    if (name && !defaultSelfName) {
      saveDefaultSelf(name);
    }
  };

  const activeSelfName = useMemo(() => {
    if (!selectedChatId) return defaultSelfName;
    if (selectedChatId in chatSelfMap) {
      return chatSelfMap[selectedChatId];
    }
    return defaultSelfName;
  }, [selectedChatId, chatSelfMap, defaultSelfName]);

  const availableDates = useMemo(() => {
    const seen = new Set<string>();
    const list: { date: string; firstSeq: number }[] = [];
    for (const m of chatMessages) {
      const d = m.timestamp.slice(0, 10);
      if (!seen.has(d)) {
        seen.add(d);
        list.push({ date: d, firstSeq: m.seq });
      }
    }
    return list;
  }, [chatMessages]);

  const refreshCoreData = useCallback(async () => {
    try {
      const [c, s, list] = await Promise.all([
        api.getCapabilities(),
        api.getStatus(),
        api.listChats(),
      ]);
      setCaps(c);
      setStatus(s);
      setBackupDirInput((prev) => prev || s.backup_dir);
      setChats(list);
      if (!localStorage.getItem(LS_ONBOARDED) && list.length === 0) {
        setShowWizard(true);
      }
      if (!selectedChatId && list.length > 0) {
        setSelectedChatId(list[0].chat_id);
      }
    } catch (err) {
      setErrorBanner(err instanceof Error ? err.message : String(err));
    }
  }, [selectedChatId]);

  useEffect(() => {
    const boot = async () => {
      if (!hasInjectedDesktopToken()) {
        try {
          const authInfo = await api.checkAuthRequired();
          if (authInfo.required && !sessionStorage.getItem('glb.serverToken')) {
            setAuthLocked(true);
            return;
          }
        } catch {
          // ignore
        }
      }
      void refreshCoreData();
      void api.getAutostart().then(setAutostart).catch(() => {});
      void api.getRulePackMeta().then(setRulePack).catch(() => {});
    };
    void boot();
  }, [refreshCoreData]);

  const handleServerUnlock = async (e: React.FormEvent) => {
    e.preventDefault();
    setLoginError(null);
    try {
      const { token } = await api.loginWithPassword(loginPassword);
      setServerSessionToken(token);
      setAuthLocked(false);
      setLoginPassword('');
      void refreshCoreData();
      void api.getRulePackMeta().then(setRulePack).catch(() => {});
    } catch (err) {
      setLoginError(err instanceof Error ? err.message : String(err));
    }
  };

  // Poll Collector status (fast 1.5s during login/sync, gentle 10s when idle)
  useEffect(() => {
    let cancelled = false;
    let timer: number | undefined;

    const poll = async () => {
      try {
        const st = await api.getCollectorStatus();
        if (cancelled) return;
        setCollector(st);

        if (st.account_name && !localStorage.getItem(LS_DEFAULT_SELF)) {
          saveDefaultSelf(st.account_name);
        }

        // When transitioning into logged_in, load remote chats automatically
        if (prevPhaseRef.current !== 'logged_in' && st.phase === 'logged_in') {
          const list = await api.listCollectorChats(false);
          if (!cancelled) setRemoteChats(list);
        }
        prevPhaseRef.current = st.phase;

        // When a backup sync completes, refresh backed-up chats & stats
        const finishedAt = st.last_sync?.finished_at ?? null;
        if (finishedAt && finishedAt !== prevSyncAtRef.current) {
          prevSyncAtRef.current = finishedAt;
          void refreshCoreData();
        }

        const fast =
          st.phase === 'provisioning' ||
          st.phase === 'waiting_for_qr' ||
          st.phase === 'waiting_for_pin' ||
          st.phase === 'syncing';
        timer = window.setTimeout(poll, fast ? 1500 : 10000);
      } catch {
        timer = window.setTimeout(poll, 8000);
      }
    };

    void poll();
    return () => {
      cancelled = true;
      if (timer) window.clearTimeout(timer);
    };
  }, [refreshCoreData]);

  const updateCollectorCfg = async (patch: Partial<CollectorConfig>) => {
    if (!collector) return;
    const merged: CollectorConfig = { ...collector.config, ...patch };
    try {
      const saved = await api.saveCollectorConfig(merged);
      setCollector((prev) => (prev ? { ...prev, config: saved } : prev));
      const updatedList = await api.listCollectorChats(false);
      setRemoteChats(updatedList);
    } catch (err) {
      setErrorBanner(err instanceof Error ? err.message : String(err));
    }
  };

  const handleToggleRemoteChat = async (title: string, checked: boolean) => {
    if (!collector) return;
    const cfg = collector.config;
    if (cfg.select_all_chats) {
      const excluded = new Set(cfg.excluded_chat_titles);
      if (checked) excluded.delete(title);
      else excluded.add(title);
      await updateCollectorCfg({ excluded_chat_titles: Array.from(excluded) });
    } else {
      const selected = new Set(cfg.selected_chat_titles);
      if (checked) selected.add(title);
      else selected.delete(title);
      await updateCollectorCfg({ selected_chat_titles: Array.from(selected) });
    }
  };

  const handleRefreshRemoteChats = async () => {
    setLoadingRemoteChats(true);
    try {
      const list = await api.listCollectorChats(true);
      setRemoteChats(list);
    } catch (err) {
      setErrorBanner(err instanceof Error ? err.message : String(err));
    } finally {
      setLoadingRemoteChats(false);
    }
  };

  const loadChatConversation = useCallback(
    async (chatId: string, aroundSeq?: number) => {
      try {
        const [info, msgs] = await Promise.all([
          api.getChat(chatId),
          api.getMessages(chatId, { aroundSeq, limit: 300 }),
        ]);
        setSelectedChatInfo(info);
        setChatMessages(msgs);
        // Auto-select sole member for 1-person personal memo/archive groups if unset
        if (
          info.members.length === 1 &&
          !(chatId in chatSelfMap) &&
          !defaultSelfName
        ) {
          saveDefaultSelf(info.members[0].display_name);
        }
        setTimeout(() => {
          if (aroundSeq) {
            const el = document.getElementById(`msg-seq-${aroundSeq}`);
            el?.scrollIntoView({ behavior: 'smooth', block: 'center' });
          } else if (scrollContainerRef.current) {
            scrollContainerRef.current.scrollTop =
              scrollContainerRef.current.scrollHeight;
          }
        }, 60);
      } catch (err) {
        setErrorBanner(err instanceof Error ? err.message : String(err));
      }
    },
    [chatSelfMap, defaultSelfName]
  );

  useEffect(() => {
    if (tab === 'chats' && selectedChatId) {
      void loadChatConversation(selectedChatId, highlightSeq ?? undefined);
    }
  }, [tab, selectedChatId, highlightSeq, loadChatConversation]);

  const loadMediaGallery = useCallback(async () => {
    try {
      const items = await api.listMedia(mediaFilterChatId || undefined);
      setMediaItems(items);
    } catch (err) {
      setErrorBanner(err instanceof Error ? err.message : String(err));
    }
  }, [mediaFilterChatId]);

  useEffect(() => {
    if (tab === 'media') {
      void loadMediaGallery();
    }
  }, [tab, loadMediaGallery]);

  const handleFilesImport = async (files: FileList | null) => {
    if (!files || files.length === 0) return;
    setImporting(true);
    setErrorBanner(null);
    const results: ImportResult[] = [];
    try {
      for (const file of Array.from(files)) {
        const text = await file.text();
        const titleOverride = files.length === 1 ? customTitle.trim() : '';
        const res = await api.importTxt(text, file.name, titleOverride);
        results.push(res);
      }
      setImportResults(results);
      setCustomTitle('');
      await refreshCoreData();
      if (results.length === 1) {
        setSelectedChatId(results[0].chat_id);
      }
    } catch (err) {
      setErrorBanner(err instanceof Error ? err.message : String(err));
    } finally {
      setImporting(false);
    }
  };

  const triggerAttachMedia = (targetSeq?: number) => {
    setAttachTargetSeq(targetSeq);
    if (mediaInputRef.current) {
      mediaInputRef.current.value = '';
      mediaInputRef.current.click();
    }
  };

  const handleMediaFilesSelected = async (files: FileList | null) => {
    if (!files || files.length === 0 || !selectedChatId) return;
    setErrorBanner(null);
    try {
      const list = Array.from(files);
      for (let i = 0; i < list.length; i++) {
        const seq = list.length === 1 ? attachTargetSeq : undefined;
        const updated = await api.attachMedia(selectedChatId, list[i], seq);
        setChatMessages((prev) =>
          prev.map((m) => (m.seq === updated.seq ? updated : m))
        );
      }
    } catch (err) {
      setErrorBanner(err instanceof Error ? err.message : String(err));
    } finally {
      setAttachTargetSeq(undefined);
    }
  };

  const handleLoadEarlier = async () => {
    if (!selectedChatId || chatMessages.length === 0) return;
    const earliestSeq = chatMessages[0].seq;
    if (earliestSeq <= 1) return;
    const older = await api.getMessages(selectedChatId, {
      beforeSeq: earliestSeq,
      limit: 200,
    });
    if (older.length > 0) {
      setChatMessages((prev) => [...older, ...prev]);
    }
  };

  const showSavedNotice = (savedPath: string) => {
    setInfoBanner(`${t.savedToDownloads}${savedPath}`);
    window.setTimeout(() => {
      setInfoBanner((cur) =>
        cur === `${t.savedToDownloads}${savedPath}` ? null : cur
      );
    }, 4500);
  };

  const triggerBrowserBlobDownload = (blob: Blob, filename: string) => {
    const blobUrl = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = blobUrl;
    a.download = filename;
    document.body.appendChild(a);
    a.click();
    a.remove();
    URL.revokeObjectURL(blobUrl);
  };

  const handleDownloadMedia = async (
    chatId: string,
    mediaPath: string,
    fileName: string
  ) => {
    setErrorBanner(null);
    try {
      const res = await api.saveMediaToDownloads(chatId, mediaPath, fileName);
      if (res.supported && res.saved_path) {
        showSavedNotice(res.saved_path);
        return;
      }
      // Browser / Server edition fallback: fetch as same-origin Blob without navigating
      const mediaUrl = buildMediaUrl(chatId, mediaPath);
      const fetched = await fetch(mediaUrl);
      if (!fetched.ok) throw new Error(`HTTP ${fetched.status}`);
      const blob = await fetched.blob();
      triggerBrowserBlobDownload(blob, fileName);
    } catch (err) {
      setErrorBanner(err instanceof Error ? err.message : String(err));
    }
  };

  const handleExportHtml = async (chatId: string) => {
    try {
      const { filename, html } = await api.exportHtml(
        chatId,
        activeSelfName || undefined
      );
      const saved = await api.saveTextToDownloads(filename, html);
      if (saved.supported && saved.saved_path) {
        showSavedNotice(saved.saved_path);
        return;
      }
      const blob = new Blob([html], { type: 'text/html;charset=utf-8' });
      triggerBrowserBlobDownload(blob, filename);
    } catch (err) {
      setErrorBanner(err instanceof Error ? err.message : String(err));
    }
  };

  const handleExportZip = async (chatId: string) => {
    setErrorBanner(null);
    try {
      const saved = await api.saveChatZipToDownloads(
        chatId,
        activeSelfName || undefined
      );
      if (saved.supported && saved.saved_path) {
        showSavedNotice(saved.saved_path);
        return;
      }
      const zipUrl = buildZipExportUrl(chatId, activeSelfName || undefined);
      const fetched = await fetch(zipUrl);
      if (!fetched.ok) throw new Error(`HTTP ${fetched.status}`);
      const blob = await fetched.blob();
      const safeTitle = (selectedChatInfo?.title ?? 'chat').replace(/[/\\:*?"<>|]/g, '_');
      triggerBrowserBlobDownload(blob, `${safeTitle}.zip`);
    } catch (err) {
      setErrorBanner(err instanceof Error ? err.message : String(err));
    }
  };

  const togglePinChat = (chatId: string, e: React.MouseEvent) => {
    e.stopPropagation();
    setPinnedChats((prev) => {
      const exists = prev.includes(chatId);
      const next = exists ? prev.filter((id) => id !== chatId) : [chatId, ...prev];
      localStorage.setItem(LS_PINNED_CHATS, JSON.stringify(next));
      return next;
    });
  };

  const filteredAndSortedChats = useMemo(() => {
    const q = chatFilter.trim().toLowerCase();
    const pinnedSet = new Set(pinnedChats);
    return chats
      .filter((c) => {
        if (!q) return true;
        return (
          c.title.toLowerCase().includes(q) ||
          (c.last_message_preview ?? '').toLowerCase().includes(q)
        );
      })
      .sort((a, b) => {
        const ap = pinnedSet.has(a.chat_id) ? 0 : 1;
        const bp = pinnedSet.has(b.chat_id) ? 0 : 1;
        return ap - bp;
      });
  }, [chats, chatFilter, pinnedChats]);

  useEffect(() => {
    if (tab === 'chats' && showCabinet && selectedChatId) {
      void Promise.all([
        api.listMedia(selectedChatId),
        api.getChatLinks(selectedChatId),
      ])
        .then(([mList, lList]) => {
          setCabinetMedia(mList);
          setCabinetLinks(lList);
        })
        .catch(() => {});
    }
  }, [tab, showCabinet, selectedChatId, chatMessages.length]);

  const handleVerifyIntegrity = async () => {
    setVerifyingIntegrity(true);
    setErrorBanner(null);
    try {
      const rep = await api.verifyIntegrity();
      setIntegrityReport(rep);
    } catch (err) {
      setErrorBanner(err instanceof Error ? err.message : String(err));
    } finally {
      setVerifyingIntegrity(false);
    }
  };

  const handleSearch = async (e?: React.FormEvent) => {
    e?.preventDefault();
    if (
      !searchQ.trim() &&
      !searchDateFrom &&
      !searchDateTo &&
      !searchType
    ) {
      return;
    }
    setErrorBanner(null);
    try {
      const hits = await api.search(
        searchQ,
        searchChatId,
        searchType,
        searchDateFrom,
        searchDateTo
      );
      setSearchHits(hits);
      setSearchedOnce(true);
    } catch (err) {
      setErrorBanner(err instanceof Error ? err.message : String(err));
    }
  };

  const jumpToMessage = (chatId: string, seq: number) => {
    setLightbox(null);
    setSelectedChatId(chatId);
    setHighlightSeq(seq);
    setTab('chats');
  };

  const handleRebuildIndex = async () => {
    try {
      await api.rebuildIndex();
      await refreshCoreData();
    } catch (err) {
      setErrorBanner(err instanceof Error ? err.message : String(err));
    }
  };

  const handleApplyBackupDir = async (dirOverride?: string) => {
    const target = (dirOverride ?? backupDirInput).trim();
    if (!target) return;
    setErrorBanner(null);
    try {
      const nextStatus = await api.setBackupDir(target);
      setStatus(nextStatus);
      setBackupDirInput(nextStatus.backup_dir);
      setSelectedChatId(null);
      const list = await api.listChats();
      setChats(list);
      if (list.length > 0) {
        setSelectedChatId(list[0].chat_id);
      }
      setInfoBanner(`${t.backupDirSwitched}${nextStatus.backup_dir}`);
    } catch (err) {
      setErrorBanner(err instanceof Error ? err.message : String(err));
    }
  };

  const handleBrowseFolder = async () => {
    setErrorBanner(null);
    try {
      const res = await api.pickFolder();
      if (res.supported && res.path) {
        setBackupDirInput(res.path);
        await handleApplyBackupDir(res.path);
      }
    } catch (err) {
      setErrorBanner(err instanceof Error ? err.message : String(err));
    }
  };

  const handleCheckUpdate = async () => {
    setCheckingUpdate(true);
    setUpdateMsg(null);
    try {
      const res = await api.checkAppUpdate();
      if (!res.configured) {
        setUpdateMsg(t.updaterNotConfigured);
      } else if (res.update_available && res.latest_version) {
        setUpdateMsg(`${t.updaterAvailablePrefix}${res.latest_version}`);
      } else {
        setUpdateMsg(t.updaterUpToDate);
      }
    } catch (err) {
      setErrorBanner(err instanceof Error ? err.message : String(err));
    } finally {
      setCheckingUpdate(false);
    }
  };

  const handlePauseMode = async (mode: '1h' | 'tomorrow' | 'indefinite' | 'resume') => {
    setErrorBanner(null);
    try {
      const next = await api.pauseCollector(mode);
      setCollector(next);
    } catch (err) {
      setErrorBanner(err instanceof Error ? err.message : String(err));
    }
  };

  const finishWizard = (nextTab?: Tab, startLogin?: boolean) => {
    localStorage.setItem(LS_ONBOARDED, '1');
    setShowWizard(false);
    if (nextTab) setTab(nextTab);
    if (startLogin) {
      void api.startCollectorLogin().then(setCollector);
    }
  };

  const handleDownloadDiagnostics = async () => {
    try {
      const diag = await api.getDiagnostics();
      const json = JSON.stringify(diag, null, 2);
      const filename = `glb-diagnostics-${Date.now()}.json`;
      const saved = await api.saveTextToDownloads(filename, json);
      if (saved.supported && saved.saved_path) {
        showSavedNotice(saved.saved_path);
        return;
      }
      const blob = new Blob([json], { type: 'application/json' });
      triggerBrowserBlobDownload(blob, filename);
    } catch (err) {
      setErrorBanner(err instanceof Error ? err.message : String(err));
    }
  };

  const renderImportWidget = () => (
    <div className="card">
      <h3 style={{ marginTop: 0, marginBottom: 6 }}>{t.quickImportTitle}</h3>
      <p style={{ color: 'var(--text-muted)', fontSize: 13, marginTop: 0 }}>
        {t.quickImportDesc}
      </p>
      <div style={{ marginBottom: 12 }}>
        <input
          className="input"
          style={{ width: '100%' }}
          value={customTitle}
          onChange={(e) => setCustomTitle(e.target.value)}
          placeholder={t.optionalTitlePlaceholder}
        />
      </div>
      <div
        className={`dropzone ${isDragging ? 'dragging' : ''}`}
        onDragOver={(e) => {
          e.preventDefault();
          setIsDragging(true);
        }}
        onDragLeave={() => setIsDragging(false)}
        onDrop={(e) => {
          e.preventDefault();
          setIsDragging(false);
          void handleFilesImport(e.dataTransfer.files);
        }}
        onClick={() => fileInputRef.current?.click()}
      >
        <FileUp size={28} style={{ color: 'var(--accent)', marginBottom: 8 }} />
        <div style={{ fontWeight: 600, fontSize: 14 }}>
          {importing ? t.importing : t.dropzonePrompt}
        </div>
        <input
          ref={fileInputRef}
          type="file"
          accept=".txt,text/plain"
          multiple
          style={{ display: 'none' }}
          onChange={(e) => void handleFilesImport(e.target.files)}
        />
      </div>

      {importResults.length > 0 && (
        <div style={{ marginTop: 16 }}>
          {importResults.map((r) => (
            <div
              key={r.chat_id + r.parsed_count}
              style={{
                padding: '10px 14px',
                borderRadius: 10,
                background: 'rgba(6, 199, 85, 0.1)',
                marginBottom: 8,
                display: 'flex',
                justifyContent: 'space-between',
                alignItems: 'center',
                fontSize: 13,
              }}
            >
              <div>
                <strong>{r.chat_title}</strong> — {t.parsedLabel} {r.parsed_count} ·{' '}
                {t.appendedLabel} <strong>{r.appended_count}</strong> · {t.dupLabel}{' '}
                {r.duplicate_count}
              </div>
              <button
                className="btn btn-sm"
                onClick={() => {
                  setSelectedChatId(r.chat_id);
                  setHighlightSeq(null);
                  setTab('chats');
                }}
              >
                {t.navChats} →
              </button>
            </div>
          ))}
        </div>
      )}
    </div>
  );

  if (authLocked) {
    return (
      <div
        style={{
          height: '100vh',
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'center',
          padding: 20,
        }}
      >
        <form
          className="card"
          style={{ width: '100%', maxWidth: 380 }}
          onSubmit={(e) => void handleServerUnlock(e)}
        >
          <div style={{ display: 'flex', alignItems: 'center', gap: 10, marginBottom: 12 }}>
            <Snowflake size={22} color="#38bdf8" />
            <h2 style={{ margin: 0, fontSize: 18 }}>{t.serverLoginTitle}</h2>
          </div>
          <p style={{ fontSize: 13, color: 'var(--text-muted)', marginTop: 0 }}>
            {t.serverLoginPrompt}
          </p>
          <input
            type="password"
            className="input"
            style={{ width: '100%', marginBottom: 12 }}
            value={loginPassword}
            onChange={(e) => setLoginPassword(e.target.value)}
            autoFocus
          />
          {loginError && (
            <div style={{ color: '#ef4444', fontSize: 13, marginBottom: 10 }}>
              {loginError}
            </div>
          )}
          <button
            type="submit"
            className="btn btn-primary"
            style={{ width: '100%', justifyContent: 'center' }}
          >
            {t.serverLoginBtn}
          </button>
        </form>
      </div>
    );
  }

  return (
    <div className="layout">
      <aside className="sidebar">
        <div className="brand">
          <Snowflake size={20} color="#38bdf8" />
          <span>Glacier</span>
          <span className="brand-badge">GLB</span>
        </div>

        <button
          className={`nav-btn ${tab === 'overview' ? 'active' : ''}`}
          onClick={() => setTab('overview')}
        >
          <LayoutDashboard size={17} />
          {t.navOverview}
        </button>
        <button
          className={`nav-btn ${tab === 'auto' ? 'active' : ''}`}
          onClick={() => setTab('auto')}
        >
          <QrCode size={17} />
          {t.navAutoBackup}
          {collector?.phase === 'logged_in' && (
            <span className="status-dot online" title="Connected" />
          )}
          {(collector?.phase === 'syncing' ||
            collector?.phase === 'provisioning' ||
            collector?.phase === 'waiting_for_qr' ||
            collector?.phase === 'waiting_for_pin') && (
            <span className="status-dot busy" title={collector.phase} />
          )}
          {collector?.phase === 'session_expired' && (
            <span className="status-dot warn" title="Session expired" />
          )}
        </button>
        <button
          className={`nav-btn ${tab === 'chats' ? 'active' : ''}`}
          onClick={() => {
            setHighlightSeq(null);
            setTab('chats');
          }}
        >
          <MessageSquare size={17} />
          {t.navChats}
        </button>
        <button
          className={`nav-btn ${tab === 'media' ? 'active' : ''}`}
          onClick={() => setTab('media')}
        >
          <ImageIcon size={17} />
          {t.navMedia}
        </button>
        <button
          className={`nav-btn ${tab === 'search' ? 'active' : ''}`}
          onClick={() => setTab('search')}
        >
          <Search size={17} />
          {t.navSearch}
        </button>
        <button
          className={`nav-btn ${tab === 'import' ? 'active' : ''}`}
          onClick={() => setTab('import')}
        >
          <FileUp size={17} />
          {t.navImport}
        </button>
        <button
          className={`nav-btn ${tab === 'settings' ? 'active' : ''}`}
          onClick={() => setTab('settings')}
        >
          <Settings size={17} />
          {t.navSettings}
        </button>

        <div className="sidebar-footer">
          <div>
            {caps?.edition === 'server' ? t.editionServer : t.editionDesktop}
          </div>
          <div>v{caps?.version ?? '0.1.0'}</div>
        </div>
      </aside>

      <main className="content">
        {infoBanner && (
          <div
            style={{
              background: '#dcfce7',
              color: '#166534',
              padding: '10px 20px',
              fontSize: 13,
              display: 'flex',
              justifyContent: 'space-between',
            }}
          >
            <span>{infoBanner}</span>
            <button
              style={{
                border: 'none',
                background: 'transparent',
                cursor: 'pointer',
                fontWeight: 700,
              }}
              onClick={() => setInfoBanner(null)}
            >
              ✕
            </button>
          </div>
        )}

        {errorBanner && (
          <div
            style={{
              background: '#fee2e2',
              color: '#991b1b',
              padding: '10px 20px',
              fontSize: 13,
              display: 'flex',
              justifyContent: 'space-between',
            }}
          >
            <span>{errorBanner}</span>
            <button
              style={{
                border: 'none',
                background: 'transparent',
                cursor: 'pointer',
                fontWeight: 700,
              }}
              onClick={() => setErrorBanner(null)}
            >
              ✕
            </button>
          </div>
        )}

        {tab === 'overview' && (
          <div className="page-wrap">
            <h1 className="page-title">{t.navOverview}</h1>
            <div className="stats-grid">
              <div className="card">
                <div className="stat-label">{t.statChats}</div>
                <div className="stat-value">{status?.chat_count ?? 0}</div>
              </div>
              <div className="card">
                <div className="stat-label">{t.statMessages}</div>
                <div className="stat-value">
                  {(status?.message_count ?? 0).toLocaleString()}
                </div>
              </div>
              <div className="card">
                <div className="stat-label">{t.statStorage}</div>
                <div className="stat-path">{status?.backup_dir ?? '...'}</div>
                {status?.free_disk_bytes != null && (
                  <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 6 }}>
                    {t.freeSpaceLabel}
                    {formatBytes(status.free_disk_bytes)}
                  </div>
                )}
              </div>
            </div>

            {/* M2 Auto-Backup quick status banner */}
            <div
              className="card"
              style={{
                marginBottom: 20,
                display: 'flex',
                flexWrap: 'wrap',
                alignItems: 'center',
                justifyContent: 'space-between',
                gap: 12,
              }}
            >
              <div>
                <div style={{ fontWeight: 700, fontSize: 15, marginBottom: 4 }}>
                  {t.autoTitle}
                </div>
                <div style={{ fontSize: 13, color: 'var(--text-muted)' }}>
                  {collector?.phase === 'logged_in'
                    ? `${t.connectedAs}：${collector.account_name ?? 'LINE'}${
                        collector.last_sync
                          ? ` · ${t.lastSyncLabel} ${formatTimestamp(
                              collector.last_sync.finished_at
                            )} (+${collector.last_sync.messages_appended})`
                          : ''
                      }`
                    : collector?.phase === 'syncing'
                    ? `${t.syncingMsg} ${collector.current_sync_chat ?? '...'}`
                    : collector?.phase === 'session_expired'
                    ? t.sessionExpiredMsg
                    : t.autoDesc}
                </div>
              </div>
              <div style={{ display: 'flex', gap: 8 }}>
                {collector?.phase === 'logged_in' && (
                  <button
                    className="btn btn-primary"
                    onClick={() => void api.triggerCollectorSync().then(setCollector)}
                  >
                    <RefreshCw size={14} />
                    {t.syncNowBtn}
                  </button>
                )}
                <button className="btn" onClick={() => setTab('auto')}>
                  {t.navAutoBackup} →
                </button>
              </div>
            </div>

            {renderImportWidget()}
          </div>
        )}

        {tab === 'auto' && (
          <div className="page-wrap">
            <h1 className="page-title">{t.autoTitle}</h1>

            {collector?.error_message && (
              <div
                className="card"
                style={{
                  marginBottom: 16,
                  borderColor: '#f59e0b',
                  background: 'rgba(245, 158, 11, 0.1)',
                  fontSize: 13,
                }}
              >
                {collector.error_message}
              </div>
            )}

            {collector && collector.gaps.length > 0 && (
              <div
                className="card"
                style={{
                  marginBottom: 16,
                  borderColor: '#f59e0b',
                  background: 'rgba(245, 158, 11, 0.08)',
                  fontSize: 13,
                }}
              >
                <div style={{ fontWeight: 700, marginBottom: 6 }}>{t.gapWarningTitle}</div>
                {collector.gaps.slice(-3).map((g) => (
                  <div key={g.detected_at} style={{ color: 'var(--text-muted)', marginTop: 2 }}>
                    • {formatTimestamp(g.detected_at)} →{' '}
                    {g.resumed_at ? formatTimestamp(g.resumed_at) : t.gapOngoing}
                  </div>
                ))}
              </div>
            )}

            {/* Not logged in / Login flow */}
            {(!collector ||
              collector.phase === 'stopped' ||
              collector.phase === 'session_expired' ||
              collector.phase === 'error' ||
              collector.phase === 'provisioning' ||
              collector.phase === 'waiting_for_qr' ||
              collector.phase === 'waiting_for_pin') && (
              <div className="card" style={{ marginBottom: 18 }}>
                <p style={{ marginTop: 0, fontSize: 14, color: 'var(--text-muted)' }}>
                  {t.autoDesc}
                </p>

                {(collector?.phase === 'stopped' ||
                  collector?.phase === 'session_expired' ||
                  collector?.phase === 'error') && (
                  <>
                    <label
                      style={{
                        display: 'flex',
                        alignItems: 'flex-start',
                        gap: 10,
                        fontSize: 13,
                        padding: '12px 14px',
                        borderRadius: 10,
                        background: 'var(--bg-hover)',
                        marginBottom: 16,
                        cursor: 'pointer',
                      }}
                    >
                      <input
                        type="checkbox"
                        checked={collector.config.agreed_terms}
                        onChange={(e) =>
                          void updateCollectorCfg({ agreed_terms: e.target.checked })
                        }
                        style={{ marginTop: 3 }}
                      />
                      <span>{t.termsNotice}</span>
                    </label>

                    <button
                      className="btn btn-primary"
                      disabled={!collector.config.agreed_terms}
                      style={{
                        opacity: collector.config.agreed_terms ? 1 : 0.5,
                      }}
                      onClick={() =>
                        void api.startCollectorLogin().then(setCollector)
                      }
                    >
                      <QrCode size={16} />
                      {t.startQrBtn}
                    </button>
                  </>
                )}

                {collector?.phase === 'provisioning' && (
                  <div style={{ padding: '20px 0', fontSize: 14, fontWeight: 600 }}>
                    {t.provisioningMsg}
                  </div>
                )}

                {collector?.phase === 'waiting_for_qr' && (
                  <div style={{ textAlign: 'center', padding: '12px 0' }}>
                    <h3 style={{ marginTop: 0 }}>{t.scanQrTitle}</h3>
                    {collector.qr_data_url ? (
                      <div className="qr-box">
                        <img src={collector.qr_data_url} alt="LINE Login QR" />
                      </div>
                    ) : (
                      <div style={{ padding: 24 }}>{t.provisioningMsg}</div>
                    )}
                    <p
                      style={{
                        fontSize: 13,
                        color: 'var(--text-muted)',
                        maxWidth: 460,
                        margin: '14px auto',
                      }}
                    >
                      {t.scanQrHint}
                    </p>
                    <button
                      className="btn"
                      onClick={() =>
                        void api.stopCollectorLogout().then(setCollector)
                      }
                    >
                      {t.cancelLoginBtn}
                    </button>
                  </div>
                )}

                {collector?.phase === 'waiting_for_pin' && (
                  <div style={{ textAlign: 'center', padding: '20px 0' }}>
                    <h3 style={{ marginTop: 0 }}>{t.pinTitle}</h3>
                    <div className="pin-display">{collector.pin_code}</div>
                    <div style={{ marginTop: 18 }}>
                      <button
                        className="btn"
                        onClick={() =>
                          void api.stopCollectorLogout().then(setCollector)
                        }
                      >
                        {t.cancelLoginBtn}
                      </button>
                    </div>
                  </div>
                )}
              </div>
            )}

            {/* Logged in / Syncing dashboard */}
            {(collector?.phase === 'logged_in' || collector?.phase === 'syncing') && (
              <>
                <div
                  className="card"
                  style={{
                    marginBottom: 16,
                    display: 'flex',
                    flexWrap: 'wrap',
                    alignItems: 'center',
                    justifyContent: 'space-between',
                    gap: 12,
                  }}
                >
                  <div>
                    <div style={{ fontSize: 13, color: 'var(--text-muted)' }}>
                      {t.connectedAs}
                    </div>
                    <div style={{ fontSize: 18, fontWeight: 700 }}>
                      🟢 {collector.account_name ?? 'LINE'}
                    </div>
                    {collector.phase === 'syncing' && (
                      <div
                        style={{
                          fontSize: 13,
                          color: 'var(--accent)',
                          marginTop: 4,
                          fontWeight: 600,
                        }}
                      >
                        {t.syncingMsg} {collector.current_sync_chat ?? '...'}
                      </div>
                    )}
                    {collector.last_sync && collector.phase !== 'syncing' && (
                      <div
                        style={{
                          fontSize: 12,
                          color: 'var(--text-muted)',
                          marginTop: 4,
                        }}
                      >
                        {t.lastSyncLabel}：{formatTimestamp(collector.last_sync.finished_at)}（
                        {collector.last_sync.chats_synced} chats · +
                        {collector.last_sync.messages_appended} msgs · +
                        {collector.last_sync.images_saved} media
                        {(collector.last_sync.chats_skipped_unchanged ?? 0) > 0 &&
                          ` · ⚡ ${collector.last_sync.chats_skipped_unchanged} ${t.syncSkippedLabel}`}
                        {(collector.last_sync.chats_deferred_unread ?? 0) > 0 &&
                          ` · 🔴 ${collector.last_sync.chats_deferred_unread} ${t.syncDeferredUnreadLabel}`}
                        {(collector.last_sync.unsent_detected ?? 0) > 0 &&
                          ` · ⚠️ ${collector.last_sync.unsent_detected} ${t.syncUnsentCaughtLabel}`}
                        ）
                      </div>
                    )}
                  </div>

                  <div style={{ display: 'flex', gap: 8 }}>
                    <button
                      className="btn btn-primary"
                      disabled={collector.phase === 'syncing'}
                      onClick={() =>
                        void api.triggerCollectorSync().then(setCollector)
                      }
                    >
                      <RefreshCw size={15} />
                      {t.syncNowBtn}
                    </button>
                    <button
                      className="btn"
                      disabled={collector.phase === 'syncing'}
                      onClick={() =>
                        void api.stopCollectorLogout().then(setCollector)
                      }
                    >
                      {t.logoutBtn}
                    </button>
                  </div>
                </div>

                {/* Schedule settings */}
                <div className="card" style={{ marginBottom: 16 }}>
                  <h3 style={{ marginTop: 0, marginBottom: 12 }}>
                    {t.scheduleTitle}
                  </h3>
                  <div
                    style={{
                      display: 'flex',
                      flexWrap: 'wrap',
                      alignItems: 'center',
                      gap: 16,
                    }}
                  >
                    <label
                      style={{
                        display: 'flex',
                        alignItems: 'center',
                        gap: 8,
                        fontSize: 14,
                        cursor: 'pointer',
                      }}
                    >
                      <input
                        type="checkbox"
                        checked={collector.config.schedule_enabled}
                        onChange={(e) =>
                          void updateCollectorCfg({
                            schedule_enabled: e.target.checked,
                          })
                        }
                      />
                      <span>{t.scheduleEnable}</span>
                    </label>

                    <select
                      className="select"
                      value={collector.config.interval_minutes}
                      onChange={(e) =>
                        void updateCollectorCfg({
                          interval_minutes: Number(e.target.value),
                        })
                      }
                    >
                      <option value={15}>{t.interval15}</option>
                      <option value={30}>{t.interval30}</option>
                      <option value={60}>{t.interval60}</option>
                    </select>
                  </div>

                  <div style={{ marginTop: 12 }}>
                    <label
                      style={{
                        display: 'flex',
                        alignItems: 'center',
                        gap: 8,
                        fontSize: 14,
                        cursor: 'pointer',
                      }}
                    >
                      <input
                        type="checkbox"
                        checked={collector.config.auto_download_media}
                        onChange={(e) =>
                          void updateCollectorCfg({
                            auto_download_media: e.target.checked,
                          })
                        }
                      />
                      <span>{t.autoDownloadMedia}</span>
                    </label>
                  </div>

                  <div style={{ marginTop: 10 }}>
                    <label
                      style={{
                        display: 'flex',
                        alignItems: 'center',
                        gap: 8,
                        fontSize: 14,
                        cursor: 'pointer',
                      }}
                    >
                      <input
                        type="checkbox"
                        checked={Boolean(collector.config.preserve_unread_badge)}
                        onChange={(e) =>
                          void updateCollectorCfg({
                            preserve_unread_badge: e.target.checked,
                          })
                        }
                      />
                      <span>{t.preserveUnreadBadge}</span>
                    </label>
                  </div>

                  <div
                    style={{
                      marginTop: 14,
                      paddingTop: 12,
                      borderTop: '1px solid var(--border)',
                      display: 'flex',
                      flexWrap: 'wrap',
                      alignItems: 'center',
                      gap: 8,
                      fontSize: 13,
                    }}
                  >
                    <span style={{ color: 'var(--text-muted)' }}>{t.pauseLabel}</span>
                    <button
                      type="button"
                      className="btn btn-sm"
                      onClick={() => void handlePauseMode('1h')}
                    >
                      {t.pause1hBtn}
                    </button>
                    <button
                      type="button"
                      className="btn btn-sm"
                      onClick={() => void handlePauseMode('tomorrow')}
                    >
                      {t.pauseTomorrowBtn}
                    </button>
                    {collector.config.paused_until && (
                      <button
                        type="button"
                        className="btn btn-sm btn-primary"
                        onClick={() => void handlePauseMode('resume')}
                      >
                        {t.pauseResumeBtn}
                      </button>
                    )}
                    {collector.config.paused_until && (
                      <span style={{ color: '#f59e0b', fontWeight: 600 }}>
                        {t.pausedBannerPrefix}
                        {formatTimestamp(collector.config.paused_until)}
                      </span>
                    )}
                  </div>
                </div>

                {/* Remote Chat Room Selector */}
                <div className="card" style={{ padding: 0, overflow: 'hidden' }}>
                  <div
                    style={{
                      padding: '16px 20px',
                      borderBottom: '1px solid var(--border)',
                      display: 'flex',
                      flexWrap: 'wrap',
                      justifyContent: 'space-between',
                      alignItems: 'center',
                      gap: 12,
                    }}
                  >
                    <div>
                      <h3 style={{ margin: 0 }}>{t.remoteChatsTitle}</h3>
                      <label
                        style={{
                          display: 'inline-flex',
                          alignItems: 'center',
                          gap: 7,
                          fontSize: 13,
                          color: 'var(--text-muted)',
                          marginTop: 6,
                          cursor: 'pointer',
                        }}
                      >
                        <input
                          type="checkbox"
                          checked={collector.config.select_all_chats}
                          onChange={(e) =>
                            void updateCollectorCfg({
                              select_all_chats: e.target.checked,
                              excluded_chat_titles: [],
                              selected_chat_titles: e.target.checked
                                ? []
                                : remoteChats.map((c) => c.title),
                            })
                          }
                        />
                        <span>{t.selectAllChats}</span>
                      </label>
                    </div>

                    <button
                      className="btn"
                      disabled={loadingRemoteChats || collector.phase === 'syncing'}
                      onClick={() => void handleRefreshRemoteChats()}
                    >
                      <RefreshCw size={14} />
                      {t.refreshRemoteChats}
                    </button>
                  </div>

                  <div>
                    {remoteChats.map((rc) => (
                      <label key={rc.title} className="remote-chat-row">
                        <input
                          type="checkbox"
                          checked={rc.selected}
                          onChange={(e) =>
                            void handleToggleRemoteChat(rc.title, e.target.checked)
                          }
                        />
                        <div style={{ flex: 1, minWidth: 0 }}>
                          <div
                            style={{
                              fontWeight: 600,
                              fontSize: 14,
                              display: 'flex',
                              alignItems: 'center',
                              gap: 8,
                            }}
                          >
                            <span>{rc.title}</span>
                            {rc.unread_count > 0 && (
                              <span
                                style={{
                                  fontSize: 11,
                                  padding: '1px 7px',
                                  borderRadius: 999,
                                  background: 'var(--accent-line)',
                                  color: '#ffffff',
                                }}
                              >
                                {rc.unread_count}
                              </span>
                            )}
                          </div>
                          <div
                            style={{
                              fontSize: 12,
                              color: 'var(--text-muted)',
                              overflow: 'hidden',
                              textOverflow: 'ellipsis',
                              whiteSpace: 'nowrap',
                            }}
                          >
                            {rc.preview}
                          </div>
                        </div>
                        <span
                          style={{
                            fontSize: 12,
                            color: 'var(--text-muted)',
                            flexShrink: 0,
                          }}
                        >
                          {rc.date_label}
                        </span>
                      </label>
                    ))}
                  </div>
                </div>
              </>
            )}
          </div>
        )}

        {tab === 'import' && (
          <div className="page-wrap">
            <h1 className="page-title">{t.navImport}</h1>
            {renderImportWidget()}
          </div>
        )}

        {tab === 'chats' && (
          <div className="chats-shell">
            <div className="chat-list-pane">
              <div className="chat-list-header">
                <div style={{ marginBottom: 8 }}>
                  {t.navChats} ({filteredAndSortedChats.length}/{chats.length})
                </div>
                <input
                  className="input"
                  style={{ width: '100%', padding: '6px 10px', fontSize: 12 }}
                  value={chatFilter}
                  onChange={(e) => setChatFilter(e.target.value)}
                  placeholder={t.chatFilterPlaceholder}
                />
              </div>
              <div className="chat-list-scroll">
                {filteredAndSortedChats.length === 0 ? (
                  <div
                    style={{
                      padding: 20,
                      fontSize: 13,
                      color: 'var(--text-muted)',
                    }}
                  >
                    {chats.length === 0 ? t.noChatsYet : t.noSearchResults}
                  </div>
                ) : (
                  filteredAndSortedChats.map((c) => {
                    const isPinned = pinnedChats.includes(c.chat_id);
                    return (
                      <div
                        key={c.chat_id}
                        className={`chat-item ${
                          selectedChatId === c.chat_id ? 'selected' : ''
                        }`}
                        onClick={() => {
                          setHighlightSeq(null);
                          setSelectedChatId(c.chat_id);
                        }}
                      >
                        <div className="chat-item-top">
                          <span
                            className="chat-item-title"
                            style={{ display: 'flex', alignItems: 'center', gap: 5 }}
                          >
                            {isPinned && (
                              <Pin size={12} style={{ color: 'var(--accent)', flexShrink: 0 }} />
                            )}
                            <span style={{ overflow: 'hidden', textOverflow: 'ellipsis' }}>
                              {c.title}
                            </span>
                          </span>
                          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                            <span className="chat-item-count">
                              {c.message_count.toLocaleString()}
                            </span>
                            <button
                              type="button"
                              title={t.pinChatTitle}
                              onClick={(e) => togglePinChat(c.chat_id, e)}
                              style={{
                                border: 'none',
                                background: 'transparent',
                                cursor: 'pointer',
                                padding: 2,
                                color: isPinned ? 'var(--accent)' : 'var(--text-muted)',
                                opacity: isPinned ? 1 : 0.45,
                              }}
                            >
                              <Pin size={12} />
                            </button>
                          </span>
                        </div>
                        <div className="chat-item-preview">
                          {c.last_message_preview ?? ''}
                        </div>
                      </div>
                    );
                  })
                )}
              </div>
            </div>

            <div className="chat-view-pane">
              {selectedChatInfo ? (
                <>
                  <div className="chat-view-header">
                    <div>
                      <div style={{ fontWeight: 700, fontSize: 16 }}>
                        {selectedChatInfo.title}
                      </div>
                      <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>
                        {selectedChatInfo.members.length} {t.membersUnit}
                      </div>
                    </div>

                    <div className="chat-toolbar">
                      {/* Self perspective selector */}
                      <div
                        style={{
                          display: 'inline-flex',
                          alignItems: 'center',
                          gap: 5,
                          fontSize: 12,
                          color: 'var(--text-muted)',
                        }}
                      >
                        <UserCheck size={14} />
                        <span>{t.selfPerspective}</span>
                        <select
                          className="select"
                          value={activeSelfName}
                          onChange={(e) =>
                            setSelfForChat(selectedChatInfo.chat_id, e.target.value)
                          }
                        >
                          <option value="">{t.selfUnset}</option>
                          {selectedChatInfo.members.map((m) => (
                            <option key={m.id} value={m.display_name}>
                              {m.display_name}
                            </option>
                          ))}
                        </select>
                      </div>

                      {/* Date quick-jump */}
                      {availableDates.length > 1 && (
                        <select
                          className="select"
                          defaultValue=""
                          onChange={(e) => {
                            const seq = Number(e.target.value);
                            if (seq) {
                              document
                                .getElementById(`msg-seq-${seq}`)
                                ?.scrollIntoView({ behavior: 'smooth', block: 'start' });
                            }
                            e.target.value = '';
                          }}
                        >
                          <option value="" disabled>
                            {t.jumpToDate}
                          </option>
                          {availableDates.map((d) => (
                            <option key={d.date} value={d.firstSeq}>
                              {d.date}
                            </option>
                          ))}
                        </select>
                      )}

                      <button
                        className="btn"
                        onClick={() => triggerAttachMedia(undefined)}
                      >
                        <Paperclip size={14} />
                        {t.batchAttachMedia}
                      </button>

                      <button
                        className="btn"
                        onClick={() => void handleExportHtml(selectedChatInfo.chat_id)}
                      >
                        <Download size={14} />
                        {t.exportHtml}
                      </button>

                      <button
                        className="btn"
                        onClick={() => void handleExportZip(selectedChatInfo.chat_id)}
                      >
                        <Archive size={14} />
                        {t.exportZip}
                      </button>

                      <button
                        type="button"
                        className={`btn ${showCabinet ? 'btn-primary' : ''}`}
                        onClick={() => setShowCabinet((v) => !v)}
                      >
                        <PanelRight size={14} />
                        {t.cabinetBtn}
                      </button>
                    </div>
                  </div>

                  {collector && collector.gaps.length > 0 && (
                    <div
                      style={{
                        padding: '6px 18px',
                        fontSize: 12,
                        background: 'rgba(245, 158, 11, 0.12)',
                        color: '#fbbf24',
                        borderBottom: '1px solid var(--border)',
                      }}
                    >
                      {t.gapWarningTitle}{' '}
                      {formatTimestamp(collector.gaps[collector.gaps.length - 1].detected_at)} →{' '}
                      {collector.gaps[collector.gaps.length - 1].resumed_at
                        ? formatTimestamp(
                            collector.gaps[collector.gaps.length - 1].resumed_at!
                          )
                        : t.gapOngoing}
                    </div>
                  )}

                  <input
                    ref={mediaInputRef}
                    type="file"
                    multiple={attachTargetSeq === undefined}
                    style={{ display: 'none' }}
                    onChange={(e) => void handleMediaFilesSelected(e.target.files)}
                  />

                  <div style={{ flex: 1, display: 'flex', overflow: 'hidden' }}>
                    <div className="chat-messages-scroll" ref={scrollContainerRef}>
                      {chatMessages.length > 0 && chatMessages[0].seq > 1 && (
                        <div style={{ textAlign: 'center', marginBottom: 14 }}>
                          <button className="btn" onClick={() => void handleLoadEarlier()}>
                            {t.loadEarlier}
                          </button>
                        </div>
                      )}

                      {renderMessageList({
                        messages: chatMessages,
                        highlightSeq,
                        selfName: activeSelfName,
                        attachLabel: t.attachOriginal,
                        downloadLabel: t.downloadOriginal,
                        unsentLabel: t.unsentBadge,
                        onAttachSeq: (seq) => triggerAttachMedia(seq),
                        onOpenLightbox: setLightbox,
                        onDownloadMedia: handleDownloadMedia,
                      })}
                    </div>

                    {showCabinet && (
                      <aside className="cabinet-drawer">
                        <div className="cabinet-tabs">
                          <button
                            type="button"
                            className={`cabinet-tab-btn ${cabinetTab === 'photos' ? 'active' : ''}`}
                            onClick={() => setCabinetTab('photos')}
                          >
                            {t.cabinetPhotosTab}
                          </button>
                          <button
                            type="button"
                            className={`cabinet-tab-btn ${cabinetTab === 'files' ? 'active' : ''}`}
                            onClick={() => setCabinetTab('files')}
                          >
                            {t.cabinetFilesTab}
                          </button>
                          <button
                            type="button"
                            className={`cabinet-tab-btn ${cabinetTab === 'links' ? 'active' : ''}`}
                            onClick={() => setCabinetTab('links')}
                          >
                            {t.cabinetLinksTab} ({cabinetLinks.length})
                          </button>
                        </div>

                        <div style={{ flex: 1, overflowY: 'auto', padding: 12 }}>
                          {cabinetTab === 'photos' && (() => {
                            const photos = cabinetMedia.filter(
                              (m) =>
                                m.type === 'image' ||
                                m.type === 'gif' ||
                                m.type === 'sticker' ||
                                m.type === 'video' ||
                                (m.media.mime ?? '').startsWith('image/')
                            );
                            if (photos.length === 0) {
                              return (
                                <div style={{ fontSize: 13, color: 'var(--text-muted)', textAlign: 'center', padding: 24 }}>
                                  {t.cabinetEmpty}
                                </div>
                              );
                            }
                            return (
                              <div
                                style={{
                                  display: 'grid',
                                  gridTemplateColumns: 'repeat(2, 1fr)',
                                  gap: 8,
                                }}
                              >
                                {photos.map((item) => {
                                  const url = buildMediaUrl(item.chat_id, item.media.path);
                                  const fname =
                                    item.media.path.split('/').pop() ?? item.media.path;
                                  return (
                                    <div
                                      key={`${item.seq}-${item.media.path}`}
                                      style={{
                                        borderRadius: 8,
                                        overflow: 'hidden',
                                        border: '1px solid var(--border)',
                                        cursor: 'pointer',
                                        aspectRatio: '1 / 1',
                                        background: 'var(--bg-hover)',
                                      }}
                                      onClick={() =>
                                        setLightbox({
                                          url,
                                          title: `${item.sender.display_name} · #${item.seq}`,
                                          chatId: item.chat_id,
                                          seq: item.seq,
                                          mediaPath: item.media.path,
                                          fileName: fname,
                                        })
                                      }
                                    >
                                      <img
                                        src={url}
                                        alt={fname}
                                        loading="lazy"
                                        style={{
                                          width: '100%',
                                          height: '100%',
                                          objectFit: 'cover',
                                        }}
                                      />
                                    </div>
                                  );
                                })}
                              </div>
                            );
                          })()}

                          {cabinetTab === 'files' && (() => {
                            const files = cabinetMedia.filter(
                              (m) => m.type === 'file' || m.type === 'audio'
                            );
                            if (files.length === 0) {
                              return (
                                <div style={{ fontSize: 13, color: 'var(--text-muted)', textAlign: 'center', padding: 24 }}>
                                  {t.cabinetEmpty}
                                </div>
                              );
                            }
                            return files.map((item) => {
                              const fname =
                                item.media.path.split('/').pop() ?? item.media.path;
                              return (
                                <div
                                  key={`${item.seq}-${item.media.path}`}
                                  style={{
                                    padding: '10px 8px',
                                    borderBottom: '1px solid var(--border)',
                                    fontSize: 12,
                                  }}
                                >
                                  <div style={{ fontWeight: 600, wordBreak: 'break-all' }}>
                                    {item.text || fname}
                                  </div>
                                  <div style={{ color: 'var(--text-muted)', marginTop: 2 }}>
                                    {item.sender.display_name} · {formatTimestamp(item.timestamp)}
                                    {item.media.size != null && ` · ${formatBytes(item.media.size)}`}
                                  </div>
                                  <div style={{ display: 'flex', gap: 6, marginTop: 6 }}>
                                    <button
                                      type="button"
                                      className="btn btn-sm"
                                      onClick={() =>
                                        void handleDownloadMedia(
                                          item.chat_id,
                                          item.media.path,
                                          fname
                                        )
                                      }
                                    >
                                      {t.downloadOriginal}
                                    </button>
                                    <button
                                      type="button"
                                      className="btn btn-sm"
                                      onClick={() => jumpToMessage(item.chat_id, item.seq)}
                                    >
                                      #{item.seq}
                                    </button>
                                  </div>
                                </div>
                              );
                            });
                          })()}

                          {cabinetTab === 'links' && (
                            cabinetLinks.length === 0 ? (
                              <div style={{ fontSize: 13, color: 'var(--text-muted)', textAlign: 'center', padding: 24 }}>
                                {t.cabinetEmpty}
                              </div>
                            ) : (
                              cabinetLinks.map((lk, idx) => (
                                <div
                                  key={`${lk.seq}-${idx}`}
                                  style={{
                                    padding: '10px 8px',
                                    borderBottom: '1px solid var(--border)',
                                    fontSize: 12,
                                  }}
                                >
                                  <a
                                    href={lk.url}
                                    target="_blank"
                                    rel="noopener noreferrer"
                                    className="msg-link"
                                    style={{
                                      fontWeight: 600,
                                      display: 'inline-flex',
                                      alignItems: 'center',
                                      gap: 4,
                                    }}
                                  >
                                    <ExternalLink size={12} style={{ flexShrink: 0 }} />
                                    <span>{lk.url}</span>
                                  </a>
                                  <div style={{ color: 'var(--text-muted)', marginTop: 3 }}>
                                    {lk.sender.display_name} · {formatTimestamp(lk.timestamp)}
                                  </div>
                                  <div style={{ marginTop: 5 }}>
                                    <button
                                      type="button"
                                      className="btn btn-sm"
                                      onClick={() => jumpToMessage(lk.chat_id, lk.seq)}
                                    >
                                      {t.jumpToChat} #{lk.seq}
                                    </button>
                                  </div>
                                </div>
                              ))
                            )
                          )}
                        </div>
                      </aside>
                    )}
                  </div>
                </>
              ) : (
                <div
                  style={{
                    margin: 'auto',
                    color: 'var(--text-muted)',
                    fontSize: 14,
                  }}
                >
                  {t.noChatsYet}
                </div>
              )}
            </div>
          </div>
        )}

        {tab === 'media' && (
          <div className="page-wrap">
            <div
              style={{
                display: 'flex',
                justifyContent: 'space-between',
                alignItems: 'center',
                marginBottom: 20,
              }}
            >
              <h1 className="page-title" style={{ margin: 0 }}>
                {t.navMedia} ({mediaItems.length})
              </h1>
              <select
                className="select"
                value={mediaFilterChatId}
                onChange={(e) => setMediaFilterChatId(e.target.value)}
              >
                <option value="">{t.allChats}</option>
                {chats.map((c) => (
                  <option key={c.chat_id} value={c.chat_id}>
                    {c.title}
                  </option>
                ))}
              </select>
            </div>

            {mediaItems.length === 0 ? (
              <div className="card" style={{ color: 'var(--text-muted)', fontSize: 14 }}>
                {t.mediaEmpty}
              </div>
            ) : (
              <div className="media-grid">
                {mediaItems.map((item) => {
                  const url = buildMediaUrl(item.chat_id, item.media.path);
                  const isImg =
                    item.type === 'image' ||
                    item.type === 'gif' ||
                    (item.media.mime ?? '').startsWith('image/');
                  const fileName = item.media.path.split('/').pop() ?? item.media.path;

                  return (
                    <div key={`${item.chat_id}-${item.seq}`} className="media-card">
                      <div
                        className="media-card-thumb"
                        onClick={() => {
                          if (isImg) {
                            setLightbox({
                              url,
                              title: `${item.chat_title} · #${item.seq}`,
                              chatId: item.chat_id,
                              seq: item.seq,
                              mediaPath: item.media.path,
                              fileName,
                            });
                          } else {
                            jumpToMessage(item.chat_id, item.seq);
                          }
                        }}
                      >
                        {isImg ? (
                          <img src={url} alt={fileName} loading="lazy" />
                        ) : (
                          <FileText size={38} style={{ color: 'var(--accent)' }} />
                        )}
                      </div>
                      <div className="media-card-meta">
                        <strong
                          style={{
                            overflow: 'hidden',
                            textOverflow: 'ellipsis',
                            whiteSpace: 'nowrap',
                          }}
                        >
                          {item.chat_title}
                        </strong>
                        <span style={{ color: 'var(--text-muted)' }}>
                          {item.sender.display_name} · {formatTimestamp(item.timestamp)}
                        </span>
                        <div style={{ display: 'flex', gap: 6, marginTop: 4 }}>
                          <button
                            className="btn btn-sm"
                            onClick={() => jumpToMessage(item.chat_id, item.seq)}
                          >
                            {t.jumpToChat}
                          </button>
                          <button
                            type="button"
                            className="btn btn-sm"
                            onClick={() =>
                              void handleDownloadMedia(
                                item.chat_id,
                                item.media.path,
                                fileName
                              )
                            }
                          >
                            {t.downloadOriginal}
                          </button>
                        </div>
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        )}

        {tab === 'search' && (
          <div className="page-wrap">
            <h1 className="page-title">{t.navSearch}</h1>
            <form
              className="search-bar"
              style={{ flexWrap: 'wrap' }}
              onSubmit={(e) => void handleSearch(e)}
            >
              <input
                className="input"
                style={{ flex: 1, minWidth: 220 }}
                value={searchQ}
                onChange={(e) => setSearchQ(e.target.value)}
                placeholder={t.searchPlaceholder}
              />
              <select
                className="select"
                value={searchChatId}
                onChange={(e) => setSearchChatId(e.target.value)}
              >
                <option value="">{t.allChats}</option>
                {chats.map((c) => (
                  <option key={c.chat_id} value={c.chat_id}>
                    {c.title}
                  </option>
                ))}
              </select>
              <select
                className="select"
                value={searchType}
                onChange={(e) => setSearchType(e.target.value)}
              >
                <option value="">{t.allTypes}</option>
                <option value="text">Text</option>
                <option value="image">Image</option>
                <option value="video">Video</option>
                <option value="file">File</option>
                <option value="sticker">Sticker</option>
              </select>
              <input
                type="date"
                className="input"
                title={t.dateFromLabel}
                value={searchDateFrom}
                onChange={(e) => setSearchDateFrom(e.target.value)}
              />
              <input
                type="date"
                className="input"
                title={t.dateToLabel}
                value={searchDateTo}
                onChange={(e) => setSearchDateTo(e.target.value)}
              />
              <button type="submit" className="btn btn-primary">
                <Search size={15} />
                {t.searchBtn}
              </button>
            </form>

            <div className="card" style={{ padding: 0, overflow: 'hidden' }}>
              {searchHits.length === 0 ? (
                <div
                  style={{
                    padding: 24,
                    textAlign: 'center',
                    color: 'var(--text-muted)',
                    fontSize: 14,
                  }}
                >
                  {searchedOnce ? t.noSearchResults : t.searchPlaceholder}
                </div>
              ) : (
                searchHits.map((hit) => (
                  <div
                    key={`${hit.message.chat_id}-${hit.message.seq}`}
                    className="hit-item"
                    onClick={() => jumpToMessage(hit.message.chat_id, hit.message.seq)}
                  >
                    <div
                      style={{
                        display: 'flex',
                        justifyContent: 'space-between',
                        fontSize: 12,
                        color: 'var(--text-muted)',
                        marginBottom: 4,
                      }}
                    >
                      <span>
                        <strong>{hit.chat_title}</strong> ·{' '}
                        {highlightKeyword(hit.message.sender.display_name, searchQ)}
                      </span>
                      <span>
                        {formatTimestamp(hit.message.timestamp)} · #{hit.message.seq}
                      </span>
                    </div>
                    <div style={{ fontSize: 14 }}>
                      {highlightKeyword(
                        hit.message.text ?? `[${hit.message.type}]`,
                        searchQ
                      )}
                    </div>
                  </div>
                ))
              )}
            </div>
          </div>
        )}

        {tab === 'settings' && (
          <div className="page-wrap">
            <h1 className="page-title">{t.navSettings}</h1>

            <div className="card" style={{ marginBottom: 16 }}>
              <h3 style={{ marginTop: 0, marginBottom: 6 }}>
                {t.settingsSelfNameTitle}
              </h3>
              <p style={{ fontSize: 13, color: 'var(--text-muted)', marginTop: 0 }}>
                {t.settingsSelfNameDesc}
              </p>
              <input
                className="input"
                style={{ width: 280 }}
                value={defaultSelfName}
                onChange={(e) => saveDefaultSelf(e.target.value)}
                placeholder={t.settingsSelfNamePlaceholder}
              />
            </div>

            {autostart.supported && (
              <div className="card" style={{ marginBottom: 16 }}>
                <h3 style={{ marginTop: 0, marginBottom: 8 }}>
                  {t.settingsAutostartTitle}
                </h3>
                <label
                  style={{
                    display: 'flex',
                    alignItems: 'center',
                    gap: 8,
                    fontSize: 14,
                    cursor: 'pointer',
                  }}
                >
                  <input
                    type="checkbox"
                    checked={autostart.enabled}
                    onChange={(e) =>
                      void api
                        .setAutostart(e.target.checked)
                        .then(setAutostart)
                        .catch((err) =>
                          setErrorBanner(err instanceof Error ? err.message : String(err))
                        )
                    }
                  />
                  <span>{t.settingsAutostartLabel}</span>
                </label>
              </div>
            )}

            <div
              className="card"
              style={{
                marginBottom: 16,
                display: 'flex',
                flexWrap: 'wrap',
                gap: 24,
              }}
            >
              <div>
                <div className="stat-label">{t.languageLabel}</div>
                <select
                  className="select"
                  value={locale}
                  onChange={(e) => setLocale(e.target.value as Locale)}
                >
                  <option value="zh-TW">繁體中文</option>
                  <option value="en">English</option>
                  <option value="ja">日本語</option>
                  <option value="th">ภาษาไทย</option>
                </select>
              </div>

              <div>
                <div className="stat-label">{t.themeLabel}</div>
                <select
                  className="select"
                  value={themeMode}
                  onChange={(e) => setThemeMode(e.target.value as ThemeMode)}
                >
                  <option value="system">{t.themeSystem}</option>
                  <option value="light">{t.themeLight}</option>
                  <option value="dark">{t.themeDark}</option>
                </select>
              </div>
            </div>

            <div className="card" style={{ marginBottom: 16 }}>
              <div className="stat-label" style={{ marginBottom: 6 }}>
                {t.settingsBackupDir}
              </div>
              <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, marginBottom: 8 }}>
                <input
                  className="input"
                  style={{ flex: 1, minWidth: 260 }}
                  value={backupDirInput}
                  onChange={(e) => setBackupDirInput(e.target.value)}
                />
                {caps?.edition === 'desktop' && (
                  <button
                    type="button"
                    className="btn"
                    onClick={() => void handleBrowseFolder()}
                  >
                    {t.browseFolderBtn}
                  </button>
                )}
                <button
                  type="button"
                  className="btn"
                  onClick={() => void handleApplyBackupDir()}
                >
                  {t.backupDirApplyBtn}
                </button>
              </div>
              {status?.free_disk_bytes != null && (
                <div style={{ fontSize: 12, color: 'var(--text-muted)', marginBottom: 10 }}>
                  {t.freeSpaceLabel}
                  {formatBytes(status.free_disk_bytes)}
                </div>
              )}
              {status?.is_cloud_synced && (
                <div
                  style={{
                    padding: '10px 12px',
                    borderRadius: 8,
                    background: 'rgba(245, 158, 11, 0.12)',
                    color: '#fbbf24',
                    fontSize: 12,
                    marginBottom: 12,
                  }}
                >
                  {t.cloudSyncWarn}
                </div>
              )}
              <div className="stat-label">{t.settingsLinePcDetected}</div>
              <div style={{ fontSize: 14 }}>
                {status?.line_pc_installed ? t.linePcYes : t.linePcNo}
              </div>
            </div>

            {caps?.edition === 'desktop' && (
              <div className="card" style={{ marginBottom: 16 }}>
                <h3 style={{ marginTop: 0, marginBottom: 6 }}>{t.updaterTitle}</h3>
                <div style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
                  <button
                    type="button"
                    className="btn"
                    disabled={checkingUpdate}
                    onClick={() => void handleCheckUpdate()}
                  >
                    <RefreshCw size={14} />
                    {t.updaterCheckBtn}
                  </button>
                  {updateMsg && (
                    <span style={{ fontSize: 13, color: 'var(--text-muted)' }}>
                      {updateMsg}
                    </span>
                  )}
                </div>
              </div>
            )}

            <div className="card" style={{ marginBottom: 16 }}>
              <h3 style={{ marginTop: 0, marginBottom: 6 }}>{t.privacyTitle}</h3>
              <p style={{ fontSize: 13, color: 'var(--text-muted)', marginTop: 0 }}>
                {t.privacyDesc}
              </p>
              <div style={{ fontSize: 12, color: 'var(--text-muted)', lineHeight: 1.7 }}>
                <div>{t.privacyEndpoint1}</div>
                <div>{t.privacyEndpoint2}</div>
                <div>{t.privacyEndpoint3}</div>
              </div>
            </div>

            <div className="card" style={{ marginBottom: 16 }}>
              <h3 style={{ marginTop: 0, marginBottom: 6 }}>{t.integrityTitle}</h3>
              <p style={{ fontSize: 13, color: 'var(--text-muted)', marginTop: 0 }}>
                {t.integrityDesc}
              </p>
              <button
                type="button"
                className="btn"
                disabled={verifyingIntegrity}
                onClick={() => void handleVerifyIntegrity()}
              >
                <ShieldCheck size={15} />
                {t.integrityBtn}
              </button>
              {integrityReport && (
                <div
                  style={{
                    marginTop: 12,
                    padding: '10px 14px',
                    borderRadius: 10,
                    fontSize: 13,
                    background: integrityReport.healthy
                      ? 'rgba(6, 199, 85, 0.12)'
                      : 'rgba(245, 158, 11, 0.14)',
                  }}
                >
                  <div style={{ fontWeight: 700 }}>
                    {integrityReport.healthy ? t.integrityHealthy : t.integrityIssues}
                  </div>
                  <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 4 }}>
                    Chats: {integrityReport.chats_checked} · Messages:{' '}
                    {integrityReport.messages_checked.toLocaleString()} · Verified SHA-256 Media:{' '}
                    {integrityReport.media_files_verified.toLocaleString()}
                  </div>
                  {!integrityReport.healthy && (
                    <div style={{ fontSize: 12, marginTop: 6 }}>
                      {[
                        ...integrityReport.media_missing,
                        ...integrityReport.media_hash_mismatch,
                        ...integrityReport.malformed_lines,
                      ]
                        .slice(0, 8)
                        .map((item) => (
                          <div key={item}>• {item}</div>
                        ))}
                    </div>
                  )}
                </div>
              )}
            </div>

            <div className="card" style={{ marginBottom: 16 }}>
              <h3 style={{ marginTop: 0, marginBottom: 6 }}>{t.rebuildIndexTitle}</h3>
              <p style={{ fontSize: 13, color: 'var(--text-muted)', marginTop: 0 }}>
                {t.rebuildIndexDesc}
              </p>
              <button className="btn" onClick={() => void handleRebuildIndex()}>
                <RefreshCw size={15} />
                {t.rebuildBtn}
              </button>
            </div>

            <div className="card" style={{ marginBottom: 16 }}>
              <h3 style={{ marginTop: 0, marginBottom: 6 }}>{t.rulesTitle}</h3>
              <p style={{ fontSize: 13, color: 'var(--text-muted)', marginTop: 0 }}>
                {t.rulesDesc}
                {rulePack &&
                  ` (v${rulePack.rule_version} · LINE ext ${rulePack.target_extension_version})`}
              </p>
              <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8 }}>
                <input
                  className="input"
                  style={{ flex: 1, minWidth: 240 }}
                  value={ruleUrlInput}
                  onChange={(e) => setRuleUrlInput(e.target.value)}
                  placeholder={t.rulesUrlPlaceholder}
                />
                <button
                  className="btn"
                  onClick={() =>
                    void api
                      .updateRulePack(ruleUrlInput.trim())
                      .then((meta) => {
                        setRulePack(meta);
                        setRuleUrlInput('');
                      })
                      .catch((err) =>
                        setErrorBanner(err instanceof Error ? err.message : String(err))
                      )
                  }
                >
                  <RefreshCw size={14} />
                  {t.rulesUpdateBtn}
                </button>
              </div>
            </div>

            <div className="card">
              <h3 style={{ marginTop: 0, marginBottom: 6 }}>{t.diagTitle}</h3>
              <p style={{ fontSize: 13, color: 'var(--text-muted)', marginTop: 0 }}>
                {t.diagDesc}
              </p>
              <div style={{ display: 'flex', flexWrap: 'wrap', gap: 10 }}>
                <button className="btn" onClick={() => void handleDownloadDiagnostics()}>
                  <FolderArchive size={15} />
                  {t.diagBtn}
                </button>
                <button
                  className="btn"
                  onClick={() => {
                    setWizardStep(1);
                    setShowWizard(true);
                  }}
                >
                  {t.wizardReopenBtn}
                </button>
              </div>
            </div>
          </div>
        )}
      </main>

      {showWizard && (
        <div className="lightbox-backdrop">
          <div
            className="card"
            style={{ width: '100%', maxWidth: 540, padding: 24 }}
            onClick={(e) => e.stopPropagation()}
          >
            <div
              style={{
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                marginBottom: 14,
              }}
            >
              <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                <Snowflake size={20} color="#38bdf8" />
                <span style={{ fontWeight: 700, fontSize: 14, color: 'var(--text-muted)' }}>
                  Step {wizardStep} / 4
                </span>
              </div>
              <button
                type="button"
                className="btn btn-sm"
                onClick={() => finishWizard()}
              >
                {t.wizardSkip}
              </button>
            </div>

            {wizardStep === 1 && (
              <>
                <h2 style={{ marginTop: 0, fontSize: 20 }}>{t.wizardStep1Title}</h2>
                <p style={{ fontSize: 14, lineHeight: 1.6, color: 'var(--text-muted)' }}>
                  {t.wizardStep1Desc}
                </p>
                <div style={{ display: 'flex', justifyContent: 'flex-end', marginTop: 20 }}>
                  <button
                    type="button"
                    className="btn btn-primary"
                    onClick={() => setWizardStep(2)}
                  >
                    {t.wizardNext}
                  </button>
                </div>
              </>
            )}

            {wizardStep === 2 && (
              <>
                <h2 style={{ marginTop: 0, fontSize: 19 }}>{t.wizardStep2Title}</h2>
                <div
                  style={{
                    padding: '10px 14px',
                    borderRadius: 10,
                    background: 'var(--bg-hover)',
                    fontSize: 13,
                    marginBottom: 12,
                  }}
                >
                  <strong>{t.settingsLinePcDetected}：</strong>{' '}
                  {status?.line_pc_installed ? t.linePcYes : t.linePcNo}
                </div>
                <label
                  style={{
                    display: 'flex',
                    alignItems: 'flex-start',
                    gap: 10,
                    fontSize: 13,
                    padding: '12px 14px',
                    borderRadius: 10,
                    background: 'var(--bg-hover)',
                    cursor: 'pointer',
                  }}
                >
                  <input
                    type="checkbox"
                    checked={Boolean(collector?.config.agreed_terms)}
                    onChange={(e) =>
                      void updateCollectorCfg({ agreed_terms: e.target.checked })
                    }
                    style={{ marginTop: 3 }}
                  />
                  <span>{t.termsNotice}</span>
                </label>
                <div
                  style={{
                    display: 'flex',
                    justifyContent: 'space-between',
                    marginTop: 20,
                  }}
                >
                  <button
                    type="button"
                    className="btn"
                    onClick={() => setWizardStep(1)}
                  >
                    {t.wizardBack}
                  </button>
                  <button
                    type="button"
                    className="btn btn-primary"
                    onClick={() => setWizardStep(3)}
                  >
                    {t.wizardNext}
                  </button>
                </div>
              </>
            )}

            {wizardStep === 3 && (
              <>
                <h2 style={{ marginTop: 0, fontSize: 19 }}>{t.wizardStep3Title}</h2>
                <p style={{ fontSize: 13, color: 'var(--text-muted)', marginTop: 0 }}>
                  {t.wizardStep3Desc}
                </p>
                <div style={{ display: 'flex', gap: 8, marginBottom: 8 }}>
                  <input
                    className="input"
                    style={{ flex: 1 }}
                    value={backupDirInput}
                    onChange={(e) => setBackupDirInput(e.target.value)}
                  />
                  {caps?.edition === 'desktop' && (
                    <button
                      type="button"
                      className="btn"
                      onClick={() => void handleBrowseFolder()}
                    >
                      {t.browseFolderBtn}
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn"
                    onClick={() => void handleApplyBackupDir()}
                  >
                    {t.backupDirApplyBtn}
                  </button>
                </div>
                {status?.free_disk_bytes != null && (
                  <div style={{ fontSize: 12, color: 'var(--text-muted)', marginBottom: 8 }}>
                    {t.freeSpaceLabel}
                    {formatBytes(status.free_disk_bytes)}
                  </div>
                )}
                {status?.is_cloud_synced && (
                  <div
                    style={{
                      padding: '10px 12px',
                      borderRadius: 8,
                      background: 'rgba(245, 158, 11, 0.14)',
                      color: '#fbbf24',
                      fontSize: 12,
                    }}
                  >
                    {t.cloudSyncWarn}
                  </div>
                )}
                <div
                  style={{
                    display: 'flex',
                    justifyContent: 'space-between',
                    marginTop: 20,
                  }}
                >
                  <button
                    type="button"
                    className="btn"
                    onClick={() => setWizardStep(2)}
                  >
                    {t.wizardBack}
                  </button>
                  <button
                    type="button"
                    className="btn btn-primary"
                    onClick={() => setWizardStep(4)}
                  >
                    {t.wizardNext}
                  </button>
                </div>
              </>
            )}

            {wizardStep === 4 && (
              <>
                <h2 style={{ marginTop: 0, fontSize: 19 }}>{t.wizardStep4Title}</h2>
                <div style={{ display: 'flex', flexDirection: 'column', gap: 10, marginTop: 14 }}>
                  <button
                    type="button"
                    className="btn btn-primary"
                    disabled={!collector?.config.agreed_terms}
                    style={{
                      justifyContent: 'center',
                      padding: '12px 16px',
                      opacity: collector?.config.agreed_terms ? 1 : 0.5,
                    }}
                    onClick={() => finishWizard('auto', true)}
                  >
                    <QrCode size={16} />
                    {t.wizardStartQr}
                  </button>
                  <button
                    type="button"
                    className="btn"
                    style={{ justifyContent: 'center', padding: '12px 16px' }}
                    onClick={() => finishWizard('import', false)}
                  >
                    <FileUp size={16} />
                    {t.wizardStartTxt}
                  </button>
                </div>
                <div style={{ display: 'flex', justifyContent: 'flex-start', marginTop: 18 }}>
                  <button
                    type="button"
                    className="btn"
                    onClick={() => setWizardStep(3)}
                  >
                    {t.wizardBack}
                  </button>
                </div>
              </>
            )}
          </div>
        </div>
      )}

      {lightbox && (
        <div className="lightbox-backdrop" onClick={() => setLightbox(null)}>
          <img
            className="lightbox-img"
            src={lightbox.url}
            alt={lightbox.title}
            onClick={(e) => e.stopPropagation()}
          />
          <div className="lightbox-bar" onClick={(e) => e.stopPropagation()}>
            <span>{lightbox.title}</span>
            <button
              className="btn btn-sm"
              onClick={() => jumpToMessage(lightbox.chatId, lightbox.seq)}
            >
              {t.jumpToChat}
            </button>
            <button
              type="button"
              className="btn btn-sm"
              onClick={() =>
                void handleDownloadMedia(
                  lightbox.chatId,
                  lightbox.mediaPath,
                  lightbox.fileName
                )
              }
            >
              <Download size={13} />
              {t.downloadOriginal}
            </button>
            <button className="btn btn-sm" onClick={() => setLightbox(null)}>
              <X size={13} />
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

interface RenderListArgs {
  messages: MessageRecord[];
  highlightSeq: number | null;
  selfName: string;
  attachLabel: string;
  downloadLabel: string;
  unsentLabel: string;
  onAttachSeq: (seq: number) => void;
  onOpenLightbox: (lb: LightboxState) => void;
  onDownloadMedia: (chatId: string, mediaPath: string, fileName: string) => Promise<void>;
}

function renderMessageList({
  messages,
  highlightSeq,
  selfName,
  attachLabel,
  downloadLabel,
  unsentLabel,
  onAttachSeq,
  onOpenLightbox,
  onDownloadMedia,
}: RenderListArgs) {
  const elements: React.ReactNode[] = [];
  let lastDate = '';
  let prevSender = '';
  let prevMinuteKey = '';

  const trimmedSelf = selfName.trim();
  const byId = new Map<string, MessageRecord>();
  for (const m of messages) {
    byId.set(m.id, m);
  }

  for (const m of messages) {
    const datePart = m.timestamp.slice(0, 10);
    if (datePart !== lastDate) {
      elements.push(
        <div key={`date-${datePart}-${m.seq}`} className="date-pill">
          <span>{datePart}</span>
        </div>
      );
      lastDate = datePart;
      prevSender = '';
      prevMinuteKey = '';
    }

    if (m.type === 'system') {
      elements.push(
        <div
          key={`${m.id}-${m.seq}`}
          id={`msg-seq-${m.seq}`}
          style={{
            textAlign: 'center',
            fontSize: 12,
            color: 'var(--text-muted)',
            margin: '10px 0',
          }}
        >
          {formatTimeOnly(m.timestamp)} · {m.text}
        </div>
      );
      prevSender = '';
      continue;
    }

    const senderName = m.sender.display_name.trim();
    const isSelf = trimmedSelf !== '' && senderName === trimmedSelf;
    const minuteKey = m.timestamp.slice(0, 16);
    const isGrouped = senderName === prevSender && minuteKey === prevMinuteKey;
    prevSender = senderName;
    prevMinuteKey = minuteKey;

    const initial = (senderName[0] ?? '?').toUpperCase();
    const isHighlighted = highlightSeq === m.seq;
    const canAttachOriginal =
      !m.media &&
      (m.type === 'image' ||
        m.type === 'video' ||
        m.type === 'gif' ||
        m.type === 'audio' ||
        m.type === 'file');

    elements.push(
      <div
        key={`${m.id}-${m.seq}`}
        id={`msg-seq-${m.seq}`}
        className={`msg-row ${isSelf ? 'self' : ''} ${
          isGrouped ? 'grouped' : ''
        } ${isHighlighted ? 'highlighted' : ''}`}
      >
        {!isSelf &&
          (isGrouped ? (
            <div className="avatar-spacer" />
          ) : (
            <div className="avatar">{initial}</div>
          ))}

        <div className="msg-body-col">
          {!isSelf && !isGrouped && (
            <div className="msg-sender-header">{m.sender.display_name}</div>
          )}

          <div className="bubble-line">
            <div className="msg-bubble">
              {m.reply_to && (() => {
                let quoteLabel = m.reply_to;
                if (m.reply_to.startsWith('line_')) {
                  const orig = byId.get(m.reply_to);
                  quoteLabel = orig
                    ? `${orig.sender.display_name}: ${orig.text ?? `[${orig.type}]`}`
                    : '';
                }
                return quoteLabel ? (
                  <div className="reply-quote-box">↩ {quoteLabel}</div>
                ) : null;
              })()}
              {renderBubbleInner(
                m,
                attachLabel,
                downloadLabel,
                onAttachSeq,
                onOpenLightbox,
                onDownloadMedia,
                canAttachOriginal
              )}
            </div>
            <div className="msg-side-time">
              <div>{formatTimeOnly(m.timestamp)}</div>
              <div style={{ opacity: 0.65 }}>#{m.seq}</div>
            </div>
          </div>
          {m.unsent && <div className="unsent-pill">{unsentLabel}</div>}
        </div>
      </div>
    );
  }

  return elements;
}

function renderBubbleInner(
  m: MessageRecord,
  attachLabel: string,
  downloadLabel: string,
  onAttachSeq: (seq: number) => void,
  onOpenLightbox: (lb: LightboxState) => void,
  onDownloadMedia: (chatId: string, mediaPath: string, fileName: string) => Promise<void>,
  canAttachOriginal: boolean
) {
  if (m.media) {
    const mediaAtt = m.media;
    const url = buildMediaUrl(m.chat_id, mediaAtt.path);
    const mime = mediaAtt.mime ?? '';
    const fileName = mediaAtt.path.split('/').pop() ?? mediaAtt.path;

    if (mime.startsWith('image/') || m.type === 'image' || m.type === 'gif') {
      const isSticker = m.type === 'sticker';
      const isVideoThumb = m.type === 'video';
      return (
        <div>
          <img
            className="msg-image-thumb"
            style={
              isSticker
                ? { maxWidth: 140, maxHeight: 140, objectFit: 'contain' }
                : undefined
            }
            src={url}
            alt={fileName}
            loading="lazy"
            onClick={() =>
              onOpenLightbox({
                url,
                title: `${m.sender.display_name} · #${m.seq}`,
                chatId: m.chat_id,
                seq: m.seq,
                mediaPath: mediaAtt.path,
                fileName,
              })
            }
          />
          {isVideoThumb && (
            <div style={{ marginTop: 6, fontSize: 11, color: 'var(--text-muted)' }}>
              <span className="msg-badge">VIDEO</span>
              {fileName}
            </div>
          )}
        </div>
      );
    }

    if (m.type === 'video' || mime.startsWith('video/')) {
      return <video className="msg-video" src={url} controls preload="metadata" />;
    }

    if (m.type === 'audio' || mime.startsWith('audio/')) {
      return <audio src={url} controls preload="metadata" />;
    }

    return (
      <div className="file-card">
        <FileText size={22} style={{ color: 'var(--accent)', flexShrink: 0 }} />
        <div style={{ flex: 1, minWidth: 0 }}>
          <div
            style={{
              fontWeight: 600,
              fontSize: 13,
              overflow: 'hidden',
              textOverflow: 'ellipsis',
              whiteSpace: 'nowrap',
            }}
          >
            {m.text || fileName}
          </div>
          {m.media.size != null && (
            <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>
              {formatBytes(m.media.size)}
            </div>
          )}
        </div>
        <button
          type="button"
          className="btn btn-sm"
          onClick={() => void onDownloadMedia(m.chat_id, mediaAtt.path, fileName)}
        >
          {downloadLabel}
        </button>
      </div>
    );
  }

  return (
    <>
      {m.type !== 'text' && (
        <span className="msg-badge">{m.type.toUpperCase()}</span>
      )}
      {m.text ? linkifyText(m.text) : null}
      {canAttachOriginal && (
        <span style={{ marginLeft: 8 }}>
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => onAttachSeq(m.seq)}
          >
            {attachLabel}
          </button>
        </span>
      )}
    </>
  );
}

function linkifyText(text: string): React.ReactNode {
  const urlRe = /(https?:\/\/[^\s<>"')\]]+)/g;
  const parts = text.split(urlRe);
  if (parts.length === 1) return text;
  return parts.map((part, i) =>
    /^https?:\/\//.test(part) ? (
      <a
        key={i}
        href={part}
        target="_blank"
        rel="noopener noreferrer"
        className="msg-link"
      >
        {part}
      </a>
    ) : (
      part
    )
  );
}

function highlightKeyword(text: string, query: string): React.ReactNode {
  const q = query.trim();
  if (!q) return text;
  const lowerText = text.toLowerCase();
  const lowerQ = q.toLowerCase();
  const idx = lowerText.indexOf(lowerQ);
  if (idx === -1) return text;
  return (
    <>
      {text.slice(0, idx)}
      <mark className="hl">{text.slice(idx, idx + q.length)}</mark>
      {text.slice(idx + q.length)}
    </>
  );
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function formatTimestamp(iso: string): string {
  return iso.slice(0, 16).replace('T', ' ');
}

function formatTimeOnly(iso: string): string {
  const tIdx = iso.indexOf('T');
  return tIdx !== -1 ? iso.slice(tIdx + 1, tIdx + 6) : iso;
}
