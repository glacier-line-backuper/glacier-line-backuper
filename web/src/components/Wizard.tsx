import { FileUp, QrCode, Smartphone } from 'lucide-react';
import { useState } from 'react';
import { api, Capabilities, LineAppStatus, SystemStatus } from '../api';
import { useApp } from '../AppContext';
import { CollectorController } from '../hooks/useCollector';
import { PhoneController } from '../hooks/usePhone';
import { sourcesOf, sourcesPatch } from '../lib/sources';
import { BackupDirEditor } from './BackupDirEditor';
import { ANDROID_ONLY } from './collector/SourceCard';
import { lineChromeHasEnded } from './ServiceEndNotice';
import { Tab } from './Sidebar';
import { TermsConsent } from './TermsConsent';

interface WizardProps {
  caps: Capabilities | null;
  status: SystemStatus | null;
  collectorCtl: CollectorController;
  lineApp: LineAppStatus | null;
  phone: PhoneController | null;
  onBackupDirChanged: (status: SystemStatus) => Promise<void>;
  onFinish: (nextTab?: Tab) => void;
}

/** Introduction shown on first start. */
export function Wizard({
  caps,
  status,
  collectorCtl: { collector, runAction, updateConfig },
  lineApp,
  phone,
  onBackupDirChanged,
  onFinish,
}: WizardProps) {
  const { t } = useApp();
  const [step, setStep] = useState<1 | 2 | 3 | 4>(1);
  const agreed = Boolean(collector?.config.agreed_terms);
  const sources = sourcesOf(collector?.config);
  // The Chrome extension stays a source where somebody was signed in to it.
  const usesChrome =
    sources.includes('chrome_extension') &&
    ['logged_in', 'syncing', 'session_expired'].includes(collector?.phase ?? '');
  // On a phone the app itself knows where the backup lies: nothing is asked about that.
  const steps = phone ? 3 : 4;
  const shownStep = phone && step === 4 ? 3 : step;
  const startLineApp = () => {
    if (phone) {
      onFinish('auto');
      return;
    }
    void updateConfig({
      ...sourcesPatch(usesChrome ? ['line_app', 'chrome_extension'] : ['line_app']),
      ...(lineApp?.computer === false ? ANDROID_ONLY : {}),
    });
    onFinish('auto');
  };
  const startChrome = () => {
    if (!sources.includes('chrome_extension')) {
      void updateConfig(sourcesPatch([...sources, 'chrome_extension']));
    }
    void runAction(api.startCollectorLogin);
    onFinish('auto');
  };
  return (
    <div className="lightbox-backdrop">
      <div
        className="card"
        style={{ width: '100%', maxWidth: 600, padding: 28 }}
        onClick={(e) => e.stopPropagation()}
      >
        <div
          style={{
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'space-between',
            marginBottom: 14,
          }}
        >
          <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <img src={`${import.meta.env.BASE_URL}logo.png`} alt="Glacier Line Backuper" className="brand-logo" />
            <span style={{ fontWeight: 700, fontSize: 14, color: 'var(--text-muted)' }}>
              Step {shownStep} / {steps}
            </span>
          </div>
        </div>

        {step === 1 && (
          <>
            <h2 style={{ marginTop: 0, fontSize: 20 }}>{t.wizardStep1Title}</h2>
            <p style={{ fontSize: 14, lineHeight: 1.6, color: 'var(--text-muted)' }}>
              {t.wizardStep1Desc}
            </p>
            <div style={{ display: 'flex', justifyContent: 'flex-end', marginTop: 20 }}>
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => setStep(2)}
              >
                {t.wizardNext}
              </button>
            </div>
          </>
        )}

        {step === 2 && (
          <>
            <h2 style={{ marginTop: 0, fontSize: 19 }}>{t.wizardStep2Title}</h2>
            <TermsConsent
              agreed={agreed}
              onChange={(next) => void updateConfig({ agreed_terms: next })}
            />
            <div
              style={{
                display: 'flex',
                justifyContent: 'space-between',
                marginTop: 20,
              }}
            >
              <button
                type="button"
                className="btn"
                onClick={() => setStep(1)}
              >
                {t.wizardBack}
              </button>
              <button
                type="button"
                className="btn btn-primary"
                disabled={!agreed}
                style={{ opacity: agreed ? 1 : 0.5 }}
                onClick={() => setStep(phone ? 4 : 3)}
              >
                {t.wizardNext}
              </button>
            </div>
          </>
        )}

        {step === 3 && (
          <>
            <h2 style={{ marginTop: 0, fontSize: 19 }}>{t.wizardStep3Title}</h2>
            <p style={{ fontSize: 13, color: 'var(--text-muted)', marginTop: 0 }}>
              {t.wizardStep3Desc}
            </p>
            <BackupDirEditor
              status={status}
              canBrowse={caps?.edition === 'desktop'}
              onChanged={onBackupDirChanged}
            />
            <div
              style={{
                display: 'flex',
                justifyContent: 'space-between',
                marginTop: 20,
              }}
            >
              <button
                type="button"
                className="btn"
                onClick={() => setStep(2)}
              >
                {t.wizardBack}
              </button>
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => setStep(4)}
              >
                {t.wizardNext}
              </button>
            </div>
          </>
        )}

        {step === 4 && (
          <>
            <h2 style={{ marginTop: 0, fontSize: 19 }}>{t.wizardStep4Title}</h2>
            <div style={{ display: 'flex', flexDirection: 'column', gap: 10, marginTop: 14 }}>
              <button
                type="button"
                className="btn btn-primary"
                disabled={!collector?.config.agreed_terms}
                style={{
                  justifyContent: 'center',
                  padding: '12px 16px',
                  opacity: collector?.config.agreed_terms ? 1 : 0.5,
                }}
                onClick={startLineApp}
              >
                <Smartphone size={16} style={{ flexShrink: 0 }} />
                {phone ? t.wizardStartPhone : t.wizardStartLineApp}
              </button>
              {!phone && !lineChromeHasEnded() && (
                <button
                  type="button"
                  className="btn"
                  disabled={!collector?.config.agreed_terms}
                  style={{ justifyContent: 'center', padding: '12px 16px' }}
                  onClick={startChrome}
                >
                  <QrCode size={16} style={{ flexShrink: 0 }} />
                  {t.wizardStartQr}
                </button>
              )}
              <button
                type="button"
                className="btn"
                style={{ justifyContent: 'center', padding: '12px 16px' }}
                onClick={() => onFinish('import')}
              >
                <FileUp size={16} style={{ flexShrink: 0 }} />
                {t.wizardStartTxt}
              </button>
            </div>
            <div style={{ display: 'flex', justifyContent: 'flex-start', marginTop: 18 }}>
              <button
                type="button"
                className="btn"
                onClick={() => setStep(phone ? 2 : 3)}
              >
                {t.wizardBack}
              </button>
            </div>
          </>
        )}
      </div>
    </div>
  );
}
