import { Archive, CloudUpload, Download, Trash2 } from 'lucide-react';
import { useCallback, useEffect, useState } from 'react';
import { api, ArchiveMonth, ArchiveOverview } from '../../api';
import { useApp } from '../../AppContext';
import { formatBytes } from '../../lib/format';
import { ConfirmDialog } from '../ConfirmDialog';
import { ArchiveRemote } from './ArchiveRemote';

interface ArchiveCardProps {
  canBrowse: boolean;
  /** Called after messages left or came back, so that the other pages show it. */
  onChanged: () => Promise<void>;
}

/** Cold storage: one archive file per month in a folder of the user's choice. */
export function ArchiveCard({ canBrowse, onChanged }: ArchiveCardProps) {
  const { t, run, load, showInfo } = useApp();
  const [overview, setOverview] = useState<ArchiveOverview | null>(null);
  const [dir, setDir] = useState('');
  const [busy, setBusy] = useState(false);
  const [removing, setRemoving] = useState<ArchiveMonth | null>(null);
  /** An archive made under another password, waiting for that password to be typed. */
  const [unlocking, setUnlocking] = useState<string | null>(null);
  const [password, setPassword] = useState('');

  const show = useCallback((next: ArchiveOverview) => {
    setOverview(next);
    setDir(next.target_dir ?? '');
  }, []);
  useEffect(() => {
    void load(async () => show(await api.getArchiveOverview()));
  }, [load, show]);

  const act = async (action: () => Promise<string | void>) => {
    setBusy(true);
    await run(async () => {
      const message = await action();
      show(await api.getArchiveOverview());
      if (message) showInfo(message);
    });
    setBusy(false);
  };

  const saveSettings = (targetDir: string, auto: boolean) =>
    act(async () => show(await api.saveArchiveSettings(targetDir, auto)));

  const browse = () =>
    run(async () => {
      const { path } = await api.pickFolder();
      if (path) await saveSettings(path, overview?.auto ?? false);
    });

  const archive = (month: string) =>
    act(async () => {
      const entry = await api.archiveMonth(month);
      return t.archiveDone
        .replace('{month}', month)
        .replace('{count}', String(entry.messages))
        .replace('{size}', formatBytes(entry.bytes));
    });

  const upload = (month: string) =>
    act(async () => {
      show(await api.uploadArchive(month));
      return t.remoteUploaded.replace('{month}', month);
    });

  const deleteFile = (month: string) =>
    act(async () => {
      show(await api.deleteArchiveFile(month));
      return t.remoteFileDeleted.replace('{month}', month);
    });

  const removeLocal = (month: string) =>
    act(async () => {
      const { messages } = await api.removeArchivedMonth(month);
      await onChanged();
      return t.archiveRemoved.replace('{month}', month).replace('{count}', String(messages));
    });

  const importFile = (file: string, withPassword?: string) => {
    if (withPassword === undefined && overview?.needs_password.includes(file)) {
      setPassword('');
      setUnlocking(file);
      return Promise.resolve();
    }
    return act(async () => {
      const result = await api.importArchive(file, withPassword);
      await onChanged();
      return (
        t.archiveImported.replace('{count}', String(result.messages_added)) +
        (result.beside ? ` ${t.archiveBeside.replace('{n}', String(result.beside))}` : '')
      );
    });
  };

  const hasFolder = Boolean(overview?.target_dir);
  const hasRemote = Boolean(overview?.remote);
  const months = overview?.months ?? [];
  const knownFiles = new Set(months.map((m) => m.archive?.file));
  const otherFiles = (overview?.files ?? []).filter((file) => !knownFiles.has(file));

  return (
    <div className="card" style={{ marginBottom: 16 }}>
      <h3 style={{ marginTop: 0, marginBottom: 6 }}>{t.archiveTitle}</h3>
      <p className="archive-desc">{t.archiveDesc}</p>
      {overview?.encrypted && <p className="archive-desc">{t.archiveEncrypted}</p>}

      <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, margin: '10px 0' }}>
        <input
          className="input"
          style={{ flex: 1, minWidth: 220 }}
          placeholder={t.archiveDirPlaceholder}
          value={dir}
          onChange={(e) => setDir(e.target.value)}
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
          onClick={() => void saveSettings(dir, overview?.auto ?? false)}
        >
          {t.archiveSaveDir}
        </button>
      </div>
      <label className="archive-auto">
        <input
          type="checkbox"
          checked={overview?.auto ?? false}
          disabled={busy || !hasFolder}
          onChange={(e) => void saveSettings(overview?.target_dir ?? dir, e.target.checked)}
        />
        <span>{t.archiveAuto}</span>
      </label>

      <ArchiveRemote
        overview={overview}
        busy={busy}
        onSave={(remote) =>
          void act(async () => {
            show(await api.saveArchiveRemote(remote));
            return remote.kind === 'none' ? undefined : t.remoteSaved;
          })
        }
      />

      {months.length > 0 && (
        <div className="archive-months">
          {months.map((month) => {
            const entry = month.archive;
            const stale = entry && !entry.removed_local && entry.messages !== month.local_messages;
            return (
              <div key={month.month} className="trash-row">
                <div className="trash-row-main">
                  <div className="trash-row-title">
                    {month.month}
                    {!month.finished && <span className="archive-tag">{t.archiveOngoing}</span>}
                  </div>
                  <div className="trash-row-meta">
                    {t.archiveLocalCount.replace('{count}', String(month.local_messages))}
                    {entry &&
                      ` · ${t.archiveFileInfo
                        .replace('{count}', String(entry.messages))
                        .replace('{size}', formatBytes(entry.bytes))}`}
                    {entry?.encrypted && ` · ${t.archiveEncryptedTag}`}
                    {entry?.uploaded_at && ` · ${t.remoteUploadedTag}`}
                    {entry &&
                      !month.file_present &&
                      ` · ${entry.uploaded_at ? t.remoteOnly : t.archiveFileMissing}`}
                    {stale && ` · ${t.archiveStale}`}
                  </div>
                </div>
                <div className="trash-row-actions">
                  {month.local_messages > 0 && (
                    <button
                      type="button"
                      className="btn btn-sm"
                      disabled={busy || !hasFolder}
                      onClick={() => void archive(month.month)}
                    >
                      <Archive size={13} />
                      {entry ? t.archiveAgain : t.archiveNow}
                    </button>
                  )}
                  {entry && month.file_present && month.local_messages > 0 && (
                    <button
                      type="button"
                      className="btn btn-sm btn-danger"
                      disabled={busy}
                      onClick={() => setRemoving(month)}
                    >
                      <Trash2 size={13} />
                      {t.archiveRemoveLocal}
                    </button>
                  )}
                  {entry && hasRemote && month.file_present && !entry.uploaded_at && (
                    <button
                      type="button"
                      className="btn btn-sm"
                      disabled={busy}
                      onClick={() => void upload(month.month)}
                    >
                      <CloudUpload size={13} />
                      {t.remoteUpload}
                    </button>
                  )}
                  {entry && hasRemote && month.file_present && entry.uploaded_at && (
                    <button
                      type="button"
                      className="btn btn-sm"
                      disabled={busy}
                      onClick={() => void deleteFile(month.month)}
                    >
                      <Trash2 size={13} />
                      {t.remoteDeleteFile}
                    </button>
                  )}
                  {entry &&
                    (month.file_present || (hasRemote && entry.uploaded_at)) &&
                    (entry.removed_local || stale) && (
                      <button
                        type="button"
                        className="btn btn-sm"
                        disabled={busy}
                        onClick={() => void importFile(entry.file)}
                      >
                        <Download size={13} />
                        {month.file_present ? t.archiveImport : t.remoteDownloadImport}
                      </button>
                    )}
                </div>
              </div>
            );
          })}
        </div>
      )}

      {otherFiles.length > 0 && (
        <div className="archive-months">
          <div className="trash-row-meta" style={{ marginBottom: 4 }}>
            {t.archiveOtherFiles}
          </div>
          {otherFiles.map((file) => (
            <div key={file} className="trash-row">
              <div className="trash-row-main">
                <div className="trash-row-title">{file}</div>
              </div>
              <button
                type="button"
                className="btn btn-sm"
                disabled={busy}
                onClick={() => void importFile(file)}
              >
                <Download size={13} />
                {t.archiveImport}
              </button>
            </div>
          ))}
        </div>
      )}

      {unlocking && (
        <ConfirmDialog
          title={t.archivePasswordTitle}
          confirmLabel={t.archiveImport}
          onCancel={() => setUnlocking(null)}
          onConfirm={() => {
            const file = unlocking;
            setUnlocking(null);
            void importFile(file, password);
          }}
        >
          <p style={{ marginTop: 0 }}>{t.archivePasswordBody}</p>
          <input
            className="input"
            type="password"
            autoFocus
            style={{ width: '100%' }}
            value={password}
            onChange={(e) => setPassword(e.target.value)}
          />
        </ConfirmDialog>
      )}

      {removing && (
        <ConfirmDialog
          title={t.archiveRemoveTitle.replace('{month}', removing.month)}
          confirmLabel={t.archiveRemoveLocal}
          onCancel={() => setRemoving(null)}
          onConfirm={() => {
            const { month } = removing;
            setRemoving(null);
            void removeLocal(month);
          }}
        >
          {t.archiveRemoveBody}
        </ConfirmDialog>
      )}
    </div>
  );
}
