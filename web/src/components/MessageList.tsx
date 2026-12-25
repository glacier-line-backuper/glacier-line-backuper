import { FileText } from 'lucide-react';
import { memo, ReactNode } from 'react';
import { buildMediaUrl, MediaAttachment, MessageRecord } from '../api';
import { useApp } from '../AppContext';
import { saveMedia } from '../lib/download';
import { formatBytes, formatTimeOnly } from '../lib/format';
import { mediaFileName, toMediaRef } from '../lib/media';
import { LinkifiedText } from './RichText';

const ATTACHABLE_TYPES = ['image', 'video', 'gif', 'audio', 'file'];

interface MessageListProps {
  messages: MessageRecord[];
  highlightSeq?: number;
  selfName: string;
  onAttach: (messageId: string) => void;
}

export const MessageList = memo(function MessageList({
  messages,
  highlightSeq,
  selfName,
  onAttach,
}: MessageListProps) {
  const self = selfName.trim();
  const byId = new Map(messages.map((m) => [m.id, m]));
  const rows: ReactNode[] = [];
  let prev: MessageRecord | null = null;

  const checkSelf = (name: string) => {
    const trimmed = name.trim();
    return self !== '' && (trimmed === self || trimmed === '本人');
  };

  for (const m of messages) {
    const date = m.timestamp.slice(0, 10);
    if (date !== prev?.timestamp.slice(0, 10)) {
      rows.push(
        <div key={`date-${m.seq}`} className="date-pill">
          <span>{date}</span>
        </div>
      );
    }
    const isSelf = checkSelf(m.sender.display_name);
    const prevIsSelf = prev ? checkSelf(prev.sender.display_name) : false;
    const isGrouped =
      prev !== null &&
      prev.type !== 'system' &&
      ((isSelf && prevIsSelf) || prev.sender.display_name === m.sender.display_name) &&
      prev.timestamp.slice(0, 16) === m.timestamp.slice(0, 16);
    prev = m;

    rows.push(
      m.type === 'system' ? (
        <div key={m.seq} id={`msg-seq-${m.seq}`} className="msg-system">
          {formatTimeOnly(m.timestamp)} · {m.text}
        </div>
      ) : (
        <MessageRow
          key={m.seq}
          message={m}
          quote={quoteText(m, byId)}
          isSelf={isSelf}
          isGrouped={isGrouped}
          isHighlighted={m.seq === highlightSeq}
          onAttach={onAttach}
        />
      )
    );
  }
  return rows;
});

/** `reply_to` holds either the ID of the original message or the quoted text itself. */
function quoteText(m: MessageRecord, byId: Map<string, MessageRecord>): string | null {
  if (!m.reply_to?.startsWith('line_')) return m.reply_to;
  const original = byId.get(m.reply_to);
  return original
    ? `${original.sender.display_name}: ${original.text ?? `[${original.type}]`}`
    : null;
}

interface MessageRowProps {
  message: MessageRecord;
  quote: string | null;
  isSelf: boolean;
  isGrouped: boolean;
  isHighlighted: boolean;
  onAttach: (messageId: string) => void;
}

function MessageRow({
  message: m,
  quote,
  isSelf,
  isGrouped,
  isHighlighted,
  onAttach,
}: MessageRowProps) {
  const { t } = useApp();
  const classes = ['msg-row'];
  if (isSelf) classes.push('self');
  if (isGrouped) classes.push('grouped');
  if (isHighlighted) classes.push('highlighted');
  const [initial = '?'] = m.sender.display_name.trim();

  return (
    <div id={`msg-seq-${m.seq}`} className={classes.join(' ')}>
      {!isSelf &&
        (isGrouped ? (
          <div className="avatar-spacer" />
        ) : (
          <div className="avatar">{initial.toUpperCase()}</div>
        ))}
      <div className="msg-body-col">
        {!isSelf && !isGrouped && (
          <div className="msg-sender-header">{m.sender.display_name}</div>
        )}
        <div className="bubble-line">
          <div className="msg-bubble">
            {quote && <div className="reply-quote-box">↩ {quote}</div>}
            {m.media ? (
              <MediaContent message={m} media={m.media} />
            ) : (
              <>
                {m.type !== 'text' && (
                  <span className="msg-badge">{m.type.toUpperCase()}</span>
                )}
                {m.text && <LinkifiedText text={m.text} />}
                {ATTACHABLE_TYPES.includes(m.type) && (
                  <button
                    type="button"
                    className="btn btn-sm"
                    style={{ marginLeft: 8 }}
                    onClick={() => onAttach(m.id)}
                  >
                    {t.attachOriginal}
                  </button>
                )}
              </>
            )}
          </div>
          <div className="msg-side-time">
            <div>{formatTimeOnly(m.timestamp)}</div>
            <div style={{ opacity: 0.65 }}>#{m.seq}</div>
          </div>
        </div>
        {m.unsent && <div className="unsent-pill">{t.unsentBadge}</div>}
      </div>
    </div>
  );
}

function MediaContent({ message: m, media }: { message: MessageRecord; media: MediaAttachment }) {
  const { t, download, openLightbox } = useApp();
  const item = toMediaRef(m, media);
  const url = buildMediaUrl(m.chat_id, media.path);
  const fileName = mediaFileName(media.path);

  switch (item.kind) {
    case 'image':
      return (
        <div>
          <img
            className="msg-image-thumb"
            style={
              m.type === 'sticker'
                ? { maxWidth: 140, maxHeight: 140, objectFit: 'contain' }
                : undefined
            }
            src={url}
            alt={fileName}
            loading="lazy"
            onClick={() => openLightbox(item)}
          />
          {m.type === 'video' && (
            <div style={{ marginTop: 6, fontSize: 11, color: 'var(--text-muted)' }}>
              <span className="msg-badge">VIDEO</span>
              {fileName}
            </div>
          )}
        </div>
      );
    case 'video':
      return <video className="msg-video" src={url} controls preload="metadata" />;
    case 'audio':
      return <audio src={url} controls preload="metadata" />;
    case 'file':
      return (
        <div className="file-card">
          <FileText size={22} style={{ color: 'var(--accent)', flexShrink: 0 }} />
          <div style={{ flex: 1, minWidth: 0 }}>
            <div className="ellipsis" style={{ fontWeight: 600, fontSize: 13 }}>
              {m.text || fileName}
            </div>
            {media.size != null && (
              <div style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                {formatBytes(media.size)}
              </div>
            )}
          </div>
          <button
            type="button"
            className="btn btn-sm"
            onClick={() => void download(() => saveMedia(item))}
          >
            {t.downloadOriginal}
          </button>
        </div>
      );
  }
}
