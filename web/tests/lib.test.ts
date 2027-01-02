// Run with `npm test`: Node reads TypeScript by itself (22.18 and later).
import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { CollectorConfig, CollectorStatus, Note } from '../src/api.ts';
import { findNote, keptCard } from '../src/lib/keepsakes.ts';
import { messagesFor } from '../src/i18n.ts';
import { gapsToShow, sourcesOf, sourcesPatch } from '../src/lib/sources.ts';

const said = (text: string | null) =>
  keptCard({ text, timestamp: '2026-12-20T09:00:00+08:00', sender: { display_name: 'Amy' } });

test('a card tells which album or note it is about', () => {
  assert.deepEqual(said('2個項目已新增至相簿。, 顯示相簿'), { tab: 'albums' });
  assert.deepEqual(said('[相簿] 旅行'), { tab: 'albums', name: '旅行' });
  assert.deepEqual(said('[Album] Trip'), { tab: 'albums', name: 'Trip' });
  assert.deepEqual(said('[アルバム]'), { tab: 'albums', name: undefined });
  const note = { tab: 'notes', author: 'Amy', at: '2026-12-20T09:00:00+08:00' };
  assert.deepEqual(said('[記事本] 七點在車站'), note);
  assert.deepEqual(said('[Notes] At seven'), note);
});

test('what people say about albums is no card', () => {
  for (const text of ['我把 2個項目已新增至相簿', '相簿在哪', '[照片]', 'see [Album] Trip', '', null]) {
    assert.equal(said(text), null, String(text));
  }
});

test('the note of a card is the nearest one of its author', () => {
  const note = (id: string, author: string, at: string) => ({ id, author, at, text: '' }) as Note;
  const notes = [
    note('early', 'Amy', '2026-12-20T08:58:30+08:00'),
    note('other', 'Ben', '2026-12-20T09:00:00+08:00'),
    note('near', 'Amy', '2026-12-20T01:00:40Z'),
  ];
  const card = said('[Notes]')!;
  assert.equal(findNote(notes, card)?.id, 'near');
  assert.equal(findNote(notes.slice(1, 2), card), undefined);
  assert.equal(findNote(notes, { tab: 'notes', id: 'other' })?.id, 'other');
  assert.equal(findNote(notes, { tab: 'notes' }), undefined);
  assert.equal(findNote(notes, { tab: 'albums' }), undefined);
});

test('settings of before name one source, and none means the Chrome extension', () => {
  const config = (patch: Partial<CollectorConfig>) => patch as CollectorConfig;
  assert.deepEqual(sourcesOf(undefined), ['chrome_extension']);
  assert.deepEqual(sourcesOf(config({ source: 'line_app' })), ['line_app']);
  const both = sourcesPatch(['chrome_extension', 'line_app']);
  assert.equal(both.source, 'line_app');
  assert.deepEqual(sourcesOf(config(both)), ['chrome_extension', 'line_app']);
});

test('without the Chrome extension no one is asked to sign in to it again', () => {
  const open = { detected_at: '2026-12-20T09:00:00Z', resumed_at: null };
  const over = { detected_at: '2026-12-01T09:00:00Z', resumed_at: '2026-12-02T09:00:00Z' };
  const collector = (source: string) =>
    ({ gaps: [over, open], config: { source } }) as unknown as CollectorStatus;
  assert.equal(gapsToShow(collector('chrome_extension')).length, 2);
  assert.deepEqual(gapsToShow(collector('line_app')), [over]);
  assert.deepEqual(gapsToShow(null), []);
});

test('the app on a phone is not told of computers or Chrome', () => {
  for (const locale of ['zh-TW', 'en', 'ja', 'th']) {
    const words = messagesFor(locale, true);
    for (const said of [
      words.wizardStep1Desc,
      words.termsRisk,
      words.termsLogin,
      words.privacyEndpoint1,
      words.privacyEndpoint2,
    ]) {
      assert.doesNotMatch(said, /Chrome|電腦|computer|パソコン|คอมพิวเตอร์/);
    }
    assert.match(messagesFor(locale, false).termsLogin, /Chrome/);
  }
  assert.equal(messagesFor('xx', true).navOverview, messagesFor('zh-TW', false).navOverview);
});
