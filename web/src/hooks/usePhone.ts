import { useCallback, useEffect, useRef, useState } from 'react';
import { isBusy, parsePhoneState, phoneBridge, PhoneState } from '../lib/phone';

const BUSY_POLL_MS = 1000;
const IDLE_POLL_MS = 5000;

export interface PhoneController {
  state: PhoneState;
  start: () => void;
  stop: () => void;
  openSettings: () => void;
  exportBackup: () => void;
}

/** The reader of the phone these pages are shown on, `null` everywhere else. */
export function usePhone(onRead: () => void): PhoneController | null {
  const [bridge] = useState(phoneBridge);
  const [state, setState] = useState<PhoneState>(() => parsePhoneState(bridge?.state() ?? ''));
  const wasReading = useRef(false);
  const read = useRef(onRead);
  read.current = onRead;

  const look = useCallback(() => {
    if (bridge) setState(parsePhoneState(bridge.state()));
  }, [bridge]);

  const busy = isBusy(state.phase);
  useEffect(() => {
    if (!bridge) return;
    const timer = window.setInterval(look, busy ? BUSY_POLL_MS : IDLE_POLL_MS);
    document.addEventListener('visibilitychange', look);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener('visibilitychange', look);
    };
  }, [bridge, busy, look]);

  const reading = state.phase === 'reading' || state.phase === 'saving';
  useEffect(() => {
    if (wasReading.current && !reading) read.current();
    wasReading.current = reading;
  }, [reading]);

  if (!bridge) return null;
  const then = (action: () => void) => () => {
    action();
    look();
  };
  return {
    state,
    start: then(() => bridge.start()),
    stop: then(() => bridge.stop()),
    openSettings: then(() => bridge.openSettings()),
    exportBackup: then(() => bridge.exportBackup()),
  };
}
