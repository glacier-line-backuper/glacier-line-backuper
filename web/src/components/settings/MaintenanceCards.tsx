import { Bot, Copy, Download, FolderArchive, RefreshCw, ShieldCheck } from 'lucide-react';
import { useEffect, useState } from 'react';
import {
  api,
  AppUpdateCheckResult,
  AutostartStatus,
  IntegrityReport,
  McpStatus,
  RulePackMeta,
} from '../../api';
import { useApp } from '../../AppContext';
import { saveText } from '../../lib/download';

export function McpCard({ backupDir }: { backupDir?: string }) {
  const { t, run, load, showInfo } = useApp();
  const [mcp, setMcp] = useState<McpStatus | null>(null);

  useEffect(() => {
    void load(async () => setMcp(await api.getMcpStatus()));
  }, [load, backupDir]);

  if (!mcp) return null;

  const snippetObj: Record<string, unknown> = {
    mcpServers: {
      'glacier-line-backuper': {
        command: mcp.executable_path,
        args: ['--mcp', '--backup-dir', mcp.backup_dir],
        ...(mcp.vault_encrypted
          ? { env: { GLB_VAULT_PASSWORD: '請填入您的備份庫加密密碼' } }
          : {}),
      },
    },
  };
  const snippetJson = JSON.stringify(snippetObj, null, 2);

  const copyConfig = async () => {
    await navigator.clipboard.writeText(snippetJson);
    showInfo(t.mcpCopiedMsg);
  };

  return (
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
        <Bot size={18} color="#38bdf8" />
        {t.mcpTitle}
      </h3>
      <p style={{ fontSize: 13, color: 'var(--text-muted)', marginTop: 0, lineHeight: 1.55 }}>
        {t.mcpDesc}
      </p>

      <label
        style={{
          display: 'flex',
          alignItems: 'center',
          gap: 8,
          fontSize: 14,
          cursor: 'pointer',
        }}
      >
        <input
          type="checkbox"
          checked={mcp.enabled}
          onChange={(e) => {
            const { checked } = e.target;
            void run(async () => setMcp(await api.setMcpConfig(checked)));
          }}
        />
        <span>{t.mcpEnableLabel}</span>
      </label>

      {mcp.enabled && (
        <div style={{ marginTop: 12 }}>
          <div
            style={{
              display: 'flex',
              justifyContent: 'space-between',
              alignItems: 'center',
              marginBottom: 6,
              gap: 8,
              flexWrap: 'wrap',
            }}
          >
            <span style={{ fontSize: 12, color: 'var(--text-muted)' }}>
              {t.mcpHintPaths}
            </span>
            <button
              type="button"
              className="btn btn-sm btn-primary"
              onClick={() => void copyConfig()}
            >
              <Copy size={13} />
              {t.mcpCopyBtn}
            </button>
          </div>
          <pre
            style={{
              margin: 0,
              padding: '10px 12px',
              borderRadius: 8,
              background: 'var(--bg-hover)',
              fontSize: 12,
              overflowX: 'auto',
              fontFamily: 'ui-monospace, SFMono-Regular, Menlo, monospace',
            }}
          >
            {snippetJson}
          </pre>
        </div>
      )}
    </div>
  );
}

export function AutostartCard() {
  const { t, run, load } = useApp();
  const [autostart, setAutostart] = useState<AutostartStatus | null>(null);
  useEffect(() => {
    void load(async () => setAutostart(await api.getAutostart()));
  }, [load]);

  if (!autostart?.supported) return null;
  return (
    <div className="card" style={{ marginBottom: 16 }}>
      <h3 style={{ marginTop: 0, marginBottom: 8 }}>
        {t.settingsAutostartTitle}
      </h3>
      <label
        style={{
          display: 'flex',
          alignItems: 'center',
          gap: 8,
          fontSize: 14,
          cursor: 'pointer',
        }}
      >
        <input
          type="checkbox"
          checked={autostart.enabled}
          onChange={(e) => {
            const { checked } = e.target;
            void run(async () => setAutostart(await api.setAutostart(checked)));
          }}
        />
        <span>{t.settingsAutostartLabel}</span>
      </label>
    </div>
  );
}

