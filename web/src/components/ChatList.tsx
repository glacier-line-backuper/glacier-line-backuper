import { Pin } from 'lucide-react';
import { useMemo } from 'react';
import { ChatSummary } from '../api';
import { useApp } from '../AppContext';
import { useStoredState } from '../hooks/useStoredState';

interface ChatListProps {
  chats: ChatSummary[];
  selectedChatId: string | null;
  onSelect: (chatId: string) => void;
}

export function ChatList({ chats, selectedChatId, onSelect }: ChatListProps) {
  const { t } = useApp();
  const [filter, setFilter] = useStoredState('glb.chatFilter', '', sessionStorage);
  const [pinnedChats, setPinnedChats] = useStoredState<string[]>('glb.pinnedChats', []);

  const visibleChats = useMemo(() => {
    const q = filter.trim().toLowerCase();
    const matching = chats.filter((c) =>
      `${c.title}\n${c.last_message_preview ?? ''}`.toLowerCase().includes(q)
    );
    const isPinned = (c: ChatSummary) => pinnedChats.includes(c.chat_id);
    return [...matching.filter(isPinned), ...matching.filter((c) => !isPinned(c))];
  }, [chats, filter, pinnedChats]);

  const togglePin = (chatId: string) =>
    setPinnedChats((prev) =>
      prev.includes(chatId) ? prev.filter((id) => id !== chatId) : [chatId, ...prev]
    );

  return (
    <div className="chat-list-pane">
                  <div className="chat-list-header">
                    <div style={{ marginBottom: 8 }}>
                      {t.navChats} ({visibleChats.length}/{chats.length})
                    </div>
                    <input
                      className="input"
                      style={{ width: '100%', padding: '6px 10px', fontSize: 12 }}
                      value={filter}
                      onChange={(e) => setFilter(e.target.value)}
                      placeholder={t.chatFilterPlaceholder}
                    />
                  </div>
                  <div className="chat-list-scroll">
                    {visibleChats.length === 0 ? (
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
                      visibleChats.map((c) => {
                        const isPinned = pinnedChats.includes(c.chat_id);
                        return (
                          <div
                            key={c.chat_id}
                            role="button"
                            tabIndex={0}
                            className={`chat-item ${
                              selectedChatId === c.chat_id ? 'selected' : ''
                            }`}
                            onClick={() => {
                              onSelect(c.chat_id);
                            }}
                            onKeyDown={(e) => {
                              if (e.key === 'Enter' || e.key === ' ') {
                                e.preventDefault();
                                onSelect(c.chat_id);
                              }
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
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    togglePin(c.chat_id);
                                  }}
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


  );
}
