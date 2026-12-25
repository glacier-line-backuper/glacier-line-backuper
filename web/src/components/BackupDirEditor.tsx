import { useEffect, useState } from 'react';
import { api, SystemStatus } from '../api';
import { useApp } from '../AppContext';
import { formatBytes } from '../lib/format';

interface BackupDirEditorProps {
  status: SystemStatus | null;
  canBrowse: boolean;
  onChanged: (status: SystemStatus) => Promise<void>;
}

/** Backup folder input with free space and cloud sync warning. */
export function BackupDirEditor({ status, canBrowse, onChanged }: BackupDirEditorProps) {
  const { t, run, showInfo } = useApp();
  const currentDir = status?.backup_dir ?? '';
  const [input, setInput] = useState(currentDir);
  const [busy, setBusy] = useState(false);
  useEffect(() => setInput(currentDir), [currentDir]);

  const apply = async (dir: string) => {
    if (!dir.trim()) return;
    setBusy(true);
    await run(async () => {
      const next = await api.setBackupDir(dir.trim());
      await onChanged(next);
      showInfo(`${t.backupDirSwitched}${next.backup_dir}`);
    });
    setBusy(false);
  };

  const browse = () =>
    run(async () => {
      const { path } = await api.pickFolder();
      if (path) {
        setInput(path);
        await apply(path);
      }
    });

  return (
    <>
      <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, marginBottom: 8 }}>
        <input
          className="input"
          style={{ flex: 1, minWidth: 220 }}
          value={input}
          onChange={(e) => setInput(e.target.value)}
        />
        {canBrowse && (
          <button type="button" className="btn" disabled={busy} onClick={() => void browse()}>
            {t.browseFolderBtn}
          </button>
        )}
        <button
          type="button"
          className="btn"
          disabled={busy}
          onClick={() => void apply(input)}
        >
          {t.backupDirApplyBtn}
        </button>
      </div>
      {status?.free_disk_bytes != null && (
        <div style={{ fontSize: 12, color: 'var(--text-muted)', marginBottom: 10 }}>
          {t.freeSpaceLabel}
          {formatBytes(status.free_disk_bytes)}
        </div>
      )}
      {status?.is_cloud_synced && <div className="cloud-warning">{t.cloudSyncWarn}</div>}
    </>
  );
}