export function UpdaterCard() {
  const { t, run } = useApp();
  const [checking, setChecking] = useState(false);
  const [installing, setInstalling] = useState(false);
  const [updateInfo, setUpdateInfo] = useState<AppUpdateCheckResult | null>(null);
  const [result, setResult] = useState<string | null>(null);

  const check = async () => {
    setChecking(true);
    setUpdateInfo(null);
    setResult(null);
    await run(async () => {
      const res = await api.checkAppUpdate();
      setUpdateInfo(res);
      if (!res.configured) {
        setResult(t.updaterNotConfigured);
      } else if (res.update_available) {
        setResult(`${t.updaterAvailablePrefix}${res.latest_version ?? ''}`);
      } else {
        setResult(t.updaterUpToDate);
      }
    });
    setChecking(false);
  };

  const install = async () => {
    setInstalling(true);
    setResult(t.updaterInstallingMsg);
    await run(async () => {
      try {
        const { installed } = await api.installAppUpdate();
        if (!installed) {
          setUpdateInfo(null);
          setResult(t.updaterUpToDate);
        }
      } catch (err) {
        setResult(null);
        throw err;
      }
    });
    setInstalling(false);
  };

  return (
    <div className="card" style={{ marginBottom: 16 }}>
      <h3 style={{ marginTop: 0, marginBottom: 6 }}>{t.updaterTitle}</h3>
      <div style={{ display: 'flex', alignItems: 'center', gap: 12, flexWrap: 'wrap' }}>
        <button
          type="button"
          className="btn"
          disabled={checking || installing}
          onClick={() => void check()}
        >
          <RefreshCw size={14} />
          {t.updaterCheckBtn}
        </button>
        {updateInfo?.update_available && (
          <button
            type="button"
            className="btn btn-primary"
            disabled={installing || checking}
            onClick={() => void install()}
          >
            <Download size={14} />
            {t.updaterInstallBtn}
          </button>
        )}
        {result && (
          <span style={{ fontSize: 13, color: 'var(--text-muted)' }}>
            {result}
          </span>
        )}
      </div>
      {updateInfo?.update_available && updateInfo.release_notes && (
        <pre
          style={{
            marginTop: 10,
            marginBottom: 0,
            padding: '10px 12px',
            borderRadius: 8,
            background: 'var(--bg-hover)',
            fontSize: 12,
            whiteSpace: 'pre-wrap',
            color: 'var(--text-muted)',
          }}
        >
          {updateInfo.release_notes}
        </pre>
      )}
    </div>
  );
}

