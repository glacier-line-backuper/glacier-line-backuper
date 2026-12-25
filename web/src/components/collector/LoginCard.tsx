import { QrCode } from 'lucide-react';
import { api } from '../../api';
import { useApp } from '../../AppContext';
import { CollectorController } from '../../hooks/useCollector';

/** Consent, QR code and PIN on the way to a connected LINE account. */
export function LoginCard({ collectorCtl }: { collectorCtl: CollectorController }) {
  const { t } = useApp();
  const { collector, runAction, updateConfig } = collectorCtl;
  return (
    <div className="card" style={{ marginBottom: 18 }}>
      <p style={{ marginTop: 0, fontSize: 14, color: 'var(--text-muted)' }}>
        {t.autoDesc}
      </p>

      {(collector?.phase === 'stopped' ||
        collector?.phase === 'session_expired' ||
        collector?.phase === 'error') && (
        <>
          <label
            style={{
              display: 'flex',
              alignItems: 'flex-start',
              gap: 10,
              fontSize: 13,
              padding: '12px 14px',
              borderRadius: 10,
              background: 'var(--bg-hover)',
              marginBottom: 16,
              cursor: 'pointer',
            }}
          >
            <input
              type="checkbox"
              checked={collector.config.agreed_terms}
              onChange={(e) =>
                void updateConfig({ agreed_terms: e.target.checked })
              }
              style={{ marginTop: 3 }}
            />
            <span>{t.termsNotice}</span>
          </label>

          <button
            className="btn btn-primary"
            disabled={!collector.config.agreed_terms}
            style={{
              opacity: collector.config.agreed_terms ? 1 : 0.5,
            }}
            onClick={() =>
              void runAction(api.startCollectorLogin)
            }
          >
            <QrCode size={16} />
            {t.startQrBtn}
          </button>
        </>
      )}

      {collector?.phase === 'provisioning' && (
        <div style={{ padding: '20px 0', fontSize: 14, fontWeight: 600 }}>
          {t.provisioningMsg}
        </div>
      )}

      {collector?.phase === 'waiting_for_qr' && (
        <div style={{ textAlign: 'center', padding: '12px 0' }}>
          <h3 style={{ marginTop: 0 }}>{t.scanQrTitle}</h3>
          {collector.qr_data_url ? (
            <div className="qr-box">
              <img src={collector.qr_data_url} alt="LINE Login QR" />
            </div>
          ) : (
            <div style={{ padding: 24 }}>{t.provisioningMsg}</div>
          )}
          <p
            style={{
              fontSize: 13,
              color: 'var(--text-muted)',
              maxWidth: 460,
              margin: '14px auto',
            }}
          >
            {t.scanQrHint}
          </p>
          <button
            className="btn"
            onClick={() =>
              void runAction(api.stopCollectorLogout)
            }
          >
            {t.cancelLoginBtn}
          </button>
        </div>
      )}

      {collector?.phase === 'waiting_for_pin' && (
        <div style={{ textAlign: 'center', padding: '20px 0' }}>
          <h3 style={{ marginTop: 0 }}>{t.pinTitle}</h3>
          <div className="pin-display">{collector.pin_code}</div>
          <div style={{ marginTop: 18 }}>
            <button
              className="btn"
              onClick={() =>
                void runAction(api.stopCollectorLogout)
              }
            >
              {t.cancelLoginBtn}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
