/**
 * The phone's own reader, for the app on Android that shows these pages.
 *
 * Contract. Before the pages load, the app puts an object `window.GlbPhone` there
 * (`WebView.addJavascriptInterface(..., "GlbPhone")`). Its methods take nothing and return at
 * once; where they return something it is a string, as that is all such an object can hand over.
 *
 *   start()         Begin a backup. The app opens LINE and reads it; these pages are left.
 *                   Where the app is not yet allowed to read the screen, nothing begins and
 *                   `state()` says `not_allowed`.
 *   stop()          End the running backup. What was read is kept.
 *   state()         How the reader stands, as the JSON text of a `PhoneState`. Asked for every
 *                   second while something runs and every five seconds otherwise, and when the
 *                   pages come to the front again, so it has to be quick.
 *   openSettings()  The app's own settings: the permission to read the screen is given there.
 *   exportBackup()  Have the user choose where a copy of the whole backup is written (Android's
 *                   own dialog). How that goes is told by `state()` as well.
 *
 *   saveText(name, type, text)   May be missing. Write a text the pages made (an export of a
 *                   chat) into the phone's downloads and return where, '' where it did not go.
 *                   Everything else that is saved is an ordinary download from the server.
 *
 * Back: `WebView.canGoBack()` and `goBack()` close one thing after the other; where there is
 * nothing to go back to, the app is left. Besides these the WebView needs a chooser of files
 * (imports), a listener for downloads, and links of other addresses opened outside of it.
 *
 * All of the backup itself (chats, search, pictures) comes from the server at the pages' own
 * address, as everywhere else. The pages load it anew when `phase` leaves `reading` or `saving`.
 */
export interface PhoneBridge {
  start(): void;
  stop(): void;
  state(): string;
  openSettings(): void;
  exportBackup(): void;
  saveText?(name: string, type: string, text: string): string;
}

export const PHONE_PHASES = [
  /** Nothing runs. */
  'idle',
  /** The app is not allowed to read the screen: `openSettings()` leads to where it is. */
  'not_allowed',
  /** LINE is being opened, or is not in front: the reader waits for it. */
  'waiting',
  'reading',
  /** What was read is being put into the backup. */
  'saving',
  'done',
  /** `note` says why. */
  'failed',
  /** A copy of the backup is being written. */
  'exporting',
  'exported',
] as const;

export type PhonePhase = (typeof PHONE_PHASES)[number];

export interface PhoneState {
  phase: PhonePhase;
  /** The chat that is being read, '' for none. */
  chat: string;
  /** Chats that are read, and how many there are to read: 0 where that is not known. */
  done: number;
  total: number;
  /** Messages read in this run. */
  lines: number;
  /** A sentence for the user in the language of the phone, '' for none. */
  note: string;
}

declare global {
  interface Window {
    GlbPhone?: PhoneBridge;
  }
}

/** The bridge, where these pages are shown by the app. */
export function phoneBridge(): PhoneBridge | null {
  return typeof window === 'undefined' ? null : (window.GlbPhone ?? null);
}

/** What the app said of itself. Whatever is missing or not understood counts as nothing. */
export function parsePhoneState(said: string): PhoneState {
  let told: Record<string, unknown> = {};
  try {
    const value: unknown = JSON.parse(said);
    if (value && typeof value === 'object') told = value as Record<string, unknown>;
  } catch {
    // Told as an idle reader.
  }
  const count = (value: unknown) =>
    typeof value === 'number' && Number.isFinite(value) && value > 0 ? Math.floor(value) : 0;
  const words = (value: unknown) => (typeof value === 'string' ? value : '');
  return {
    phase: PHONE_PHASES.find((phase) => phase === told.phase) ?? 'idle',
    chat: words(told.chat),
    done: count(told.done),
    total: count(told.total),
    lines: count(told.lines),
    note: words(told.note),
  };
}

export function isBusy(phase: PhonePhase): boolean {
  return phase === 'waiting' || phase === 'reading' || phase === 'saving' || phase === 'exporting';
}

/** A reader that only acts as one, for the demo with `?phone=1` in its address. */
export function demoPhone(now: () => number = Date.now): PhoneBridge {
  const CHATS = ['Book club', 'Hiking', 'Family'];
  const SECONDS_A_CHAT = 4;
  let began: { at: number; what: 'read' | 'export' } | null = null;
  let stopped: PhoneState | null = null;
  const at = (): PhoneState => {
    const idle: PhoneState = { phase: 'idle', chat: '', done: 0, total: 0, lines: 0, note: '' };
    if (!began) return stopped ?? idle;
    const seconds = (now() - began.at) / 1000;
    if (began.what === 'export') {
      return { ...idle, phase: seconds < 2 ? 'exporting' : 'exported' };
    }
    if (seconds < 1) return { ...idle, phase: 'waiting', total: CHATS.length };
    const read = Math.floor((seconds - 1) / SECONDS_A_CHAT);
    const lines = Math.floor(Math.min(seconds - 1, CHATS.length * SECONDS_A_CHAT) * 37);
    const over = { ...idle, done: CHATS.length, total: CHATS.length, lines };
    if (read < CHATS.length) {
      return { ...over, phase: 'reading', chat: CHATS[read], done: read };
    }
    return { ...over, phase: read === CHATS.length ? 'saving' : 'done' };
  };
  return {
    start: () => {
      began = { at: now(), what: 'read' };
    },
    stop: () => {
      const last = at();
      began = null;
      stopped = { ...last, phase: 'done', chat: '' };
    },
    state: () => JSON.stringify(at()),
    openSettings: () => undefined,
    exportBackup: () => {
      began = { at: now(), what: 'export' };
    },
  };
}
