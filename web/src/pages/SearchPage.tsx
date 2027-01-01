import { Search } from 'lucide-react';
import { FormEvent, useState } from 'react';
import { api, ChatSummary, NoteHit, SearchHit } from '../api';
import { useApp } from '../AppContext';
import { ChatFilterSelect } from '../components/ChatFilterSelect';
import { HighlightedText } from '../components/RichText';
import { formatTimestamp } from '../lib/format';

export function SearchPage({ chats }: { chats: ChatSummary[] }) {
  const { t, run, openChat, openKept } = useApp();
  const [query, setQuery] = useState('');
  const [chatId, setChatId] = useState('');
  const [dateFrom, setDateFrom] = useState('');
  const [dateTo, setDateTo] = useState('');
  /** `null` until the first search. */
  const [hits, setHits] = useState<SearchHit[] | null>(null);
  const [notes, setNotes] = useState<NoteHit[]>([]);

  const search = async (e: FormEvent) => {
    e.preventDefault();
    if (!query.trim() && !dateFrom && !dateTo) return;
    await run(async () => {
      const [nextHits, nextNotes] = await Promise.all([
        api.search(query, chatId, undefined, dateFrom, dateTo),
        api.searchNotes(query, chatId, dateFrom, dateTo),
      ]);
      setHits(nextHits);
      setNotes(nextNotes);
    });
  };

  return (
    <div className="page-wrap">
      <h1 className="page-title">{t.navSearch}</h1>
      <form
        className="search-bar"
        style={{ flexWrap: 'wrap' }}
        onSubmit={(e) => void search(e)}
      >
        <input
          className="input"
          style={{ flex: 1, minWidth: 220 }}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder={t.searchPlaceholder}
        />
        <ChatFilterSelect chats={chats} value={chatId} onChange={setChatId} />
        <input
          type="date"
          className="input"
          title={t.dateFromLabel}
          value={dateFrom}
          onChange={(e) => setDateFrom(e.target.value)}
        />
        <input
          type="date"
          className="input"
          title={t.dateToLabel}
          value={dateTo}
          onChange={(e) => setDateTo(e.target.value)}
        />
        <button type="submit" className="btn btn-primary">
          <Search size={15} />
          {t.searchBtn}
        </button>
      </form>

      {notes.length > 0 && (
        <div className="card" style={{ padding: 0, overflow: 'hidden', marginBottom: 16 }}>
          <div style={{ padding: '10px 16px', fontWeight: 700, fontSize: 13 }}>
            {t.cabinetNotesTab} ({notes.length})
          </div>
          {notes.map((note) => {
            const open = () => openKept(note.chat_id, { tab: 'notes', id: note.note_id });
            return (
              <div
                key={`${note.chat_id}-${note.note_id}`}
                role="button"
                tabIndex={0}
                className="hit-item"
                onClick={open}
                onKeyDown={(e) => {
                  if (e.key === 'Enter' || e.key === ' ') {
                    e.preventDefault();
                    open();
                  }
                }}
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
                    <strong>{note.chat_title}</strong> ·{' '}
                    <HighlightedText text={note.author} query={query} />
                  </span>
                  <span>{formatTimestamp(note.at)}</span>
                </div>
                <div style={{ fontSize: 14, whiteSpace: 'pre-wrap' }}>
                  <HighlightedText text={note.text} query={query} />
                </div>
              </div>
            );
          })}
        </div>
      )}

      <div className="card" style={{ padding: 0, overflow: 'hidden' }}>
        {!hits?.length ? (
          <div
            style={{
              padding: 24,
              textAlign: 'center',
              color: 'var(--text-muted)',
              fontSize: 14,
            }}
          >
            {hits !== null ? t.noSearchResults : t.searchPlaceholder}
          </div>
        ) : (
          hits.map((hit) => (
            <div
              key={`${hit.message.chat_id}-${hit.message.seq}`}
              role="button"
              tabIndex={0}
              className="hit-item"
              onClick={() => openChat(hit.message.chat_id, hit.message.seq)}
              onKeyDown={(e) => {
                if (e.key === 'Enter' || e.key === ' ') {
                  e.preventDefault();
                  openChat(hit.message.chat_id, hit.message.seq);
                }
              }}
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
                  <HighlightedText text={hit.message.sender.display_name} query={query} />
                </span>
                <span>
                  {formatTimestamp(hit.message.timestamp)} · #{hit.message.seq}
                </span>
              </div>
              <div style={{ fontSize: 14 }}>
                <HighlightedText
                  text={hit.message.text ?? `[${hit.message.type}]`}
                  query={query}
                />
              </div>
            </div>
          ))
        )}
      </div>
    </div>
  );
}
