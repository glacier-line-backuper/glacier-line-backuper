import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import {
  api,
  BackupGap,
  ChatInfo,
  ChatSummary,
  HistoryGap,
  MessageRecord,
  ReadingMethod,
  ReadingRun,
  ReadingsMode,
} from '../api';
import { Trash2 } from 'lucide-react';
import { useApp } from '../AppContext';
import { Cabinet } from '../components/Cabinet';
import { ChatList } from '../components/ChatList';
import { ChatToolbar } from '../components/ChatToolbar';
import { MessageList, ReplyJumpTarget } from '../components/MessageList';
import { Tab, tabLabel } from '../components/Sidebar';
import { SelfNames } from '../hooks/useSelfNames';
import { useStoredState } from '../hooks/useStoredState';
import { BACK_RANK, useBack } from '../lib/back';
import { errorMessage, formatTimestamp } from '../lib/format';
import type { KeptTarget } from '../lib/keepsakes';
import { readBackNote, methodsOf, ReadingView } from '../lib/readings';

const INITIAL_MESSAGES = 300;
const PAGE_MESSAGES = 200;
/** Upper limit of the API for one request. */
const MAX_MESSAGES = 2000;
const NEAR_BOTTOM_PX = 80;

/** Chat to show, optionally positioned at one message. */
export interface ChatTarget {
  chatId: string;
  seq?: number;
  /** The albums or the note to show beside it. */
  kept?: KeptTarget;
  /** The user went for this chat from another page: a narrow window shows it, not the list. */
  asked?: boolean;
}

interface Conversation {
  info: ChatInfo;
  messages: MessageRecord[];
  hasNewer: boolean;
  /** A request for earlier messages came back empty: sequence numbers can start above 1. */
  noEarlier?: boolean;
}

/** Scroll position to establish once the next messages are rendered. */
type PendingScroll =
  | { to: 'bottom' }
  | { to: 'message'; seq: number }
  | { to: 'same-message'; previousHeight: number };

interface ChatsPageProps {
  chats: ChatSummary[];
  target: ChatTarget | null;
  /** The page the chat was opened from: back leads there, not to the list. */
  cameFrom: Tab | null;
  onLeaveChat: () => void;
  avatarIds: string[];
  gaps: BackupGap[];
  historyGaps: HistoryGap[];
  canRetryGap: boolean;
  onRetryGap: (chatId: string) => void;
  onDismissGap: (chatId: string, afterTimestamp: string) => void;
  onOpenImport: () => void;
  /** Changes when a backup has finished. */
  refreshKey: string | null;
  selfNames: SelfNames;
  /** Called after the open chat was moved to the trash. */
  onChatDeleted: () => Promise<void>;
  /** A message went to the trash: the chat list shows counts and previews. */
  onMessageDeleted: () => Promise<void>;
  readingsMode: ReadingsMode;
}

