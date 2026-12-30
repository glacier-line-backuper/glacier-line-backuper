import { Images } from 'lucide-react';
import { MessageRecord, Reading } from '../api';
import { useApp } from '../AppContext';
import { formatTimeOnly } from '../lib/format';
import { asReadBy, isSenderTold, isTimeTold, readingLabel } from '../lib/readings';

interface VersionsProps {
  message: MessageRecord;
  /** The reading the bubble shows now; `null` for the settled message. */
  shown: number | null;
  onShow: (index: number | null) => void;
}

/** What each source says of a message they disagree on; a click shows that version above. */
export function Versions({ message, shown, onShow }: VersionsProps) {
  const { t } = useApp();
  const readings = message.readings ?? [];
  // Of each version only what they disagree on is told.
  const differ = {
    time: readings.some((r) => r.timestamp !== undefined),
    sender: readings.some((r) => r.sender !== undefined),
    content: readings.some((r) => r.text !== undefined || r.type !== undefined),
  };
  const whatItSays = (reading: Reading): string => {
    const told = asReadBy(message, reading);
    const parts: string[] = [];
    if (differ.time) parts.push(isTimeTold(told) ? formatTimeOnly(told.timestamp) : '--:--');
    if (differ.sender) {
      parts.push(isSenderTold(told) ? told.sender.display_name : t.unknownSender);
    }
    if (differ.content) {
      parts.push(told.text ?? `[${told.type}]`);
      if (reading.cut) parts.push(t.versionCut);
      if (reading.certainty !== undefined) {
        parts.push(t.versionCertainty.replace('{n}', String(reading.certainty)));
      }
    }
    return parts.join(' · ');
  };
  return (
    <div className="versions" role="group" aria-label={t.sourcesDiffer}>
      <div className="versions-title">{t.sourcesDiffer}</div>
      {readings.map((reading, index) => (
        <button
          key={index}
          type="button"
          className={`version ${shown === index ? 'shown' : ''}`}
          aria-pressed={shown === index}
          onClick={() => onShow(shown === index ? null : index)}
        >
          <span className="version-source">{readingLabel(reading, t)}</span>
          <span className="version-text">{whatItSays(reading)}</span>
        </button>
      ))}
    </div>
  );
}

/** Opens the kept pictures of the screen a message was read from. */
export function ScreensButton({ message }: { message: MessageRecord }) {
  const { t, openLightbox } = useApp();
  const screens = Array.from(new Set(message.readings?.flatMap((r) => r.screens ?? []) ?? []));
  if (screens.length === 0) return null;
  return (
    <>
      {screens.map((path, index) => (
        <button
          key={path}
          type="button"
          className="msg-screen-btn"
          title={t.showScreen}
          aria-label={t.showScreen}
          onClick={() =>
            openLightbox({
              chatId: message.chat_id,
              seq: message.seq,
              title: `${t.showScreen}${screens.length > 1 ? ` ${index + 1}/${screens.length}` : ''}`,
              path,
              kind: 'image',
            })
          }
        >
          <Images size={13} />
        </button>
      ))}
    </>
  );
}
