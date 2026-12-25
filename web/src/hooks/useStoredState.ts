import { useCallback, useState } from 'react';

/**
 * State kept in web storage. Strings are stored as they are, everything else as JSON.
 * Use `sessionStorage` for view state that should survive tab changes but not a restart.
 */
export function useStoredState<T>(
  key: string,
  initial: T,
  storage: Storage = localStorage
): [T, (next: T | ((prev: T) => T)) => void] {
  const [value, setValue] = useState<T>(() => {
    const raw = storage.getItem(key);
    if (raw === null) return initial;
    if (typeof initial === 'string') return raw as T;
    try {
      return JSON.parse(raw) as T;
    } catch {
      return initial;
    }
  });

  const update = useCallback(
    (next: T | ((prev: T) => T)) => {
      setValue((prev) => {
        const resolved = next instanceof Function ? next(prev) : next;
        storage.setItem(
          key,
          typeof resolved === 'string' ? resolved : JSON.stringify(resolved)
        );
        return resolved;
      });
    },
    [key, storage]
  );

  return [value, update];
}