export function ChatsPage({
  chats,
  target,
  cameFrom,
  onLeaveChat,
  avatarIds,
  gaps,
  historyGaps,
  canRetryGap,
  onRetryGap,
  onDismissGap,
  onOpenImport,
  refreshKey,
  selfNames,
  onChatDeleted,
  onMessageDeleted,
  readingsMode,
}: ChatsPageProps) {
  const { t, run, load, openChat } = useApp();
  const [conversation, setConversation] = useState<Conversation | null>(null);
  const [localHighlightSeq, setLocalHighlightSeq] = useState<number | undefined>(undefined);
  const [mobilePane, setMobilePane] = useState<'list' | 'chat'>(target?.asked ? 'chat' : 'list');
  const [showCabinet, setShowCabinet] = useStoredState('glb.showCabinet', false, sessionStorage);
  const [kept, setKept] = useState<KeptTarget | null>(null);
  const openKept = useCallback(
    (next: KeptTarget) => {
      setKept(next);
      setShowCabinet(true);
    },
    [setShowCabinet]
  );
  /** The messages ticked for deletion; `null` when messages are not being picked. */
  const [selectedIds, setSelectedIds] = useState<ReadonlySet<string> | null>(null);
  const openChatId = conversation?.info.chat_id;
  useEffect(() => setSelectedIds(null), [openChatId]);
  /** Another way to show this chat than the settings say, until another chat is opened. */
  const [chosenView, setChosenView] = useState<ReadingView | null>(null);
  const [runs, setRuns] = useState<ReadingRun[]>([]);
  useEffect(() => setChosenView(null), [openChatId]);
  useEffect(() => {
    setRuns([]);
    if (!openChatId) return;
    let stale = false;
    api
      .getReadingRuns(openChatId)
      .then((known) => !stale && setRuns(known.runs))
      .catch(() => {
        // Without it the chat shows as always; only the choice of sources is shorter.
      });
    return () => {
      stale = true;
    };
  }, [openChatId, refreshKey]);
  const leaveChat = () => {
    setMobilePane('list');
    onLeaveChat();
  };
  useBack(BACK_RANK.chat, mobilePane === 'chat', leaveChat);
  useBack(BACK_RANK.panel, mobilePane === 'chat' && showCabinet, () => setShowCabinet(false));
  useBack(BACK_RANK.picking, selectedIds !== null, () => setSelectedIds(null));
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const pendingScroll = useRef<PendingScroll | null>(null);
  const attachInputRef = useRef<HTMLInputElement | null>(null);
  const attachTargetId = useRef<string | undefined>(undefined);
  const loadingMore = useRef(false);

  const avatarIdSet = useMemo(() => new Set(avatarIds), [avatarIds]);

  useEffect(() => {
    setLocalHighlightSeq(target?.seq);
    if (target?.seq !== undefined) {
      setMobilePane('chat');
    }
    setKept(null);
    if (target?.kept) openKept(target.kept);
    if (!target) {
      setConversation(null);
      return;
    }
    // Responses for a chat the user has already left must not replace the current one.
    let stale = false;
    const { chatId, seq } = target;
    void load(async () => {
      const [info, messages] = await Promise.all([
        api.getChat(chatId),
        api.getMessages(chatId, { aroundSeq: seq, limit: INITIAL_MESSAGES }),
      ]);
      const lastSeq = messages.at(-1)?.seq;
      const newer =
        seq !== undefined && lastSeq !== undefined
          ? await api.getMessages(chatId, { afterSeq: lastSeq, limit: 1 })
          : [];
      if (stale) return;
      pendingScroll.current = seq === undefined ? { to: 'bottom' } : { to: 'message', seq };
      setConversation({ info, messages, hasNewer: newer.length > 0 });
    });
    return () => {
      stale = true;
    };
  }, [target, load, openKept]);

  // Show what a backup, TXT import, or gap backfill has added without losing the reading position
  // (updating renumbered `seq` values via permanent `aroundId` when viewing older messages).
  const conversationRef = useRef(conversation);
  conversationRef.current = conversation;
  const shownRefreshKey = useRef(refreshKey);
  useEffect(() => {
    const shown = conversationRef.current;
    if (shownRefreshKey.current === refreshKey) return;
    shownRefreshKey.current = refreshKey;
    if (!shown) return;
    void load(async () => {
      const chatId = shown.info.chat_id;
      const limit = Math.min(MAX_MESSAGES, Math.max(INITIAL_MESSAGES, shown.messages.length));
      if (shown.hasNewer) {
        const anchorId = shown.messages[Math.floor(shown.messages.length / 2)]?.id;
        const [info, messages] = await Promise.all([
          api.getChat(chatId),
          api.getMessages(chatId, { aroundId: anchorId, limit }),
        ]);
        const lastSeq = messages.at(-1)?.seq;
        const newer =
          lastSeq !== undefined
            ? await api.getMessages(chatId, { afterSeq: lastSeq, limit: 1 })
            : [];
        if (conversationRef.current !== shown) return;
        setConversation({ info, messages, hasNewer: newer.length > 0 });
        return;
      }
      const [info, messages] = await Promise.all([
        api.getChat(chatId),
        api.getMessages(chatId, { limit }),
      ]);
      const pane = scrollRef.current;
      if (conversationRef.current !== shown || !pane) return;
      if (pane.scrollHeight - pane.scrollTop - pane.clientHeight < NEAR_BOTTOM_PX) {
        pendingScroll.current = { to: 'bottom' };
      }
      setConversation({ info, messages, hasNewer: false });
    });
  }, [refreshKey, load]);

  useLayoutEffect(() => {
    const scroll = pendingScroll.current;
    const pane = scrollRef.current;
    pendingScroll.current = null;
    if (!scroll || !pane) return;
    if (scroll.to === 'bottom') {
      pane.scrollTop = pane.scrollHeight;
    } else if (scroll.to === 'message') {
      scrollToMessage(scroll.seq, 'center');
    } else {
      pane.scrollTop += pane.scrollHeight - scroll.previousHeight;
    }
  }, [conversation]);

  const loadMore = (direction: 'earlier' | 'newer') => {
    const shown = conversation;
    const edge = direction === 'earlier' ? shown?.messages[0] : shown?.messages.at(-1);
    if (!shown || !edge || loadingMore.current) return;
    loadingMore.current = true;
    void run(async () => {
      const page = await api.getMessages(shown.info.chat_id, {
        [direction === 'earlier' ? 'beforeSeq' : 'afterSeq']: edge.seq,
        limit: PAGE_MESSAGES,
      });
      if (conversationRef.current !== shown) return;
      if (direction === 'earlier') {
        const previousHeight = scrollRef.current?.scrollHeight ?? 0;
        pendingScroll.current = { to: 'same-message', previousHeight };
        setConversation({
          ...shown,
          messages: [...page, ...shown.messages],
          noEarlier: page.length === 0,
        });
      } else {
        setConversation({
          ...shown,
          messages: [...shown.messages, ...page],
          hasNewer: page.length === PAGE_MESSAGES,
        });
      }
    }).finally(() => {
      loadingMore.current = false;
    });
  };

  /** Jump to the message referenced by a reply quote (scrolling directly if already loaded, or
   * fetching `aroundId` / searching the chat if outside the loaded window). */
  const handleJumpToReply = useCallback(
    (jump: ReplyJumpTarget) => {
      const shown = conversationRef.current;
      if (!shown) return;
      const chatId = shown.info.chat_id;

      if (jump.targetSeq !== undefined) {
        setLocalHighlightSeq(jump.targetSeq);
        scrollToMessage(jump.targetSeq, 'center');
        return;
      }

      if (jump.targetId) {
        const targetId = jump.targetId;
        void run(async () => {
          const around = await api.getMessages(chatId, {
            aroundId: targetId,
            limit: INITIAL_MESSAGES,
          });
          const found = around.find((m) => m.id === targetId);
          if (found) {
            const lastSeq = around.at(-1)?.seq;
            const newer =
              lastSeq !== undefined
                ? await api.getMessages(chatId, { afterSeq: lastSeq, limit: 1 })
                : [];
            setLocalHighlightSeq(found.seq);
            pendingScroll.current = { to: 'message', seq: found.seq };
            setConversation({ info: shown.info, messages: around, hasNewer: newer.length > 0 });
            return;
          }
          if (jump.quoteText) {
            const snippet = jump.quoteText.slice(0, 24).trim();
            if (snippet.length >= 2) {
              const hits = await api.search(snippet, chatId);
              if (hits[0]) openChat(chatId, hits[0].message.seq);
            }
          }
        });
        return;
      }

      if (jump.quoteText) {
        const snippet = jump.quoteText.slice(0, 24).trim();
        if (snippet.length >= 2) {
          void run(async () => {
            const hits = await api.search(snippet, chatId);
            if (hits[0]) openChat(chatId, hits[0].message.seq);
          });
        }
      }
    },
    [run, openChat]
  );

  /** Ask for files; without `messageId` the server finds the matching message for each of them. */
  const pickAttachments = useCallback((messageId?: string) => {
    const input = attachInputRef.current;
    if (!input) return;
    attachTargetId.current = messageId;
    input.multiple = messageId === undefined;
    input.value = '';
    input.click();
  }, []);

  const attachFiles = (files: File[]) =>
    run(async () => {
      if (!conversation) return;
      const chatId = conversation.info.chat_id;
      const targetId = attachTargetId.current;
      const failures: string[] = [];
      for (const file of files) {
        try {
          const updated = await api.attachMedia(chatId, file, targetId);
          setConversation((prev) =>
            prev?.info.chat_id === chatId
              ? {
                  ...prev,
                  messages: prev.messages.map((m) => (m.id === updated.id ? updated : m)),
                }
              : prev
          );
        } catch (err) {
          failures.push(`${file.name}: ${errorMessage(err)}`);
        }
      }
      if (failures.length > 0) throw new Error(failures.join('\n'));
    });

  const deleteChat = (stopBackup: boolean) =>
    run(async () => {
      if (!conversation) return;
      await api.deleteChat(conversation.info.chat_id, stopBackup);
      await onChatDeleted();
    });

  /** To the trash at once: it can be brought back from there, so no question is asked. */
  const deleteMessages = (messageIds: string[]) =>
    run(async () => {
      if (!conversation || messageIds.length === 0) return;
      const chatId = conversation.info.chat_id;
      await api.deleteMessages(chatId, messageIds);
      const gone = new Set(messageIds);
      setConversation((prev) =>
        prev?.info.chat_id === chatId
          ? { ...prev, messages: prev.messages.filter((m) => !gone.has(m.id)) }
          : prev
      );
      setSelectedIds(null);
      await onMessageDeleted();
    });
  const deleteMessage = (messageId: string) => deleteMessages([messageId]);
  const toggleSelected = useCallback((messageId: string) => {
    setSelectedIds((prev) => {
      const next = new Set(prev ?? []);
      if (!next.delete(messageId)) next.add(messageId);
      return next;
    });
  }, []);

  const latestGap = gaps.at(-1);
  const chatHistoryGaps = conversation
    ? historyGaps.filter((g) => g.chat_id === conversation.info.chat_id)
    : [];
  const summary = chats.find((c) => c.chat_id === openChatId);
  const coverage = summary?.coverage;
  const methods = useMemo(() => {
    const found = new Set<ReadingMethod>(runs.map((run) => run.source.method));
    conversation?.messages.forEach((m) => methodsOf(m).forEach((method) => found.add(method)));
    return Array.from(found);
  }, [runs, conversation]);
  const view = chosenView ?? readingsMode;
  const readingGaps = useMemo(() => coverage?.gaps ?? [], [coverage]);
  const mediaCount = conversation?.messages.filter((m) => m.media).length ?? 0;
  return (
    <div className={`chats-shell mobile-show-${mobilePane}`}>
      <ChatList
        chats={chats}
        selectedChatId={target?.chatId ?? null}
        onSelect={(chatId) => {
          setMobilePane('chat');
          openChat(chatId);
        }}
      />
      <div className="chat-view-pane" style={{ position: 'relative' }}>
        {conversation ? (
          <>
            <ChatToolbar
              info={conversation.info}
              messages={conversation.messages}
              selfNames={selfNames}
              cabinetOpen={showCabinet}
              onToggleCabinet={() => setShowCabinet((open) => !open)}
              onAttach={() => pickAttachments()}
              onDelete={deleteChat}
              selecting={selectedIds !== null}
              onToggleSelecting={() => setSelectedIds((prev) => (prev ? null : new Set()))}
              onMobileBack={leaveChat}
              backLabel={cameFrom ? `← ${tabLabel(cameFrom, t)}` : t.mobileBackToList}
              view={view}
              onView={setChosenView}
              methods={methods}
              differing={summary?.differing_count ?? 0}
              onJumpToSeq={(seq) => {
                setLocalHighlightSeq(seq);
                scrollToMessage(seq, 'start');
              }}
            />
            {latestGap && (
              <div className="gap-strip">
                {t.gapWarningTitle} {formatTimestamp(latestGap.detected_at)} →{' '}
                {latestGap.resumed_at ? formatTimestamp(latestGap.resumed_at) : t.gapOngoing}
              </div>
            )}
            {coverage && (readBackNote(coverage, t) || coverage.gaps_elsewhere > 0) && (
              <div className="gap-strip">
                {readBackNote(coverage, t)}
                {coverage.gaps_elsewhere > 0 &&
                  ` ${t.coverageGapsElsewhere.replace('{n}', String(coverage.gaps_elsewhere))}`}{' '}
                <button type="button" className="link-btn" onClick={onOpenImport}>
                  {t.coverageAdvice}
                </button>
              </div>
            )}
            {coverage?.by_name_only && <div className="gap-strip">{t.coverageByName}</div>}
            {chatHistoryGaps.map((g) => (
              <div
                key={`${g.chat_id}-${g.after_timestamp}`}
                className="gap-strip"
                style={{
                  display: 'flex',
                  flexWrap: 'wrap',
                  alignItems: 'center',
                  justifyContent: 'space-between',
                  gap: 8,
                }}
              >
                <span>
                  {t.historyGapTitle}：{formatTimestamp(g.after_timestamp)} →{' '}
                  {formatTimestamp(g.before_timestamp)}
                  {g.unverified_overlap ? t.historyGapUnverifiedTag : ''}
                </span>
                <span style={{ display: 'flex', gap: 6 }}>
                  {g.unverified_overlap && (
                    <button
                      type="button"
                      className="btn"
                      style={{ padding: '3px 8px', fontSize: 12 }}
                      onClick={() => onDismissGap(g.chat_id, g.after_timestamp)}
                    >
                      {t.historyGapDismissBtn}
                    </button>
                  )}
                  {canRetryGap && (
                    <button
                      type="button"
                      className="btn"
                      style={{ padding: '3px 8px', fontSize: 12 }}
                      onClick={() => onRetryGap(g.chat_id)}
                    >
                      {t.historyGapRetryBtn}
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn btn-primary"
                    style={{ padding: '3px 8px', fontSize: 12 }}
                    onClick={onOpenImport}
                  >
                    {t.historyGapImportBtn}
                  </button>
                </span>
              </div>
            ))}
            <input
              ref={attachInputRef}
              type="file"
              style={{ display: 'none' }}
              onChange={(e) => void attachFiles(Array.from(e.target.files ?? []))}
            />
            {selectedIds && (
              <div className="select-bar">
                <span>{t.selectedCount.replace('{count}', String(selectedIds.size))}</span>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() =>
                    setSelectedIds(new Set(conversation.messages.map((m) => m.id)))
                  }
                >
                  {t.selectAllLoaded}
                </button>
                <button
                  type="button"
                  className="btn btn-sm btn-danger"
                  disabled={selectedIds.size === 0}
                  onClick={() => void deleteMessages([...selectedIds])}
                >
                  <Trash2 size={13} />
                  {t.deleteSelected}
                </button>
                <button type="button" className="btn btn-sm" onClick={() => setSelectedIds(null)}>
                  {t.cancelBtn}
                </button>
              </div>
            )}
            <div style={{ flex: 1, display: 'flex', overflow: 'hidden' }}>
              <div className="chat-messages-scroll" ref={scrollRef}>
                {(conversation.messages[0]?.seq ?? 1) > 1 && !conversation.noEarlier && (
                  <div className="load-more">
                    <button type="button" className="btn" onClick={() => loadMore('earlier')}>
                      {t.loadEarlier}
                    </button>
                  </div>
                )}
                <MessageList
                  messages={conversation.messages}
                  highlightSeq={localHighlightSeq}
                  selfName={selfNames.selfFor(conversation.info.chat_id)}
                  avatarIds={avatarIdSet}
                  onAttach={pickAttachments}
                  onDelete={deleteMessage}
                  onJumpToReply={handleJumpToReply}
                  onOpenKept={openKept}
                  selectedIds={selectedIds}
                  onToggleSelect={toggleSelected}
                  view={view}
                  gaps={readingGaps}
                />
                {conversation.hasNewer && (
                  <div className="load-more">
                    <button type="button" className="btn" onClick={() => loadMore('newer')}>
                      {t.loadNewer}
                    </button>
                  </div>
                )}
              </div>
              {showCabinet && (
                <Cabinet
                  chatId={conversation.info.chat_id}
                  refreshKey={`${refreshKey}/${mediaCount}`}
                  target={kept}
                  onClose={() => setShowCabinet(false)}
                />
              )}
            </div>
          </>
        ) : (
          <div
            style={{
              margin: 'auto',
              padding: 24,
              textAlign: 'center',
              color: 'var(--text-muted)',
              fontSize: 14,
            }}
          >
            {chats.length === 0 ? t.noChatsYet : '…'}
          </div>
        )}
      </div>
    </div>
  );
}

function scrollToMessage(seq: number, block: ScrollLogicalPosition) {
  document.getElementById(`msg-seq-${seq}`)?.scrollIntoView({ block, behavior: 'smooth' });
}
