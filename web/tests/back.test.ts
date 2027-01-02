import assert from 'node:assert/strict';
import { test } from 'node:test';
import { BackLevels } from '../src/lib/back.ts';

/** The history of a browser, which tells of a move only after it. */
function browser() {
  const entries = [0];
  let at = 0;
  const told: (() => void)[] = [];
  const levels: BackLevels = new BackLevels({
    depth: () => entries[at],
    push: (depth) => {
      entries.splice(++at, Infinity, depth);
    },
    go: (by) => {
      at += by;
      told.push(() => levels.moved());
    },
  });
  return {
    levels,
    at: () => at,
    tell: () => told.splice(0).forEach((tell) => tell()),
    back: () => {
      at -= 1;
      levels.moved();
    },
  };
}

test('back closes what lies on top, one level at a time', () => {
  const { levels, at, back } = browser();
  const closed: string[] = [];
  const open = (rank: number, name: string) => {
    const remove = levels.add({
      rank,
      close: () => {
        closed.push(name);
        remove();
      },
    });
  };
  // The page comes last, as it does where a chat is opened from another page.
  open(2, 'chat');
  open(1, 'page');
  levels.settle();
  open(6, 'picture');
  levels.settle();
  assert.equal(at(), 3);
  back();
  back();
  back();
  assert.deepEqual(closed, ['picture', 'chat', 'page']);
  assert.equal(at(), 0);
});

test('what is closed by its own button leaves no entry behind', () => {
  const { levels, at, tell } = browser();
  const remove = levels.add({ rank: 1, close: () => assert.fail('closed twice') });
  levels.settle();
  remove();
  levels.settle();
  // Something else opens before the browser has told of the way back.
  levels.add({ rank: 1, close: () => undefined });
  levels.settle();
  assert.equal(at(), 0);
  tell();
  assert.equal(at(), 1);
});
