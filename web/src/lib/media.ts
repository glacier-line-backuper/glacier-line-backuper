import { KeptItem, MediaAttachment, MediaItem, MessageRecord, MessageType } from '../api';

export type MediaKind = 'image' | 'video' | 'audio' | 'file';

/** A stored media file together with the message it belongs to, if it belongs to one. */
export interface MediaRef {
  chatId: string;
  seq?: number;
  title: string;
  path: string;
  kind: MediaKind;
}

/**
 * How to display a media file. The file format takes precedence over the message type, because
 * automatic backups may only contain a thumbnail of a video.
 */
export function mediaKind(type: MessageType, media: MediaAttachment): MediaKind {
  const prefix = (media.mime ?? '').split('/')[0];
  if (prefix === 'image' || prefix === 'video' || prefix === 'audio') return prefix;
  if (type === 'image' || type === 'gif' || type === 'sticker') return 'image';
  if (type === 'video' || type === 'audio') return type;
  return 'file';
}

export function toMediaRef(
  message: MessageRecord | MediaItem,
  media: MediaAttachment,
  label = message.sender.display_name
): MediaRef {
  return {
    chatId: message.chat_id,
    seq: message.seq,
    title: `${label} · #${message.seq}`,
    path: media.path,
    kind: mediaKind(message.type, media),
  };
}

/** A file of an album or a note. */
export function keptItemRef(chatId: string, title: string, item: KeptItem): MediaRef {
  const media = { ...item, mime: item.mime ?? null };
  return { chatId, title, path: item.path, kind: mediaKind('file', media) };
}

export function mediaFileName(path: string): string {
  return path.split('/').pop() || path;
}
