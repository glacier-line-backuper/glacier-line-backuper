import { useEffect, useRef, useState } from 'react';

/**
 * What the Back key of a phone closes.
 *
 * Whatever lies over something else (a chat over the list of chats, a picture over a chat) is a
 * level. There are as many entries in the browser's history as there are levels, so that Back,
 * also `WebView.goBack()`, closes the topmost one, and leaves the pages when none is left.
 */
export interface Past {
  /** How many levels the present entry of the history stands for. */
  depth(): number;
  push(depth: number): void;
  go(by: number): void;
}

interface Level {
  rank: number;
  close: () => void;
}

export class BackLevels {
  private levels: Level[] = [];
  /** On the way to another entry, which the browser tells of later. */
  private moving = false;

  private readonly past: Past;

  constructor(past: Past) {
    this.past = past;
  }

  /** A level is there, until what this returns is called. A higher rank lies over a lower one. */
  add(level: Level): () => void {
    this.levels = [...this.levels, level].sort((a, b) => a.rank - b.rank);
    return () => {
      this.levels = this.levels.filter((one) => one !== level);
    };
  }

  /** Bring the history in line with the levels. */
  settle(): void {
    if (this.moving) return;
    const depth = this.past.depth();
    for (let next = depth + 1; next <= this.levels.length; next++) this.past.push(next);
    if (depth > this.levels.length) {
      this.moving = true;
      this.past.go(this.levels.length - depth);
    }
  }

  /** The browser went to another entry: of the user's own doing, unless this class asked. */
  moved(): void {
    if (this.moving) {
      this.moving = false;
      this.settle();
      return;
    }
    for (const level of this.levels.slice(this.past.depth()).reverse()) level.close();
    // A way forward again leads nowhere.
    if (this.past.depth() > this.levels.length) this.settle();
  }
}

export const NARROW = '(max-width: 820px)';

/** Whether the pages are laid out for a phone. */
export function useNarrow(): boolean {
  const [narrow, setNarrow] = useState(() => window.matchMedia(NARROW).matches);
  useEffect(() => {
    const query = window.matchMedia(NARROW);
    const onChange = () => setNarrow(query.matches);
    onChange();
    query.addEventListener('change', onChange);
    return () => query.removeEventListener('change', onChange);
  }, []);
  return narrow;
}

let levels: BackLevels | null = null;
let settling: number | undefined;

function theLevels(): BackLevels {
  if (!levels) {
    const made = new BackLevels({
      depth: () => (history.state as { glbDepth?: number } | null)?.glbDepth ?? 0,
      push: (glbDepth) => history.pushState({ glbDepth }, ''),
      go: (by) => history.go(by),
    });
    window.addEventListener('popstate', () => made.moved());
    levels = made;
  }
  return levels;
}

/** Once all that changes together has changed: one level may give way to another. */
function settleSoon() {
  window.clearTimeout(settling);
  settling = window.setTimeout(() => theLevels().settle(), 0);
}

export const BACK_RANK = { page: 1, chat: 2, panel: 3, picking: 4, menu: 5, picture: 6 } as const;

/** While `open`, Back calls `close`, on a phone. */
export function useBack(rank: number, open: boolean, close: () => void): void {
  const narrow = useNarrow();
  const latest = useRef(close);
  latest.current = close;
  const active = open && narrow;
  useEffect(() => {
    if (!active) return;
    const remove = theLevels().add({ rank, close: () => latest.current() });
    settleSoon();
    return () => {
      remove();
      settleSoon();
    };
  }, [active, rank]);
}
