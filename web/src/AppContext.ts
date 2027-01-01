import { createContext, useContext } from 'react';
import { MessageDict } from './i18n';
import type { KeptTarget } from './lib/keepsakes';
import { MediaRef } from './lib/media';

export interface AppContextValue {
  t: MessageDict;
  /** Run a user action. Replaces the error banner by the action's own error, if any. */
  run: (action: () => Promise<unknown>) => Promise<void>;
  /** Like `run` for loading in the background: does not hide the error of a user action. */
  load: (action: () => Promise<unknown>) => Promise<void>;
  /** Run a save function from `lib/download` and tell the user where the file went. */
  download: (save: () => Promise<string | null>) => Promise<void>;
  showInfo: (message: string) => void;
  openChat: (chatId: string, seq?: number) => void;
  /** Open a chat with its albums or notes beside it. */
  openKept: (chatId: string, kept: KeptTarget) => void;
  /** Show where the source of automatic backups is chosen. */
  openSourceSetting: () => void;
  openLightbox: (item: MediaRef) => void;
}

export const AppContext = createContext<AppContextValue | null>(null);

export function useApp(): AppContextValue {
  const value = useContext(AppContext);
  if (!value) throw new Error('AppContext is missing');
  return value;
}
