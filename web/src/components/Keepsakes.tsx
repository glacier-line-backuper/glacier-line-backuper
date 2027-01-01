import { ChevronDown, ChevronRight, ImagePlus } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { Album, api, KeptItem, Note } from '../api';
import { useApp } from '../AppContext';
import { errorMessage, formatTimestamp } from '../lib/format';
import { findNote, KeptTarget } from '../lib/keepsakes';
import { keptItemRef } from '../lib/media';
import { MediaThumb } from './MediaThumb';
import { LinkifiedText } from './RichText';

/** An album can have a thousand items: so many are shown before the rest is asked for. */
const FIRST_ITEMS = 60;
/** What fits one request of the API, which takes the file as Base64. */
const MAX_FILE_MB = 90;
/** More reasons than these would fill the page. */
const MAX_REASONS = 5;

function showKept(id: string) {
  document.getElementById(`kept-${id}`)?.scrollIntoView({ block: 'nearest', behavior: 'smooth' });
}

function Gone() {
  const { t } = useApp();
  return (
    <span className="unsent-pill" title={t.keptGoneHint}>
      {t.keptGone}
    </span>
  );
}

function Items({ chatId, title, items }: { chatId: string; title: string; items: KeptItem[] }) {
  const { t, openLightbox } = useApp();
  const [all, setAll] = useState(false);
  const shown = all ? items : items.slice(0, FIRST_ITEMS);
  return (
    <>
      <div className="cabinet-photos" style={{ marginTop: 8 }}>
        {shown.map((item, index) => {
          const name = `${title} · ${index + 1}/${items.length}`;
          const ref = keptItemRef(chatId, item.gone_since ? `${name} · ${t.keptGone}` : name, item);
          return (
            <button
              key={item.path}
              type="button"
              className={`cabinet-photo ${item.gone_since ? 'gone' : ''}`}
              title={ref.title}
              onClick={() => openLightbox(ref)}
            >
              <MediaThumb item={ref} />
              {item.gone_since && <Gone />}
            </button>
          );
        })}
      </div>
      {shown.length < items.length && (
        <button
          type="button"
          className="btn btn-sm"
          style={{ marginTop: 8 }}
          onClick={() => setAll(true)}
        >
          {t.coverageShowAll.replace('{n}', String(items.length))}
        </button>
      )}
    </>
  );
}

interface AlbumsProps {
  chatId: string;
  albums: Album[];
  target: KeptTarget | null;
  onChanged: () => void;
}

