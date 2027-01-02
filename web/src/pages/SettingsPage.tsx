import { ArchiveCard } from '../components/settings/ArchiveCard';
import { Lock, Unlock } from 'lucide-react';
import { FormEvent, useState } from 'react';
import { api, Capabilities, EncryptionStatus, SystemStatus } from '../api';
import { useApp } from '../AppContext';
import { BackupDirEditor } from '../components/BackupDirEditor';
import { ReadingsCard } from '../components/settings/ReadingsCard';
import {
  AutostartCard,
  DiagnosticsCard,
  IntegrityCard,
  McpCard,
  RebuildIndexCard,
  RulePackCard,
  UpdaterCard,
} from '../components/settings/MaintenanceCards';
import { CollectorController } from '../hooks/useCollector';
import { SelfNames } from '../hooks/useSelfNames';
import { Locale } from '../i18n';
import { phoneBridge } from '../lib/phone';

export type ThemeMode = 'system' | 'light' | 'dark';

interface SettingsPageProps {
  caps: Capabilities | null;
  status: SystemStatus | null;
  encryption: EncryptionStatus | null;
  onEncryptionChanged: (next: EncryptionStatus) => Promise<void>;
  selfNames: SelfNames;
  locale: Locale;
  onLocaleChange: (locale: Locale) => void;
  themeMode: ThemeMode;
  onThemeModeChange: (mode: ThemeMode) => void;
  onBackupDirChanged: (status: SystemStatus) => Promise<void>;
  onIndexRebuilt: () => Promise<void>;
  onOpenWizard: () => void;
  collectorCtl: CollectorController;
}

