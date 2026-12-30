import { ChatCoverage, MessageRecord, Reading, ReadingMethod } from '../api';
import { MessageDict } from '../i18n';

/** What a chat shows: the settled message, every version of it, or what one source told. */
export type ReadingView = 'merge' | 'side_by_side' | ReadingMethod;

/** Whether the source says something else than the message shows. */
export function saysOtherwise(reading: Reading): boolean {
  return (
    reading.timestamp !== undefined ||
    reading.sender !== undefined ||
    reading.type !== undefined ||
    reading.text !== undefined
  );
}

export function sourcesDiffer(message: MessageRecord): boolean {
  return message.readings?.some(saysOtherwise) ?? false;
}

export function isTimeTold(message: MessageRecord): boolean {
  return !message.readings?.length || message.readings.some((r) => !r.untold?.includes('time'));
}

export function isSenderTold(message: MessageRecord): boolean {
  return message.sender.id !== 'unknown';
}

/** The ways this message was read; older backups wrote down only where it came from. */
export function methodsOf(message: MessageRecord): ReadingMethod[] {
  if (message.readings?.length) {
    return Array.from(new Set(message.readings.map((r) => r.source.method)));
  }
  switch (message.source) {
    case 'txt-import':
      return ['txt-export'];
    case 'line-pc':
    case 'wine':
      return ['ui-tree'];
    case 'bot':
      return ['bot'];
    default:
      return ['chrome-ext'];
  }
}

/** The message the way `reading` tells it. */
export function asReadBy(message: MessageRecord, reading: Reading): MessageRecord {
  const type = reading.type ?? message.type;
  return {
    ...message,
    timestamp: reading.timestamp ?? message.timestamp,
    sender:
      reading.sender ??
      (reading.untold?.includes('sender') ? { id: 'unknown', display_name: '' } : message.sender),
    type,
    text: reading.text ?? message.text,
    media: reading.type === undefined ? message.media : null,
    readings: [reading],
  };
}

export function methodName(method: ReadingMethod, t: MessageDict): string {
  return {
    'txt-export': t.readByTxt,
    'ui-tree': t.readByTree,
    recognition: t.readByRecognition,
    'line-files': t.readByFiles,
    'chrome-ext': t.readByChrome,
    bot: t.readByBot,
    other: t.readByOther,
  }[method] ?? t.readByOther;
}

const PLATFORMS = { windows: 'Windows', macos: 'macOS', android: 'Android', ios: 'iOS' } as const;

export function readingLabel(reading: Reading, t: MessageDict): string {
  const platform = PLATFORMS[reading.source.platform as keyof typeof PLATFORMS];
  const name = methodName(reading.source.method, t);
  return platform ? `${name} · ${platform}` : name;
}

/** How far back a chat was read, or nothing where its beginning is certain. */
export function readBackNote(coverage: ChatCoverage, t: MessageDict): string {
  const date = coverage.read_back_to?.slice(0, 10) ?? '—';
  if (!coverage.whole) {
    return t.coverageBackTo
      .replace('{date}', date)
      .replace('{why}', endedReason(coverage.ended, t));
  }
  if (!coverage.beginning_of) return '';
  const device =
    PLATFORMS[coverage.beginning_of as keyof typeof PLATFORMS] ?? coverage.beginning_of;
  return t.coverageDevice.replace('{date}', date).replace('{device}', device);
}

/** Why a reading did not go back to the beginning of the chat. */
export function endedReason(ended: string | undefined, t: MessageDict): string {
  switch (ended) {
    case 'since':
    case 'lines':
      return t.endedSince;
    case 'limit':
    case 'time':
      return t.endedLimit;
    case 'this_computer':
      return t.endedComputer;
    case 'memory':
      return t.endedMemory;
    case 'stopped':
    case 'left':
      return t.endedStopped;
    case 'lost_app':
    case 'unreadable':
    case 'stuck':
    case 'words':
    case 'failed':
      return t.endedTrouble;
    default:
      return '';
  }
}