/** The albums of a chat, and bringing one in from files. */
export function Albums({ chatId, albums, target, onChanged }: AlbumsProps) {
  const { t, run, showInfo } = useApp();
  const [open, setOpen] = useState<string | null>(null);
  const [name, setName] = useState<string | null>(null);
  const [progress, setProgress] = useState<string | null>(null);
  const fileInput = useRef<HTMLInputElement | null>(null);
  const album = (name ?? '').trim();

  // The album the user went for, by the name it has or had. It is opened once.
  const wanted = target?.tab === 'albums' ? target.name : undefined;
  const meant = wanted
    ? (albums.find((a) => a.name === wanted) ??
      albums.find((a) => a.earlier_names?.includes(wanted)))
    : undefined;
  const meantId = meant?.id;
  useEffect(() => {
    if (!meantId) return;
    setOpen(meantId);
    showKept(meantId);
  }, [target, meantId]);

  const bringIn = async (files: File[]) => {
    if (files.length === 0 || !album || progress) return;
    // In the order of their names, as the numbers in them count.
    files.sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true }));
    await run(async () => {
      let added = 0;
      let known = 0;
      const failures: string[] = [];
      for (const [index, file] of files.entries()) {
        setProgress(`${index + 1} / ${files.length}`);
        try {
          if (file.size > MAX_FILE_MB * 1024 * 1024) {
            throw new Error(t.albumFileTooBig.replace('{n}', String(MAX_FILE_MB)));
          }
          const done = await api.addToAlbum(chatId, album, file);
          if (done.added) added += 1;
          else known += 1;
          setOpen(done.album_id);
        } catch (err) {
          failures.push(`${file.name}: ${errorMessage(err)}`);
        }
      }
      if (added + known > 0) {
        setName(null);
        onChanged();
        showInfo(
          t.albumAdded
            .replace('{added}', String(added))
            .replace('{known}', String(known))
            .replace('{name}', () => album)
        );
      }
      if (failures.length > 0) {
        const more = failures.length > MAX_REASONS ? ['…'] : [];
        const title = t.albumFailed.replace('{n}', String(failures.length));
        throw new Error([title, ...failures.slice(0, MAX_REASONS), ...more].join('\n'));
      }
    });
    setProgress(null);
  };

  return (
    <>
      {name === null ? (
        <button type="button" className="btn btn-sm" onClick={() => setName('')}>
          <ImagePlus size={13} />
          {t.albumFromFiles}
        </button>
      ) : (
        <div className="cabinet-row">
          <input
            className="input"
            style={{ width: '100%' }}
            value={name}
            autoFocus
            disabled={progress !== null}
            placeholder={t.albumNamePlaceholder}
            aria-label={t.albumNamePlaceholder}
            onChange={(e) => setName(e.target.value)}
          />
          <div className="cabinet-row-meta">{t.albumFromFilesHint}</div>
          <div style={{ display: 'flex', gap: 6, marginTop: 6 }}>
            <button
              type="button"
              className="btn btn-sm btn-primary"
              disabled={!album || progress !== null}
              onClick={() => fileInput.current?.click()}
            >
              {progress ?? t.albumChooseFiles}
            </button>
            {progress === null && (
              <button type="button" className="btn btn-sm" onClick={() => setName(null)}>
                {t.cancelBtn}
              </button>
            )}
          </div>
          <input
            ref={fileInput}
            type="file"
            accept="image/*,video/*"
            multiple
            style={{ display: 'none' }}
            onChange={(e) => {
              void bringIn(Array.from(e.target.files ?? []));
              // Allows choosing the same files again.
              e.target.value = '';
            }}
          />
        </div>
      )}

      {albums.map((entry) => {
        const isOpen = open === entry.id;
        const here = entry.items.filter((item) => !item.gone_since).length;
        const isPart = entry.told !== undefined && !entry.whole;
        return (
          <div key={entry.id} id={`kept-${entry.id}`} className="cabinet-row">
            <button
              type="button"
              className="album-title"
              aria-expanded={isOpen}
              onClick={() => setOpen(isOpen ? null : entry.id)}
            >
              {isOpen ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
              <span>{entry.name}</span>
            </button>
            <div className="cabinet-row-meta">
              {isPart
                ? t.albumPart.replace('{n}', String(here)).replace('{told}', String(entry.told))
                : t.albumItems.replace('{n}', String(entry.items.length))}
              {` · ${formatTimestamp(entry.read_at)}`}
            </div>
            {entry.earlier_names && (
              <div className="cabinet-row-meta">
                {t.albumEarlierNames} {entry.earlier_names.join(t.listComma)}
              </div>
            )}
            {entry.gone_since && <Gone />}
            {isOpen && <Items chatId={chatId} title={entry.name} items={entry.items} />}
          </div>
        );
      })}
    </>
  );
}

/** The notes of a chat, the newest first. */
export function Notes({
  chatId,
  notes,
  target,
}: {
  chatId: string;
  notes: Note[];
  target: KeptTarget | null;
}) {
  const meantId = target ? findNote(notes, target)?.id : undefined;
  useEffect(() => {
    if (meantId) showKept(meantId);
  }, [target, meantId]);
  return [...notes]
    .reverse()
    .map((note) => (
      <NoteRow key={note.id} chatId={chatId} note={note} isMeant={note.id === meantId} />
    ));
}

function NoteRow({ chatId, note, isMeant }: { chatId: string; note: Note; isMeant: boolean }) {
  const { t } = useApp();
  const [showEarlier, setShowEarlier] = useState(false);
  const earlier = note.earlier_texts ?? [];
  const items = note.items ?? [];
  return (
    <div id={`kept-${note.id}`} className={`cabinet-row ${isMeant ? 'meant' : ''}`}>
      <div style={{ fontWeight: 600 }}>{note.author}</div>
      <div className="cabinet-row-meta">{formatTimestamp(note.at)}</div>
      {note.gone_since && <Gone />}
      <div className="note-text">
        <LinkifiedText text={note.text} />
      </div>
      {earlier.length > 0 && (
        <button
          type="button"
          className="btn btn-sm"
          aria-expanded={showEarlier}
          onClick={() => setShowEarlier((shown) => !shown)}
        >
          {showEarlier
            ? t.noteHideEarlier
            : t.noteShowEarlier.replace('{n}', String(earlier.length))}
        </button>
      )}
      {showEarlier &&
        earlier.map((text, index) => (
          <div key={index} className="note-text note-earlier">
            {text}
          </div>
        ))}
      {items.length > 0 && <Items chatId={chatId} title={note.author} items={items} />}
      {note.comments?.map((comment, index) => (
        <div key={index} className="note-comment">
          <strong>{comment.author}</strong> {comment.text}
          {comment.at && (
            <span className="cabinet-row-meta"> · {formatTimestamp(comment.at)}</span>
          )}
        </div>
      ))}
    </div>
  );
}
