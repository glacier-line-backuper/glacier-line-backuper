import { useState } from 'react';
import { api } from '../../api';
import { useApp } from '../../AppContext';

interface RestartCardProps {
  /** Whether backups are read from the LINE app: only those can be begun anew by themselves. */
  fromLineApp: boolean;
}

/** Begin the backup anew, or close the program and open it again. */
export function RestartCard({ fromLineApp }: RestartCardProps) {
  const { t } = useApp();
  const [result, setResult] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const act = async (action: () => Promise<unknown>, done: string) => {
    setBusy(true);
    setResult(null);
    try {
      await action();
      setResult(done);
    } catch (e) {
      setResult(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="card" style={{ marginBottom: 16 }}>
      <h3 style={{ marginTop: 0, marginBottom: 8 }}>{t.restartTitle}</h3>
      <p style={{ fontSize: 13, opacity: 0.8, marginTop: 0 }}>{t.restartHelp}</p>
      <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8 }}>
        {fromLineApp && (
          <button
            className="btn"
            disabled={busy}
            onClick={() => void act(api.restartBackup, t.restartBackupDone)}
          >
            {t.restartBackup}
          </button>
        )}
        <button
          className="btn"
          disabled={busy}
          onClick={() => {
            if (window.confirm(t.restartAppConfirm)) {
              void act(api.restartApp, t.restartAppDone);
            }
          }}
        >
          {t.restartApp}
        </button>
      </div>
      {result && <p style={{ fontSize: 13, marginBottom: 0 }}>{result}</p>}
    </div>
  );
}
