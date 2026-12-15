import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  Download,
  FileText,
  FileUp,
  FolderArchive,
  Image as ImageIcon,
  LayoutDashboard,
  MessageSquare,
  Paperclip,
  RefreshCw,
  Search,
  Settings,
  Snowflake,
  UserCheck,
  X,
} from 'lucide-react';
import {
  api,
  buildMediaUrl,
  Capabilities,
  ChatInfo,
  ChatSummary,
  ImportResult,
  MediaItem,
  MessageRecord,
  SearchHit,
  SystemStatus,
} from './api';
import { Locale, messages as i18n } from './i18n';

type Tab = 'overview' | 'chats' | 'media' | 'search' | 'import' | 'settings';

const LS_DEFAULT_SELF = 'glb.defaultSelfName';
const LS_CHAT_SELF_MAP = 'glb.chatSelfMap';

interface LightboxState {
  url: string;
  title: string;
  chatId: string;
  seq: number;
}

export function App() {
  const [locale, setLocale] = useState<Locale>('zh-TW');
  const t = i18n[locale];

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

  // Search state
  const [searchQ, setSearchQ] = useState('');
  const [searchChatId, setSearchChatId] = useState('');
  const [searchType, setSearchType] = useState('');
  const [searchHits, setSearchHits] = useState<SearchHit[]>([]);
  const [searchedOnce, setSearchedOnce] = useState(false);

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
      setChats(list);
      if (!selectedChatId && list.length > 0) {
        setSelectedChatId(list[0].chat_id);
      }
    } catch (err) {
      setErrorBanner(err instanceof Error ? err.message : String(err));
    }
  }, [selectedChatId]);

  useEffect(() => {
    void refreshCoreData();
  }, [refreshCoreData]);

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

  const handleExportHtml = async (chatId: string) => {
    try {
      const { filename, html } = await api.exportHtml(
        chatId,
        activeSelfName || undefined
      );
      const blob = new Blob([html], { type: 'text/html;charset=utf-8' });
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = filename;
      a.click();
      URL.revokeObjectURL(url);
    } catch (err) {
      setErrorBanner(err instanceof Error ? err.message : String(err));
    }
  };

  const handleSearch = async (e?: React.FormEvent) => {
    e?.preventDefault();
    if (!searchQ.trim()) return;
    setErrorBanner(null);
    try {
      const hits = await api.search(searchQ, searchChatId, searchType);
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

  const handleDownloadDiagnostics = async () => {
    const diag = await api.getDiagnostics();
    const blob = new Blob([JSON.stringify(diag, null, 2)], {
      type: 'application/json',
    });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = `glb-diagnostics-${Date.now()}.json`;
    a.click();
    URL.revokeObjectURL(url);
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
              </div>
            </div>
            {renderImportWidget()}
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
                {t.navChats} ({chats.length})
              </div>
              <div className="chat-list-scroll">
                {chats.length === 0 ? (
                  <div
                    style={{
                      padding: 20,
                      fontSize: 13,
                      color: 'var(--text-muted)',
                    }}
                  >
                    {t.noChatsYet}
                  </div>
                ) : (
                  chats.map((c) => (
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
                        <span className="chat-item-title">{c.title}</span>
                        <span className="chat-item-count">
                          {c.message_count.toLocaleString()}
                        </span>
                      </div>
                      <div className="chat-item-preview">
                        {c.last_message_preview ?? ''}
                      </div>
                    </div>
                  ))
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
                    </div>
                  </div>

                  <input
                    ref={mediaInputRef}
                    type="file"
                    multiple={attachTargetSeq === undefined}
                    style={{ display: 'none' }}
                    onChange={(e) => void handleMediaFilesSelected(e.target.files)}
                  />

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
                      onAttachSeq: (seq) => triggerAttachMedia(seq),
                      onOpenLightbox: setLightbox,
                    })}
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
                          <a className="btn btn-sm" href={url} download={fileName}>
                            {t.downloadOriginal}
                          </a>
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
            <form className="search-bar" onSubmit={(e) => void handleSearch(e)}>
              <input
                className="input"
                style={{ flex: 1, minWidth: 240 }}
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

            <div className="card" style={{ marginBottom: 16 }}>
              <div className="stat-label">{t.languageLabel}</div>
              <select
                className="select"
                value={locale}
                onChange={(e) => setLocale(e.target.value as Locale)}
              >
                <option value="zh-TW">繁體中文</option>
                <option value="en">English</option>
              </select>
            </div>

            <div className="card" style={{ marginBottom: 16 }}>
              <div className="stat-label">{t.settingsBackupDir}</div>
              <div className="stat-path" style={{ marginBottom: 14 }}>
                {status?.backup_dir}
              </div>
              <div className="stat-label">{t.settingsLinePcDetected}</div>
              <div style={{ fontSize: 14 }}>
                {status?.line_pc_installed ? t.linePcYes : t.linePcNo}
              </div>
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

            <div className="card">
              <h3 style={{ marginTop: 0, marginBottom: 6 }}>{t.diagTitle}</h3>
              <p style={{ fontSize: 13, color: 'var(--text-muted)', marginTop: 0 }}>
                {t.diagDesc}
              </p>
              <button className="btn" onClick={() => void handleDownloadDiagnostics()}>
                <FolderArchive size={15} />
                {t.diagBtn}
              </button>
            </div>
          </div>
        )}
      </main>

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
            <a className="btn btn-sm" href={lightbox.url} download>
              <Download size={13} />
              {t.downloadOriginal}
            </a>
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
  onAttachSeq: (seq: number) => void;
  onOpenLightbox: (lb: LightboxState) => void;
}

function renderMessageList({
  messages,
  highlightSeq,
  selfName,
  attachLabel,
  downloadLabel,
  onAttachSeq,
  onOpenLightbox,
}: RenderListArgs) {
  const elements: React.ReactNode[] = [];
  let lastDate = '';
  let prevSender = '';
  let prevMinuteKey = '';

  const trimmedSelf = selfName.trim();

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
              {renderBubbleInner(
                m,
                attachLabel,
                downloadLabel,
                onAttachSeq,
                onOpenLightbox,
                canAttachOriginal
              )}
            </div>
            <div className="msg-side-time">
              <div>{formatTimeOnly(m.timestamp)}</div>
              <div style={{ opacity: 0.65 }}>#{m.seq}</div>
            </div>
          </div>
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
  canAttachOriginal: boolean
) {
  if (m.media) {
    const url = buildMediaUrl(m.chat_id, m.media.path);
    const mime = m.media.mime ?? '';
    const fileName = m.media.path.split('/').pop() ?? m.media.path;

    if (m.type === 'image' || m.type === 'gif' || mime.startsWith('image/')) {
      return (
        <div>
          <img
            className="msg-image-thumb"
            src={url}
            alt={fileName}
            loading="lazy"
            onClick={() =>
              onOpenLightbox({
                url,
                title: `${m.sender.display_name} · #${m.seq}`,
                chatId: m.chat_id,
                seq: m.seq,
              })
            }
          />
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
        <a className="btn btn-sm" href={url} download={fileName}>
          {downloadLabel}
        </a>
      </div>
    );
  }

  return (
    <>
      {m.type !== 'text' && (
        <span className="msg-badge">{m.type.toUpperCase()}</span>
      )}
      {m.text}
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
