import { useCallback, useEffect, useState } from 'react';
import {
  api,
  BackupSource,
  CollectorStatus,
  LineAppDevice,
  LineAppMethod,
  LineAppStatus,
} from '../../api';
import { useApp } from '../../AppContext';
import { CollectorController } from '../../hooks/useCollector';
import { formatTimestamp } from '../../lib/format';

interface SourceCardProps {
  collector: CollectorStatus;
  collectorCtl: CollectorController;
}

const row = {
  display: 'flex',
  flexWrap: 'wrap',
  alignItems: 'center',
  gap: 10,
  fontSize: 14,
  marginTop: 10,
} as const;

/** Where automatic backups come from: LINE's Chrome extension, or the LINE app itself. */
export function SourceCard({
  collector,
  collectorCtl: { updateConfig },
}: SourceCardProps) {
  const { t } = useApp();
  const cfg = collector.config;
  const sources: BackupSource[] = cfg.sources?.length
    ? cfg.sources
    : [cfg.source ?? 'chrome_extension'];
  const devices: LineAppDevice[] = cfg.line_app_devices?.length
    ? cfg.line_app_devices
    : [cfg.line_app_device ?? 'computer'];
  const both = devices.includes('computer') && devices.includes('android');
  const withAndroid = devices.includes('android');
  // What is offered goes by the phone as soon as one is read: it can do more.
  const device: LineAppDevice = withAndroid ? 'android' : 'computer';
  const method: LineAppMethod = cfg.line_app_method ?? 'auto';
  const [status, setStatus] = useState<LineAppStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [serial, setSerial] = useState(cfg.line_app_android_serial ?? '');
  const fromApp = sources.includes('line_app');
  const fromChrome = sources.includes('chrome_extension');
  // Sources are ticked on and off; the last one stays.
  const toggle = (source: BackupSource) => {
    const next = sources.includes(source)
      ? sources.filter((s) => s !== source)
      : [...sources, source];
    if (next.length === 0) return;
    // The LINE app first: older settings know one source only.
    const first = next.includes('line_app') ? 'line_app' : next[0];
    void updateConfig({ sources: next, source: first });
  };
  const running = status?.running ?? false;

  const refresh = useCallback(async () => {
    try {
      setStatus(await api.getLineAppStatus());
    } catch {
      // The status is shown when it can be had; the card works without it.
    }
  }, []);

  useEffect(() => {
    if (!fromApp) return;
    void refresh();
    const timer = window.setInterval(() => void refresh(), running ? 2000 : 15000);
    return () => window.clearInterval(timer);
  }, [fromApp, running, refresh]);

  const backUpNow = async () => {
    setError(null);
    try {
      setStatus(await api.syncLineApp());
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  };

  const steer = async (what: 'pause' | 'resume' | 'stop') => {
    setError(null);
    try {
      setStatus(await api.steerLineApp(what));
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  };
  const paused = running && (status?.paused ?? false);

  // What the device cannot do is not offered.
  const methods: LineAppMethod[] =
    device === 'android'
      ? ['auto', 'files', 'export', 'screen', 'ocr']
      : ['auto', 'export', 'screen'];
  const methodNames: Record<LineAppMethod, string> = {
    auto: t.sourceMethodAuto,
    export: t.sourceMethodExport,
    screen: t.sourceMethodScreen,
    files: t.sourceMethodFiles,
    ocr: t.sourceMethodOcr,
  };
  const run = status?.run ?? null;

  return (
    <div className="card" style={{ marginBottom: 16 }}>
      <h3 style={{ marginTop: 0, marginBottom: 4 }}>{t.sourceTitle}</h3>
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
                  // A way of reading the other device does not have falls back to the best.
                  line_app_method:
                    next === 'computer' && (method === 'files' || method === 'ocr')
                      ? 'auto'
                      : method,
                });
              }}
            >
              <option value="computer">{t.sourceDeviceComputer}</option>
              <option value="android">{t.sourceDeviceAndroid}</option>
              <option value="both">{t.sourceDeviceBoth}</option>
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
          <div style={row}>
            <span>{t.sourceMethod}</span>
            <select
              className="select"
              value={methods.includes(method) ? method : 'auto'}
              onChange={(e) =>
                void updateConfig({ line_app_method: e.target.value as LineAppMethod })
              }
            >
              {methods.map((m) => (
                <option key={m} value={m}>
                  {methodNames[m]}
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
                {run.method && methodNames[run.method]
                  ? ` ${t.sourceUsedMethod.replace('{method}', methodNames[run.method].replace(/\s*[（(].*$/, ''))}`
                  : ''}
                {run.failed_chats > 0
                  ? ` ${t.sourceFailedChats.replace('{n}', String(run.failed_chats))}`
                  : ''}
              </span>
            )}
          </div>
          {run?.note && (
            <p style={{ color: 'var(--text-muted)', fontSize: 13, margin: '8px 0 0' }}>
              {t.sourceReaderNote.replace('{text}', run.note)}
            </p>
          )}
          {(error || (run && !running && run.error)) && (
            <p style={{ color: 'var(--danger, #c0392b)', fontSize: 13, margin: '8px 0 0' }}>
              {error ?? run?.error}
            </p>
          )}
        </>
      )}
    </div>
  );
}
