import { Download, RefreshCw, Settings, Square } from 'lucide-react';
import { useApp } from '../AppContext';
import { PhoneController } from '../hooks/usePhone';
import { MessageDict } from '../i18n';
import { isBusy, PhoneState } from '../lib/phone';

function inWords({ phase, chat }: PhoneState, t: MessageDict): string {
  switch (phase) {
    case 'not_allowed':
      return t.phoneNotAllowed;
    case 'waiting':
      return t.phoneWaiting;
    case 'reading':
      return t.phoneReading.replace('{chat}', () => chat || '…');
    case 'saving':
      return t.phoneSaving;
    case 'done':
      return t.phoneDone;
    case 'failed':
      return t.phoneFailed;
    case 'exporting':
      return t.phoneExporting;
    case 'exported':
      return t.phoneExported;
    case 'idle':
      return '';
  }
}

/** The backup by the phone itself: how it stands, begin and end, and with `whole` the rest. */
export function PhoneCard({ phone, whole = false }: { phone: PhoneController; whole?: boolean }) {
  const { t } = useApp();
  const { state } = phone;
  const { phase, done, total, lines, note } = state;
  const busy = isBusy(phase);
  const said = inWords(state, t);
  const counts = [
    total > 0
      ? t.phoneChats.replace('{done}', String(done)).replace('{total}', String(total))
      : done > 0 && t.phoneChatsRead.replace('{done}', String(done)),
    lines > 0 && t.phoneLines.replace('{n}', lines.toLocaleString()),
  ].filter(Boolean);
  return (
    <>
      <div className="card phone-card">
        {!whole && <div className="phone-card-title">{t.phoneTitle}</div>}
        <p className="phone-card-desc">{t.phoneDesc}</p>
        <div role="status">
          {said && (
            <div className={`phone-card-state ${phase === 'failed' ? 'failed' : ''}`}>{said}</div>
          )}
          {counts.length > 0 && <div className="phone-card-desc">{counts.join(' · ')}</div>}
          {note && <div className="phone-card-desc">{note}</div>}
        </div>
        {busy && total > 0 && <progress className="phone-card-bar" value={done} max={total} />}
        <div className="phone-card-actions">
          {phase === 'not_allowed' ? (
            <button type="button" className="btn btn-primary" onClick={phone.openSettings}>
              <Settings size={16} />
              {t.phoneAllowBtn}
            </button>
          ) : busy ? (
            <button
              type="button"
              className="btn"
              disabled={phase === 'saving' || phase === 'exporting'}
              onClick={phone.stop}
            >
              <Square size={16} />
              {t.sourceStop}
            </button>
          ) : (
            <button type="button" className="btn btn-primary" onClick={phone.start}>
              <RefreshCw size={16} />
              {t.syncNowBtn}
            </button>
          )}
          {whole && phase !== 'not_allowed' && (
            <button type="button" className="btn" disabled={busy} onClick={phone.openSettings}>
              <Settings size={16} />
              {t.phoneSettingsBtn}
            </button>
          )}
        </div>
      </div>
      {whole && (
        <div className="card phone-card">
          <div className="phone-card-title">{t.phoneExportTitle}</div>
          <p className="phone-card-desc">{t.phoneExportDesc}</p>
          <div className="phone-card-actions">
            <button type="button" className="btn" disabled={busy} onClick={phone.exportBackup}>
              <Download size={16} />
              {t.phoneExportBtn}
            </button>
          </div>
        </div>
      )}
    </>
  );
}
