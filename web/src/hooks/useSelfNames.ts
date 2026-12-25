import { useCallback } from 'react';
import { useStoredState } from './useStoredState';

export interface SelfNames {
  defaultSelf: string;
  setDefaultSelf: (name: string) => void;
  /** Use `name` as the default unless the user already has one. */
  adoptDefaultSelf: (name: string) => void;
  selfFor: (chatId: string) => string;
  setSelfFor: (chatId: string, name: string) => void;
}

/** Which display name is the user's own; decides on which side messages are shown. */
export function useSelfNames(): SelfNames {
  const [defaultSelf, setDefaultSelf] = useStoredState('glb.defaultSelfName', '');
  const [byChat, setByChat] = useStoredState<Record<string, string>>('glb.chatSelfMap', {});

  const adoptDefaultSelf = useCallback(
    (name: string) => setDefaultSelf((prev) => prev || name),
    [setDefaultSelf]
  );
  const selfFor = useCallback(
    (chatId: string) => byChat[chatId] ?? defaultSelf,
    [byChat, defaultSelf]
  );
  const setSelfFor = useCallback(
    (chatId: string, name: string) => {
      setByChat((prev) => ({ ...prev, [chatId]: name }));
      adoptDefaultSelf(name);
    },
    [setByChat, adoptDefaultSelf]
  );

  return { defaultSelf, setDefaultSelf, adoptDefaultSelf, selfFor, setSelfFor };
}
