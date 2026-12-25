import { Search } from 'lucide-react';
import { FormEvent, useState } from 'react';
import { api, ChatSummary, SearchHit } from '../api';
import { useApp } from '../AppContext';
import { ChatFilterSelect } from '../components/ChatFilterSelect';
import { HighlightedText } from '../components/RichText';
import { formatTimestamp } from '../lib/format';

export function SearchPage({ chats }: { chats: ChatSummary[] }) {
  const { t, run, openChat } = useApp();
  const [query, setQuery] = useState('');
  const [chatId, setChatId] = useState('');
  const [type, setType] = useState('');
  const [dateFrom, setDateFrom] = useState('');
  const [dateTo, setDateTo] = useState('');
  /** `null` until the first search. */
  const [hits, setHits] = useState<SearchHit[] | null>(null);

  const search = async (e: FormEvent) => {
    e.preventDefault();
    if (!query.trim() && !type && !dateFrom && !dateTo) return;
    await run(async () => setHits(await api.search(query, chatId, type, dateFrom, dateTo)));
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
        <select
          className="select"
          value={type}
          onChange={(e) => setType(e.target.value)}
        >
          <option value="">{t.allTypes}</option>
          <option value="text">Text</option>
          <option value="image">Image</option>
          <option value="video">Video</option>
          <option value="file">File</option>
          <option value="audio">Audio</option>
          <option value="sticker">Sticker</option>
        </select>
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
