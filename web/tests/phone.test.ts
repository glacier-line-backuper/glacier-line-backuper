import assert from 'node:assert/strict';
import { test } from 'node:test';
import { demoPhone, isBusy, parsePhoneState } from '../src/lib/phone.ts';

test('what the app says is taken as far as it is understood', () => {
  const nothing = { phase: 'idle', chat: '', done: 0, total: 0, lines: 0, note: '' };
  for (const said of ['', 'null', '[]', '{"phase":"dancing","done":-1,"chat":7}']) {
    assert.deepEqual(parsePhoneState(said), nothing);
  }
  const told = { phase: 'reading', chat: 'Choir', done: 2, total: 9, lines: 314, note: 'x' };
  assert.deepEqual(parsePhoneState(JSON.stringify(told)), told);
});

test('the reader of the demo goes through its chats and can be stopped', () => {
  let now = 0;
  const phone = demoPhone(() => now);
  const phase = () => parsePhoneState(phone.state()).phase;
  assert.equal(phase(), 'idle');
  phone.start();
  assert.equal(phase(), 'waiting');
  now = 6000;
  assert.equal(parsePhoneState(phone.state()).done, 1);
  assert.ok(isBusy(phase()));
  now = 60_000;
  assert.equal(phase(), 'done');
  phone.start();
  now += 2000;
  phone.stop();
  now += 1000;
  assert.equal(phase(), 'done');
  phone.exportBackup();
  assert.equal(phase(), 'exporting');
});
