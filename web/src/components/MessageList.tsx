import { FileText, Trash2 } from 'lucide-react';
import { memo, ReactNode, useState } from 'react';
import { buildAvatarUrl, buildMediaUrl, MediaAttachment, MessageRecord } from '../api';
import { useApp } from '../AppContext';
import { saveMedia } from '../lib/download';
import { formatBytes, formatTimeOnly } from '../lib/format';
import { mediaFileName, toMediaRef } from '../lib/media';
import { LinkifiedText } from './RichText';

const ATTACHABLE_TYPES = ['image', 'video', 'gif', 'audio', 'file'];

export interface ReplyJumpTarget {
  targetSeq?: number;
  targetId?: string;
  quoteText?: string;
}

interface MessageListProps {
  messages: MessageRecord[];
  highlightSeq?: number;
  selfName: string;
  avatarIds: ReadonlySet<string>;
  onAttach: (messageId: string) => void;
  onDelete: (messageId: string) => void;
  onJumpToReply: (target: ReplyJumpTarget) => void;
  /** Set while messages are being picked for deletion: a click on a message then ticks it. */
  selectedIds?: ReadonlySet<string> | null;
  onToggleSelect?: (messageId: string) => void;
}

export const MessageList = memo(function MessageList({
  messages,
  highlightSeq,
  selfName,
  avatarIds,
  onAttach,
  onDelete,
  onJumpToReply,
  selectedIds,
  onToggleSelect,
}: MessageListProps) {
  const self = selfName.trim();
  const byId = new Map(messages.map((m) => [m.id, m]));
  const rows: ReactNode[] = [];
  let prev: MessageRecord | null = null;

  const checkSelf = (name: string) => {
    const trimmed = name.trim();
    return self !== '' && (trimmed === self || trimmed === '本人');
  };

  for (let idx = 0; idx < messages.length; idx++) {
    const m = messages[idx];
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
          reply={resolveReply(m, messages, idx, byId)}
          hasAvatar={avatarIds.has(m.sender.id)}
          isSelf={isSelf}
          isGrouped={isGrouped}
          isHighlighted={m.seq === highlightSeq}
          onAttach={onAttach}
          onDelete={onDelete}
          onJumpToReply={onJumpToReply}
          selected={selectedIds ? selectedIds.has(m.id) : undefined}
          onToggleSelect={onToggleSelect}
        />
      )
    );
  }
  return rows;
});

interface ResolvedReply {
  quote: string;
  jump: ReplyJumpTarget;
}

/** Resolve `reply_to` (either authoritative `line_<id>` or quoted text `"Sender: Text"`) to both
 * display text and a clickable jump target. */
function resolveReply(
  m: MessageRecord,
  messages: MessageRecord[],
  currentIdx: number,
  byId: Map<string, MessageRecord>
): ResolvedReply | null {
  const replyTo = m.reply_to?.trim();
  if (!replyTo) return null;

  if (replyTo.startsWith('line_')) {
    const original = byId.get(replyTo);
    if (original) {
      return {
        quote: `${original.sender.display_name}: ${original.text ?? `[${original.type}]`}`,
        jump: { targetSeq: original.seq, targetId: original.id },
      };
    }
    const fallbackQuote = m.raw?.reply_quote?.trim() || replyTo;
    return {
      quote: fallbackQuote,
      jump: { targetId: replyTo, quoteText: m.raw?.reply_quote?.trim() || undefined },
    };
  }

  // Legacy / DOM quote text (`"Sender: Snippet"` or multi-line `"Sender\nSnippet"`):
  let wantedSender = '';
  let wantedSnippet = replyTo;
  const colonIdx = replyTo.indexOf(':');
  const newlineIdx = replyTo.indexOf('\n');
  if (colonIdx > 0 && (newlineIdx === -1 || colonIdx < newlineIdx)) {
    wantedSender = replyTo.slice(0, colonIdx).trim();
    wantedSnippet = replyTo.slice(colonIdx + 1).trim();
  } else if (newlineIdx > 0) {
    wantedSender = replyTo.slice(0, newlineIdx).trim();
    wantedSnippet = replyTo.slice(newlineIdx + 1).trim();
  }

  if (wantedSnippet) {
    const needle = wantedSnippet.slice(0, 28);
    for (let j = currentIdx - 1; j >= 0; j--) {
      const cand = messages[j];
      if (
        wantedSender &&
        cand.sender.display_name.trim() !== wantedSender &&
        cand.sender.display_name.trim() !== '本人'
      ) {
        continue;
      }
      if (cand.text && cand.text.includes(needle)) {
        return {
          quote: replyTo,
          jump: { targetSeq: cand.seq, targetId: cand.id, quoteText: wantedSnippet },
        };
      }
    }
  }

  return {
    quote: replyTo,
    jump: { quoteText: wantedSnippet || replyTo },
  };
}

