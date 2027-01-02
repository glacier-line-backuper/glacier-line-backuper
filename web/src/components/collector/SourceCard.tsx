import { useState } from 'react';
import {
  BackupSource,
  CollectorConfig,
  CollectorStatus,
  LineAppDevice,
  LineAppMethod,
  LineAppRun,
} from '../../api';
import { useApp } from '../../AppContext';
import { CollectorController } from '../../hooks/useCollector';
import { LineAppController } from '../../hooks/useLineApp';
import { formatTimestamp } from '../../lib/format';
import { sourcesOf, sourcesPatch } from '../../lib/sources';

interface SourceCardProps {
  collector: CollectorStatus;
  collectorCtl: CollectorController;
  lineApp: LineAppController;
}

const row = {
  display: 'flex',
  flexWrap: 'wrap',
  alignItems: 'center',
  gap: 10,
  fontSize: 14,
  marginTop: 10,
} as const;

export const ANDROID_ONLY = {
  line_app_device: 'android',
  line_app_devices: [],
} satisfies Partial<CollectorConfig>;

/** Where automatic backups come from: LINE's Chrome extension, or the LINE app itself. */
export function SourceCard({
  collector,
  collectorCtl: { updateConfig },
  lineApp: { status, sync, steer: steerRun },
}: SourceCardProps) {
  const { t } = useApp();
  const cfg = collector.config;
  const sources = sourcesOf(cfg);
  const devices: LineAppDevice[] = cfg.line_app_devices?.length
    ? cfg.line_app_devices
    : [cfg.line_app_device ?? 'computer'];
  const both = devices.includes('computer') && devices.includes('android');
  const withAndroid = devices.includes('android');
  // What is offered goes by the phone as soon as one is read: it can do more.
  const device: LineAppDevice = withAndroid ? 'android' : 'computer';
  const method: LineAppMethod = cfg.line_app_method ?? 'auto';
  const [error, setError] = useState<string | null>(null);
  const [serial, setSerial] = useState(cfg.line_app_android_serial ?? '');
  const [recognizer, setRecognizer] = useState(cfg.line_app_recognizer ?? '');
  const fromApp = sources.includes('line_app');
  const fromChrome = sources.includes('chrome_extension');
  const nowhere = status?.computer === false && devices.includes('computer');
  // Sources are ticked on and off; the last one stays.
  const toggle = (source: BackupSource) => {
    const next = sources.includes(source)
      ? sources.filter((s) => s !== source)
      : [...sources, source];
    if (next.length === 0) return;
    void updateConfig({
      ...sourcesPatch(next),
      // Where there is no LINE app to read, it is an Android device that is meant.
      ...(source === 'line_app' && nowhere ? ANDROID_ONLY : {}),
    });
  };
  const running = status?.running ?? false;

  const backUpNow = async (unchecked = false) => {
    setError(null);
    try {
      await sync(unchecked);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  };

  const versionNote = ({ version, before, outcome }: NonNullable<LineAppRun['version_check']>) =>
    t.lineVersionChanged.replace('{before}', before).replace('{version}', version) +
    {
      passed: t.lineVersionPassed,
      failed: t.lineVersionFailed,
      not_compared: t.lineVersionNotCompared,
    }[outcome];

  const steer = async (what: 'pause' | 'resume' | 'stop') => {
    setError(null);
    try {
      await steerRun(what);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  };
  const paused = running && (status?.paused ?? false);

  // What the device cannot do is not offered.
  const methodNames: Record<LineAppMethod, string> = {
    auto: t.sourceMethodAuto,
    export: t.sourceMethodExport,
    screen: t.sourceMethodScreen,
    picture: t.sourceMethodPicture,
    files: t.sourceMethodFiles,
    ocr: t.sourceMethodOcr,
  };
  const offered: Record<LineAppDevice, LineAppMethod[]> = {
    computer: ['export', 'screen', 'picture'],
    android: ['files', 'export', 'screen', 'picture', 'ocr'],
  };
  /** The ways in use on a device; none is the choice of the best one. */
  const chosen = (which: LineAppDevice): LineAppMethod[] => {
    const own =
      which === 'android' && cfg.line_app_android_methods?.length
        ? cfg.line_app_android_methods
        : cfg.line_app_methods?.length
          ? cfg.line_app_methods
          : [method];
    return own.filter((m) => offered[which].includes(m));
  };
  const choose = (which: LineAppDevice, next: LineAppMethod[]) => {
    // Reading everything from pictures is only there alone: the last choice counts.
    const alone = next.includes('ocr') && next[next.length - 1] === 'ocr';
    const allowed = next.filter((m) => next.length === 1 || (m === 'ocr') === alone);
    const methods = allowed.length > 0 ? allowed : (['auto'] as LineAppMethod[]);
    void updateConfig(
      which === 'computer'
        ? {
            line_app_methods: methods,
            // The other device keeps what it had, now that this one goes its own way.
            line_app_android_methods: cfg.line_app_android_methods?.length
              ? cfg.line_app_android_methods
              : cfg.line_app_methods?.length
                ? cfg.line_app_methods
                : [method],
          }
        : { line_app_android_methods: methods }
    );
  };
  const usesPictures = devices.some((which) =>
    chosen(which).some((m) => m === 'picture' || m === 'ocr')
  );
  const usedMethods = (words: string) =>
    words
      .split('+')
      .map((word) => methodNames[word as LineAppMethod] ?? '')
      .map((name) => name.replace(/\s*[（(].*$/, ''))
      .filter(Boolean)
      .join(' + ');
  const run = status?.run ?? null;

  return (
    <div id="backup-source" className="card" style={{ marginBottom: 16 }}>
      <h3 style={{ marginTop: 0, marginBottom: 4 }}>{t.sourceTitle}</h3>
      <p style={{ fontSize: 13, color: 'var(--text-muted)', margin: 0 }}>{t.importAdvice}</p>
      <div style={row}>
        <label style={{ display: 'flex', alignItems: 'center', gap: 6, cursor: 'pointer' }}>
          <input
            type="checkbox"
            checked={fromChrome}
            disabled={fromChrome && !fromApp}
            onChange={() => toggle('chrome_extension')}
          />
          <span>{t.sourceChrome}</span>
        </label>
        <label style={{ display: 'flex', alignItems: 'center', gap: 6, cursor: 'pointer' }}>
          <input
            type="checkbox"
            checked={fromApp}
            disabled={fromApp && !fromChrome}
            onChange={() => toggle('line_app')}
          />
          <span>{t.sourceLineApp}</span>
        </label>
      </div>

      {fromApp && (
        <>
          <div style={row}>
            <span>{t.sourceDevice}</span>
            <select
              className="select"
              value={both ? 'both' : device}
              onChange={(e) => {
                const next = e.target.value as LineAppDevice | 'both';
                void updateConfig({
                  line_app_device: next === 'both' ? 'computer' : next,
                  line_app_devices: next === 'both' ? ['computer', 'android'] : [],
                });
              }}
            >
              <option value="computer" disabled={status?.computer === false}>{t.sourceDeviceComputer}</option>
              <option value="android">{t.sourceDeviceAndroid}</option>
              <option value="both" disabled={status?.computer === false}>{t.sourceDeviceBoth}</option>
            </select>
            {device === 'android' && (
              <input
                className="input"
                style={{ width: 220 }}
                placeholder={t.sourceSerialPlaceholder}
                value={serial}
                onChange={(e) => setSerial(e.target.value)}
                onBlur={() => {
                  const next = serial.trim() || null;
                  if (next !== (cfg.line_app_android_serial ?? null)) {
                    void updateConfig({ line_app_android_serial: next });
                  }
                }}
              />
            )}
          </div>
          {nowhere && (
            <p role="alert" style={{ color: 'var(--danger, #c0392b)', fontSize: 13, margin: '8px 0 0' }}>
              {t.sourceComputerNotHere}
            </p>
          )}
          {devices.map((which) => (
            <fieldset key={which} className="method-set">
              <legend>
                {t.sourceMethod}
                {both &&
                  ` · ${which === 'android' ? t.sourceDeviceAndroid : t.sourceDeviceComputer}`}
              </legend>
              <label>
                <input
                  type="checkbox"
                  checked={chosen(which).length === 0}
                  onChange={() => choose(which, [])}
                />
                <span>{t.sourceMethodAuto}</span>
              </label>
              {offered[which].map((m) => (
                <label key={m}>
                  <input
                    type="checkbox"
                    checked={chosen(which).includes(m)}
                    onChange={() =>
                      choose(
                        which,
                        chosen(which).includes(m)
                          ? chosen(which).filter((other) => other !== m)
                          : [...chosen(which), m]
                      )
                    }
                  />
                  <span>{methodNames[m]}</span>
                  {(m === 'picture' || m === 'ocr') && (
                    <span className="msg-badge">{t.experimentalBadge}</span>
                  )}
                </label>
              ))}
            </fieldset>
          ))}
          <p style={{ fontSize: 13, color: 'var(--text-muted)', margin: '6px 0 0' }}>
            {t.sourceMethodsHint}
          </p>
          {usesPictures && (
            <div style={row}>
              <span>{t.recognizerLabel}</span>
              <input
                className="input"
                style={{ width: 260 }}
                placeholder="http://127.0.0.1:8000"
                value={recognizer}
                onChange={(e) => setRecognizer(e.target.value)}
                onBlur={() => {
                  const next = recognizer.trim() || null;
                  if (next !== (cfg.line_app_recognizer ?? null)) {
                    void updateConfig({ line_app_recognizer: next });
                  }
                }}
              />
              {!recognizer.trim() && (
                <span role="alert" style={{ color: 'var(--danger, #c0392b)', fontSize: 13 }}>
                  {t.recognizerMissing}
                </span>
              )}
            </div>
          )}
          <div style={row}>
            <label style={{ display: 'flex', alignItems: 'center', gap: 6, cursor: 'pointer' }}>
              <input
                type="checkbox"
                checked={cfg.line_app_keep_screens ?? false}
                onChange={(e) => void updateConfig({ line_app_keep_screens: e.target.checked })}
              />
              <span>{t.keepScreensLabel}</span>
            </label>
          </div>
          {status?.background && devices.includes('computer') && (
            <div style={row}>
              <label style={{ display: 'flex', alignItems: 'center', gap: 6, cursor: 'pointer' }}>
                <input
                  type="checkbox"
                  checked={cfg.line_app_keepsakes ?? false}
                  onChange={(e) => void updateConfig({ line_app_keepsakes: e.target.checked })}
                />
                <span>{t.keepsakesReadLabel}</span>
              </label>
            </div>
          )}
          {status?.background && devices.includes('computer') && (
            <div style={row}>
              <label style={{ display: 'flex', alignItems: 'center', gap: 6, cursor: 'pointer' }}>
                <input
                  type="checkbox"
                  checked={cfg.line_app_background ?? false}
                  onChange={(e) => void updateConfig({ line_app_background: e.target.checked })}
                />
                <span>{t.backgroundLabel}</span>
              </label>
            </div>
          )}
          <div style={row}>
            <span>{t.chatMinutesLabel}</span>
            <select
              className="select"
              value={cfg.line_app_chat_minutes ?? ''}
              onChange={(e) =>
                void updateConfig({ line_app_chat_minutes: Number(e.target.value) || null })
              }
            >
              <option value="">{t.chatMinutesNone}</option>
              {[5, 10, 20, 40, 90].map((n) => (
                <option key={n} value={n}>
                  {t.chatMinutesOption.replace('{n}', String(n))}
                </option>
              ))}
            </select>
          </div>
          <p style={{ fontSize: 13, color: 'var(--text-muted)', margin: '10px 0 0' }}>
            {both
              ? `${t.sourceHintBoth} ${t.sourceHintComputer} ${t.sourceHintAndroid}`
              : device === 'android'
                ? t.sourceHintAndroid
                : t.sourceHintComputer}
          </p>

          <div style={{ ...row, marginTop: 14 }}>
            <button
              type="button"
              className="btn btn-primary"
              disabled={running || status?.available === false}
              onClick={() => void backUpNow()}
            >
              {paused ? t.sourcePaused : running ? t.sourceRunning : t.sourceBackUpNow}
            </button>
            {running && (
              <>
                <button
                  type="button"
                  className="btn"
                  onClick={() => void steer(paused ? 'resume' : 'pause')}
                >
                  {paused ? t.sourceResume : t.sourcePause}
                </button>
                <button type="button" className="btn" onClick={() => void steer('stop')}>
                  {t.sourceStop}
                </button>
                {run && (
                  <span style={{ color: 'var(--text-muted)', fontSize: 13 }}>
                    {run.total
                      ? t.sourceProgressOf
                          .replace('{done}', String(run.chats + run.failed_chats))
                          .replace('{total}', String(run.total))
                      : t.sourceProgress.replace('{done}', String(run.chats + run.failed_chats))}
                  </span>
                )}
              </>
            )}
            {status?.available === false && (
              <span style={{ color: 'var(--danger, #c0392b)', fontSize: 13 }}>
                {t.sourceReaderMissing}
              </span>
            )}
            {run && !running && run.finished_at && !run.error && (
              <span style={{ color: 'var(--text-muted)', fontSize: 13 }}>
                {t.sourceLastRun
                  .replace('{time}', formatTimestamp(run.finished_at))
                  .replace('{chats}', String(run.chats))
                  .replace('{added}', String(run.messages_added))}
                {run.files_added
                  ? ` ${t.sourceFilesAdded.replace('{n}', String(run.files_added))}`
                  : ''}
                {run.method && usedMethods(run.method)
                  ? ` ${t.sourceUsedMethod.replace('{method}', usedMethods(run.method))}`
                  : ''}
                {run.chats_not_read
                  ? ` ${t.sourceNotRead.replace('{n}', String(run.chats_not_read))}`
                  : ''}
                {run.chats_unread
                  ? ` ${t.sourceUnreadLeft.replace('{n}', String(run.chats_unread))}`
                  : ''}
                {run.line_was_full ? ` ${t.sourceLineFull}` : ''}
                {run.chats_not_reached
                  ? ` ${t.sourceNotReached.replace('{n}', String(run.chats_not_reached))}`
                  : ''}
                {run.chats_silent
                  ? ` ${t.sourceSilent.replace('{n}', String(run.chats_silent))}`
                  : ''}
                {run.messages_left_out
                  ? ` ${t.sourceLeftOut.replace('{n}', String(run.messages_left_out))}`
                  : ''}
                {run.failed_chats > 0
                  ? ` ${t.sourceFailedChats.replace('{n}', String(run.failed_chats))}`
                  : ''}
              </span>
            )}
          </div>
          {run?.version_check && (
            <p style={{ color: 'var(--text-muted)', fontSize: 13, margin: '8px 0 0' }}>
              {versionNote(run.version_check)}{' '}
              {run.version_check.outcome === 'failed' && !running && (
                <button type="button" className="link-btn" onClick={() => void backUpNow(true)}>
                  {t.lineVersionAnyway}
                </button>
              )}
            </p>
          )}
          {run?.note && (
            <p style={{ color: 'var(--text-muted)', fontSize: 13, margin: '8px 0 0' }}>
              {t.sourceReaderNote.replace('{text}', run.note)}
            </p>
          )}
          {(error ||
            // The note about the new version has told it.
            (run && !running && run.error && run.version_check?.outcome !== 'failed')) && (
            <p style={{ color: 'var(--danger, #c0392b)', fontSize: 13, margin: '8px 0 0' }}>
              {error ?? run?.error}
            </p>
          )}
        </>
      )}
    </div>
  );
}