export function SettingsPage({
  caps,
  status,
  encryption,
  onEncryptionChanged,
  selfNames,
  locale,
  onLocaleChange,
  themeMode,
  onThemeModeChange,
  onBackupDirChanged,
  onIndexRebuilt,
  onOpenWizard,
  collectorCtl,
}: SettingsPageProps) {
  const { t, run, showInfo } = useApp();
  const [showEncForm, setShowEncForm] = useState(false);
  const [pw, setPw] = useState('');
  const [pwConfirm, setPwConfirm] = useState('');
  const [busy, setBusy] = useState(false);

  /** The app on the phone has its own place for the backup, and no computer's ways. */
  const onPhone = phoneBridge() !== null;
  const isEncrypted = Boolean(encryption?.encrypted);

  const handleEnableEncryption = async (e: FormEvent) => {
    e.preventDefault();
    if (pw !== pwConfirm) {
      void run(async () => {
        throw new Error(t.encryptionMismatchErr);
      });
      return;
    }
    setBusy(true);
    await run(async () => {
      const next = await api.enableEncryption(pw);
      setPw('');
      setPwConfirm('');
      setShowEncForm(false);
      await onEncryptionChanged(next);
      showInfo(t.encryptionEnabledMsg);
    });
    setBusy(false);
  };

  const handleDisableEncryption = async (e: FormEvent) => {
    e.preventDefault();
    setBusy(true);
    await run(async () => {
      const next = await api.disableEncryption(pw);
      setPw('');
      setPwConfirm('');
      setShowEncForm(false);
      await onEncryptionChanged(next);
      showInfo(t.encryptionDisabledMsg);
    });
    setBusy(false);
  };

  return (
    <div className="page-wrap">
      <h1 className="page-title">{t.navSettings}</h1>

      <div className="card" style={{ marginBottom: 16 }}>
        <h3 style={{ marginTop: 0, marginBottom: 6 }}>
          {t.settingsSelfNameTitle}
        </h3>
        <p style={{ fontSize: 13, color: 'var(--text-muted)', marginTop: 0 }}>
          {t.settingsSelfNameDesc}
        </p>
        <input
          className="input"
          style={{ width: 280 }}
          value={selfNames.defaultSelf}
          onChange={(e) => selfNames.setDefaultSelf(e.target.value)}
          placeholder={t.settingsSelfNamePlaceholder}
        />
      </div>

      <div className="card" style={{ marginBottom: 16 }}>
        <h3
          style={{
            marginTop: 0,
            marginBottom: 6,
            display: 'flex',
            alignItems: 'center',
            gap: 8,
          }}
        >
          {isEncrypted ? <Lock size={17} color="#10b981" /> : <Unlock size={17} color="#94a3b8" />}
          {t.encryptionTitle}
        </h3>
        <p style={{ fontSize: 13, color: 'var(--text-muted)', marginTop: 0, lineHeight: 1.55 }}>
          {isEncrypted ? t.encryptionDescEncrypted : t.encryptionDescPlain}
        </p>

        {!showEncForm ? (
          <button
            type="button"
            className={isEncrypted ? 'btn' : 'btn btn-primary'}
            onClick={() => {
              setPw('');
              setPwConfirm('');
              setShowEncForm(true);
            }}
          >
            {isEncrypted ? <Unlock size={14} /> : <Lock size={14} />}
            {isEncrypted ? t.encryptionDisableBtn : t.encryptionEnableBtn}
          </button>
        ) : (
          <form
            onSubmit={(e) =>
              void (isEncrypted ? handleDisableEncryption(e) : handleEnableEncryption(e))
            }
            style={{ display: 'flex', flexWrap: 'wrap', alignItems: 'center', gap: 8 }}
          >
            <input
              type="password"
              className="input"
              style={{ minWidth: 220 }}
              value={pw}
              onChange={(e) => setPw(e.target.value)}
              placeholder={
                isEncrypted
                  ? t.encryptionCurrentPwPlaceholder
                  : t.encryptionPwPlaceholder
              }
              autoFocus
            />
            {!isEncrypted && (
              <input
                type="password"
                className="input"
                style={{ minWidth: 220 }}
                value={pwConfirm}
                onChange={(e) => setPwConfirm(e.target.value)}
                placeholder={t.encryptionPwConfirmPlaceholder}
              />
            )}
            <button
              type="submit"
              className="btn btn-primary"
              disabled={busy || pw.length < 4}
            >
              {isEncrypted ? t.encryptionDisableBtn : t.encryptionEnableBtn}
            </button>
            <button
              type="button"
              className="btn"
              disabled={busy}
              onClick={() => setShowEncForm(false)}
            >
              ✕
            </button>
          </form>
        )}
      </div>

      <ReadingsCard collectorCtl={collectorCtl} />

      {!onPhone && <McpCard backupDir={status?.backup_dir} />}

      {!onPhone && <AutostartCard />}

      <div
        className="card"
        style={{
          marginBottom: 16,
          display: 'flex',
          flexWrap: 'wrap',
          gap: 24,
        }}
      >
        <div>
          <div className="stat-label">{t.languageLabel}</div>
          <select
            className="select"
            value={locale}
            onChange={(e) => onLocaleChange(e.target.value as Locale)}
          >
            <option value="zh-TW">繁體中文</option>
            <option value="en">English</option>
            <option value="ja">日本語</option>
            <option value="th">ภาษาไทย</option>
          </select>
        </div>

        <div>
          <div className="stat-label">{t.themeLabel}</div>
          <select
            className="select"
            value={themeMode}
            onChange={(e) => onThemeModeChange(e.target.value as ThemeMode)}
          >
            <option value="system">{t.themeSystem}</option>
            <option value="light">{t.themeLight}</option>
            <option value="dark">{t.themeDark}</option>
          </select>
        </div>
      </div>

      {!onPhone && (
        <div className="card" style={{ marginBottom: 16 }}>
          <div className="stat-label" style={{ marginBottom: 6 }}>
            {t.settingsBackupDir}
          </div>
          <BackupDirEditor
            status={status}
            canBrowse={caps?.edition === 'desktop'}
            onChanged={onBackupDirChanged}
          />
          <div className="stat-label">{t.settingsLinePcDetected}</div>
          <div style={{ fontSize: 14 }}>
            {status?.line_pc_installed ? t.linePcYes : t.linePcNo}
          </div>
        </div>
      )}

      {!onPhone && caps?.edition === 'desktop' && <UpdaterCard />}

      <div className="card" style={{ marginBottom: 16 }}>
        <h3 style={{ marginTop: 0, marginBottom: 6 }}>{t.privacyTitle}</h3>
        <p style={{ fontSize: 13, color: 'var(--text-muted)', marginTop: 0 }}>
          {t.privacyDesc}
        </p>
        <div style={{ fontSize: 12, color: 'var(--text-muted)', lineHeight: 1.7 }}>
          <div>{t.privacyEndpoint1}</div>
          <div>{t.privacyEndpoint2}</div>
          <div>{t.privacyEndpoint3}</div>
        </div>
      </div>

      <ArchiveCard canBrowse={caps?.edition === 'desktop'} onChanged={onIndexRebuilt} />
      <IntegrityCard />
      <RebuildIndexCard onRebuilt={onIndexRebuilt} />
      <RulePackCard />
      <DiagnosticsCard onOpenWizard={onOpenWizard} />
    </div>
  );
}
