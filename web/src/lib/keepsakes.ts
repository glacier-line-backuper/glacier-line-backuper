import type { Note } from '../api';

/** What to show of the albums and notes of a chat. */
export type KeptTarget =
  | { tab: 'albums'; name?: string }
  | { tab: 'notes'; id?: string; author?: string; at?: string };

/** "2 items were added to an album", as LINE for Android says it. */
const ADDED_TO_ALBUM = /^\d+\s*個項目已新增至相簿/;
const ALBUM = /^\[(?:相簿|アルバム|Albums?|อัลบั้ม)\]\s*(.*)/i;
const NOTE = /^\[(?:記事本|ノート|Notes?|โน้ต)\]/i;

/** The album or note a message tells of, if it is such a card. */
export function keptCard(message: {
  text?: string | null;
  timestamp: string;
  sender: { display_name: string };
}): KeptTarget | null {
  const text = message.text?.trim() ?? '';
  if (ADDED_TO_ALBUM.test(text)) return { tab: 'albums' };
  const album = text.match(ALBUM);
  if (album) return { tab: 'albums', name: album[1].trim() || undefined };
  if (NOTE.test(text)) {
    return { tab: 'notes', author: message.sender.display_name, at: message.timestamp };
  }
  return null;
}

/** LINE puts the card into the chat as the note is written. */
const SAME_NOTE_MS = 2 * 60_000;

/** The note that is meant, if it is among these. */
export function findNote(notes: Note[], target: KeptTarget): Note | undefined {
  if (target.tab !== 'notes') return undefined;
  if (target.id) return notes.find((note) => note.id === target.id);
  if (!target.at) return undefined;
  const at = Date.parse(target.at);
  const away = (note: Note) => Math.abs(Date.parse(note.at) - at);
  return notes
    .filter((note) => note.author === target.author && away(note) <= SAME_NOTE_MS)
    .sort((a, b) => away(a) - away(b))[0];
}
