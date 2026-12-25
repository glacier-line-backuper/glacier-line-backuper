import { FileText } from 'lucide-react';
import { buildMediaUrl } from '../api';
import { mediaFileName, MediaRef } from '../lib/media';

/** Preview that fills its container; videos show their first frame. */
export function MediaThumb({ item }: { item: MediaRef }) {
  const url = buildMediaUrl(item.chatId, item.path);
  if (item.kind === 'image') {
    return <img src={url} alt={mediaFileName(item.path)} loading="lazy" />;
  }
  if (item.kind === 'video') {
    // WebKit only renders a frame if a start position is given.
    return <video src={`${url}#t=0.1`} preload="metadata" muted playsInline />;
  }
  return <FileText size={38} style={{ color: 'var(--accent)' }} />;
}
