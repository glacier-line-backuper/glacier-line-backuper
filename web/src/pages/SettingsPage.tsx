import { Capabilities, SystemStatus } from '../api';
import { useApp } from '../AppContext';
import { BackupDirEditor } from '../components/BackupDirEditor';
import {
  AutostartCard,
  DiagnosticsCard,
  IntegrityCard,
  RebuildIndexCard,
  RulePackCard,
  UpdaterCard,
} from '../components/settings/MaintenanceCards';
import { SelfNames } from '../hooks/useSelfNames';
import { Locale } from '../i18n';

export type ThemeMode = 'system' | 'light' | 'dark';

interface SettingsPageProps {
  caps: Capabilities | null;
  status: SystemStatus | null;
  selfNames: SelfNames;
  locale: Locale;
  onLocaleChange: (locale: Locale) => void;
  themeMode: ThemeMode;
  onThemeModeChange: (mode: ThemeMode) => void;
  onBackupDirChanged: (status: SystemStatus) => Promise<void>;
  onIndexRebuilt: () => Promise<void>;
  onOpenWizard: () => void;
}

export function SettingsPage({
  caps,
  status,
  selfNames,
  locale,
  onLocaleChange,
  themeMode,
  onThemeModeChange,
  onBackupDirChanged,
  onIndexRebuilt,
  onOpenWizard,
}: SettingsPageProps) {
  const { t } = useApp();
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

      <AutostartCard />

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

      {caps?.edition === 'desktop' && <UpdaterCard />}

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

      <IntegrityCard />
      <RebuildIndexCard onRebuilt={onIndexRebuilt} />
      <RulePackCard />
      <DiagnosticsCard onOpenWizard={onOpenWizard} />
    </div>
  );
}
