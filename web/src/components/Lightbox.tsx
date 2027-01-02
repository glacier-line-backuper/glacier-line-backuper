import { Download, X } from 'lucide-react';
import { useEffect } from 'react';
import { buildMediaUrl } from '../api';
import { useApp } from '../AppContext';
import { saveMedia } from '../lib/download';
import { BACK_RANK, useBack } from '../lib/back';
import { MediaRef } from '../lib/media';

export function Lightbox({ item, onClose }: { item: MediaRef; onClose: () => void }) {
  const { t, download, openChat } = useApp();
  const url = buildMediaUrl(item.chatId, item.path);

  useBack(BACK_RANK.picture, true, onClose);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [onClose]);

  return (
    <div className="lightbox-backdrop" onClick={onClose}>
      {item.kind === 'video' ? (
        <video
          className="lightbox-img"
          src={url}
          controls
          autoPlay
          onClick={(e) => e.stopPropagation()}
        />
      ) : (
        <img
          className="lightbox-img"
          src={url}
          alt={item.title}
          onClick={(e) => e.stopPropagation()}
        />
      )}
      <div className="lightbox-bar" onClick={(e) => e.stopPropagation()}>
        <span>{item.title}</span>
        {item.seq !== undefined && (
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => {
              onClose();
              openChat(item.chatId, item.seq);
            }}
          >
            {t.jumpToChat}
          </button>
        )}
        {item.kind !== 'image' && (
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => void download(() => saveMedia(item))}
          >
            <Download size={13} />
            {t.saveFileCopy}
          </button>
        )}
        <button type="button" className="btn btn-sm" onClick={onClose} aria-label="Close">
          <X size={13} />
        </button>
      </div>
    </div>
  );
}