export function IntegrityCard() {
  const { t, run } = useApp();
  const [verifying, setVerifying] = useState(false);
  const [report, setReport] = useState<IntegrityReport | null>(null);

  const verify = async () => {
    setVerifying(true);
    await run(async () => setReport(await api.verifyIntegrity()));
    setVerifying(false);
  };

  return (
    <div className="card" style={{ marginBottom: 16 }}>
      <h3 style={{ marginTop: 0, marginBottom: 6 }}>{t.integrityTitle}</h3>
      <p style={{ fontSize: 13, color: 'var(--text-muted)', marginTop: 0 }}>
        {t.integrityDesc}
      </p>
      <button
        type="button"
        className="btn"
        disabled={verifying}
        onClick={() => void verify()}
      >
        <ShieldCheck size={15} />
        {t.integrityBtn}
      </button>
      {report && (
        <div
          style={{
            marginTop: 12,
            padding: '10px 14px',
            borderRadius: 10,
            fontSize: 13,
            background: report.healthy
              ? 'rgba(6, 199, 85, 0.12)'
              : 'rgba(245, 158, 11, 0.14)',
          }}
        >
          <div style={{ fontWeight: 700 }}>
            {report.healthy ? t.integrityHealthy : t.integrityIssues}
          </div>
          <div style={{ fontSize: 12, color: 'var(--text-muted)', marginTop: 4 }}>
            Chats: {report.chats_checked} · Messages:{' '}
            {report.messages_checked.toLocaleString()} · Verified SHA-256 Media:{' '}
            {report.media_files_verified.toLocaleString()}
            {report.media_without_checksum
              ? ` · No checksum: ${report.media_without_checksum.toLocaleString()}`
              : ''}
          </div>
          {!report.healthy && (
            <div style={{ fontSize: 12, marginTop: 6 }}>
              {[
                ...report.media_missing,
                ...report.media_hash_mismatch,
                ...report.malformed_lines,
              ]
                .slice(0, 8)
                .map((item) => (
                  <div key={item}>• {item}</div>
                ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
}

export function RebuildIndexCard({ onRebuilt }: { onRebuilt: () => Promise<void> }) {
  const { t, run } = useApp();
  const [busy, setBusy] = useState(false);

  const rebuild = async () => {
    setBusy(true);
    await run(async () => {
      await api.rebuildIndex();
      await onRebuilt();
    });
    setBusy(false);
  };

  return (
    <div className="card" style={{ marginBottom: 16 }}>
      <h3 style={{ marginTop: 0, marginBottom: 6 }}>{t.rebuildIndexTitle}</h3>
      <p style={{ fontSize: 13, color: 'var(--text-muted)', marginTop: 0 }}>
        {t.rebuildIndexDesc}
      </p>
      <button type="button" className="btn" disabled={busy} onClick={() => void rebuild()}>
        <RefreshCw size={15} />
        {t.rebuildBtn}
      </button>
    </div>
  );
}

export function RulePackCard() {
  const { t, run, load } = useApp();
  const [rulePack, setRulePack] = useState<RulePackMeta | null>(null);
  const [url, setUrl] = useState('');
  useEffect(() => {
    void load(async () => setRulePack(await api.getRulePackMeta()));
  }, [load]);

  const update = () =>
    run(async () => {
      setRulePack(await api.updateRulePack(url.trim()));
      setUrl('');
    });

  return (
    <div className="card" style={{ marginBottom: 16 }}>
      <h3 style={{ marginTop: 0, marginBottom: 6 }}>{t.rulesTitle}</h3>
      <p style={{ fontSize: 13, color: 'var(--text-muted)', marginTop: 0 }}>
        {t.rulesDesc}
        {rulePack &&
          ` (v${rulePack.rule_version} · LINE ext ${rulePack.target_extension_version})`}
      </p>
      <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8 }}>
        <input
          className="input"
          style={{ flex: 1, minWidth: 240 }}
          value={url}
          onChange={(e) => setUrl(e.target.value)}
          placeholder={t.rulesUrlPlaceholder}
        />
        <button
          className="btn"
          type="button"
          onClick={() => void update()}
        >
          <RefreshCw size={14} />
          {t.rulesUpdateBtn}
        </button>
      </div>
    </div>
  );
}

export function DiagnosticsCard({ onOpenWizard }: { onOpenWizard: () => void }) {
  const { t, download } = useApp();

  const saveDiagnostics = async () => {
    const json = JSON.stringify(await api.getDiagnostics(), null, 2);
    return saveText(`glb-diagnostics-${Date.now()}.json`, json, 'application/json');
  };

  return (
    <div className="card">
      <h3 style={{ marginTop: 0, marginBottom: 6 }}>{t.diagTitle}</h3>
      <p style={{ fontSize: 13, color: 'var(--text-muted)', marginTop: 0 }}>
        {t.diagDesc}
      </p>
      <div style={{ display: 'flex', flexWrap: 'wrap', gap: 10 }}>
        <button className="btn" type="button" onClick={() => void download(saveDiagnostics)}>
          <FolderArchive size={15} />
          {t.diagBtn}
        </button>
        <button
          className="btn"
          type="button"
          onClick={onOpenWizard}
        >
          {t.wizardReopenBtn}
        </button>
      </div>
    </div>
  );
}
