import { ExternalLink, X } from 'lucide-react';
import { useEffect, useState } from 'react';
import { api, ChatLinkItem, Keepsakes, MediaItem } from '../api';
import { useApp } from '../AppContext';
import { saveMedia } from '../lib/download';
import { formatBytes, formatTimestamp } from '../lib/format';
import type { KeptTarget } from '../lib/keepsakes';
import { mediaFileName, toMediaRef } from '../lib/media';
import { Albums, Notes } from './Keepsakes';
import { MediaThumb } from './MediaThumb';
import { handleExternalLinkClick } from './RichText';

type CabinetTab = 'photos' | 'files' | 'links' | 'albums' | 'notes';

interface CabinetProps {
  chatId: string;
  refreshKey: string;
  /** The albums or the note to show, when the user went for them. */
  target: KeptTarget | null;
  onClose: () => void;
}

/** Side panel with all media, files, links, albums and notes of a chat. */
export function Cabinet({ chatId, refreshKey, target, onClose }: CabinetProps) {
  const { t, load, download, openChat, openLightbox } = useApp();
  const [tab, setTab] = useState<CabinetTab>(target?.tab ?? 'photos');
  useEffect(() => {
    if (target) setTab(target.tab);
  }, [target]);
  const [media, setMedia] = useState<MediaItem[]>([]);
  const [links, setLinks] = useState<ChatLinkItem[]>([]);
  const [kept, setKept] = useState<Keepsakes>({ albums: [], notes: [] });
  // Counts the albums brought in here, to load them.
  const [broughtIn, setBroughtIn] = useState(0);

  useEffect(() => {
    let stale = false;
    void load(async () => {
      const [nextMedia, nextLinks] = await Promise.all([
        api.listMedia(chatId),
        api.getChatLinks(chatId),
      ]);
      if (stale) return;
      setMedia(nextMedia);
      setLinks(nextLinks);
    });
    return () => {
      stale = true;
    };
  }, [chatId, refreshKey, load]);

  useEffect(() => {
    let stale = false;
    void load(async () => {
      const next = await api.getKeepsakes(chatId);
      if (!stale) setKept(next);
    });
    return () => {
      stale = true;
    };
  }, [chatId, refreshKey, broughtIn, load]);

  const entries = media.map((item) => ({ item, ref: toMediaRef(item, item.media) }));
  const isPhoto = (kind: string) => kind === 'image' || kind === 'video';
  const photos = entries.filter(({ ref }) => isPhoto(ref.kind));
  const files = entries.filter(({ ref }) => !isPhoto(ref.kind));
  const count = {
    photos: photos.length,
    files: files.length,
    links: links.length,
    albums: kept.albums.length,
    notes: kept.notes.length,
  }[tab];

  const tabButton = (id: CabinetTab, label: string) => (
    <button
      type="button"
      className={`cabinet-tab-btn ${tab === id ? 'active' : ''}`}
      onClick={() => setTab(id)}
    >
      {label}
    </button>
  );

  return (
    <aside className="cabinet-drawer">
      <div className="cabinet-tabs">
        {tabButton('photos', `${t.cabinetPhotosTab} (${photos.length})`)}
        {tabButton('files', `${t.cabinetFilesTab} (${files.length})`)}
        {tabButton('links', `${t.cabinetLinksTab} (${links.length})`)}
        {tabButton('albums', `${t.cabinetAlbumsTab} (${kept.albums.length})`)}
        {tabButton('notes', `${t.cabinetNotesTab} (${kept.notes.length})`)}
        {/* In a narrow window the panel covers the button that opened it. */}
        <button
          type="button"
          className="cabinet-tab-btn cabinet-close"
          aria-label={t.closeBtn}
          title={t.closeBtn}
          onClick={onClose}
        >
          <X size={14} />
        </button>
      </div>

      <div style={{ flex: 1, overflowY: 'auto', padding: 12 }}>
        {count === 0 && <div className="cabinet-empty">{t.cabinetEmpty}</div>}

        {tab === 'albums' && (
          <Albums
            key={chatId}
            chatId={chatId}
            albums={kept.albums}
            target={target}
            onChanged={() => setBroughtIn((n) => n + 1)}
          />
        )}

        {tab === 'notes' && (
          <Notes key={chatId} chatId={chatId} notes={kept.notes} target={target} />
        )}

        {tab === 'photos' && (
          <div className="cabinet-photos">
            {photos.map(({ ref }) => (
              <button
                key={ref.seq}
                type="button"
                className="cabinet-photo"
                title={ref.title}
                onClick={() => openLightbox(ref)}
              >
                <MediaThumb item={ref} />
              </button>
            ))}
          </div>
        )}

        {tab === 'files' &&
          files.map(({ item, ref }) => (
            <div key={ref.seq} className="cabinet-row">
              <div style={{ fontWeight: 600, wordBreak: 'break-all' }}>
                {item.text || mediaFileName(ref.path)}
              </div>
              <div className="cabinet-row-meta">
                {item.sender.display_name} · {formatTimestamp(item.timestamp)}
                {item.media.size != null && ` · ${formatBytes(item.media.size)}`}
              </div>
              <div style={{ display: 'flex', gap: 6, marginTop: 6 }}>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => void download(() => saveMedia(ref))}
                >
                  {t.saveFileCopy}
                </button>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => openChat(chatId, ref.seq)}
                >
                  #{ref.seq}
                </button>
              </div>
            </div>
          ))}

        {tab === 'links' &&
          links.map((link, idx) => (
            <div key={`${link.seq}-${idx}`} className="cabinet-row">
              <a
                href={link.url}
                target="_blank"
                rel="noopener noreferrer"
                className="msg-link"
                style={{ fontWeight: 600, display: 'inline-flex', alignItems: 'center', gap: 4 }}
                onClick={(e) => handleExternalLinkClick(e, link.url)}
              >
                <ExternalLink size={12} style={{ flexShrink: 0 }} />
                <span>{link.url}</span>
              </a>
              <div className="cabinet-row-meta">
                {link.sender.display_name} · {formatTimestamp(link.timestamp)}
              </div>
              <button
                type="button"
                className="btn btn-sm"
                style={{ marginTop: 5 }}
                onClick={() => openChat(chatId, link.seq)}
              >
                {t.jumpToChat} #{link.seq}
              </button>
            </div>
          ))}
      </div>
    </aside>
  );
}
