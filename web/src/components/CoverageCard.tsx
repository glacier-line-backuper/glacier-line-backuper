import { useState } from 'react';
import { ChatSummary } from '../api';
import { useApp } from '../AppContext';
import { readBackNote } from '../lib/readings';

const FIRST = 6;

/** The chats that were not read whole, or that the sources disagree on. */
export function CoverageCard({ chats }: { chats: ChatSummary[] }) {
  const { t, openChat } = useApp();
  const [all, setAll] = useState(false);
  const told = chats
    .map((chat) => ({ chat, notes: notesOf(chat) }))
    .filter(({ notes }) => notes.length > 0)
    // What is known to be missing comes before what a computer may not have had.
    .sort((a, b) => Number(onlyDevice(a.chat)) - Number(onlyDevice(b.chat)));
  if (told.length === 0) return null;

  function onlyDevice({ coverage, differing_count = 0 }: ChatSummary): boolean {
    return (
      !!coverage?.beginning_of &&
      coverage.gaps.length + coverage.gaps_elsewhere + differing_count === 0
    );
  }

  function notesOf({ coverage, differing_count = 0 }: ChatSummary): string[] {
    const notes: string[] = [];
    const back = coverage && readBackNote(coverage, t);
    if (back) notes.push(back);
    const gaps = coverage ? coverage.gaps.length + coverage.gaps_elsewhere : 0;
    if (gaps > 0) notes.push(t.coverageGaps.replace('{n}', String(gaps)));
    if (coverage?.by_name_only) notes.push(t.coverageByName);
    if (differing_count > 0) {
      notes.push(t.coverageDiffering.replace('{n}', String(differing_count)));
    }
    return notes;
  }

  return (
    <div className="card" style={{ marginBottom: 20 }}>
      <div style={{ fontWeight: 700, fontSize: 15, marginBottom: 4 }}>{t.coverageTitle}</div>
      <p style={{ fontSize: 13, color: 'var(--text-muted)', margin: '0 0 8px' }}>
        {t.coverageDesc}
      </p>
      {(all ? told : told.slice(0, FIRST)).map(({ chat, notes }) => (
        <button
          key={chat.chat_id}
          type="button"
          className="coverage-row"
          onClick={() => openChat(chat.chat_id)}
        >
          <strong>{chat.title}</strong>
          <span>{notes.join(' ')}</span>
        </button>
      ))}
      {told.length > FIRST && !all && (
        <button type="button" className="btn btn-sm" onClick={() => setAll(true)}>
          {t.coverageShowAll.replace('{n}', String(told.length))}
        </button>
      )}
    </div>
  );
}