interface MessageRowProps {
  message: MessageRecord;
  reply: ResolvedReply | null;
  hasAvatar: boolean;
  isSelf: boolean;
  isGrouped: boolean;
  isHighlighted: boolean;
  onAttach: (messageId: string) => void;
  onDelete: (messageId: string) => void;
  onJumpToReply: (target: ReplyJumpTarget) => void;
  /** `undefined` outside selection mode. */
  selected?: boolean;
  onToggleSelect?: (messageId: string) => void;
}

function MessageRow({
  message: m,
  reply,
  hasAvatar,
  isSelf,
  isGrouped,
  isHighlighted,
  onAttach,
  onDelete,
  onJumpToReply,
  selected,
  onToggleSelect,
}: MessageRowProps) {
  const { t } = useApp();
  const [avatarFailed, setAvatarFailed] = useState(false);
  const classes = ['msg-row'];
  if (isSelf) classes.push('self');
  if (isGrouped) classes.push('grouped');
  if (isHighlighted) classes.push('highlighted');
  const selecting = selected !== undefined;
  if (selecting) classes.push('selecting');
  if (selected) classes.push('selected');
  const [initial = '?'] = m.sender.display_name.trim();

  return (
    <div
      id={`msg-seq-${m.seq}`}
      className={classes.join(' ')}
      // In selection mode the whole row is the tick box; what is inside it does not react.
      onClickCapture={
        selecting
          ? (e) => {
              e.preventDefault();
              e.stopPropagation();
              onToggleSelect?.(m.id);
            }
          : undefined
      }
    >
      {selecting && (
        <input
          type="checkbox"
          className="msg-select-box"
          checked={selected}
          readOnly
          aria-label={t.selectMessage}
        />
      )}
      {!isSelf &&
        (isGrouped ? (
          <div className="avatar-spacer" />
        ) : hasAvatar && !avatarFailed ? (
          <img
            className="avatar avatar-img"
            src={buildAvatarUrl(m.sender.id)}
            alt={m.sender.display_name}
            loading="lazy"
            onError={() => setAvatarFailed(true)}
          />
        ) : (
          <div className="avatar">{initial.toUpperCase()}</div>
        ))}
      <div className="msg-body-col">
        {!isSelf && !isGrouped && (
          <div className="msg-sender-header">{m.sender.display_name}</div>
        )}
        <div className="bubble-line">
          <div className="msg-bubble">
            {reply && (
              <button
                type="button"
                className="reply-quote-box"
                onClick={() => onJumpToReply(reply.jump)}
              >
                ↩ {reply.quote}
              </button>
            )}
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
          {!selecting && (
          <button
            type="button"
            className="msg-delete-btn"
            title={t.deleteMessage}
            aria-label={t.deleteMessage}
            onClick={() => onDelete(m.id)}
          >
            <Trash2 size={13} />
          </button>
          )}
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
              <span className="msg-badge">{t.expiredVideoPreviewBadge}</span>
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
            {t.saveFileCopy}
          </button>
        </div>
      );
  }
}
