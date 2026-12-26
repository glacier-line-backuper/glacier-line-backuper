import { accountLabel } from '../i18n';
import { Lock } from 'lucide-react';
import { FormEvent, useState } from 'react';
import { AccountProfile, api } from '../api';
import { MessageDict } from '../i18n';
import { errorMessage } from '../lib/format';

interface VaultUnlockScreenProps {
  t: MessageDict;
  accounts: AccountProfile[];
  onUnlocked: () => void;
  onSwitchAccount: (accountId: string) => Promise<void>;
}

/** Password gate shown whenever the active backup vault is encrypted and locked. */
export function VaultUnlockScreen({
  t,
  accounts,
  onUnlocked,
  onSwitchAccount,
}: VaultUnlockScreenProps) {
  const [password, setPassword] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const active = accounts.find((a) => a.active);

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!password) return;
    setBusy(true);
    setError(null);
    try {
      await api.unlockEncryption(password);
      onUnlocked();
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      style={{
        height: '100vh',
        display: 'flex',
        alignItems: 'center',
        justifyContent: 'center',
        padding: 20,
      }}
    >
      <form
        className="card"
        style={{ width: '100%', maxWidth: 410 }}
        onSubmit={(e) => void submit(e)}
      >
        <div style={{ display: 'flex', alignItems: 'center', gap: 10, marginBottom: 12 }}>
          <img src={`${import.meta.env.BASE_URL}logo.png`} alt="Glacier Line Backuper" className="brand-logo" />
          <div>
            <div style={{ fontSize: 12, color: 'var(--text-muted)', fontWeight: 600 }}>
              Glacier Line Backuper
            </div>
            <h2 style={{ margin: 0, fontSize: 18, display: 'flex', alignItems: 'center', gap: 6 }}>
              <Lock size={16} color="#38bdf8" />
              {t.vaultUnlockTitle}
            </h2>
          </div>
        </div>

        {accounts.length > 1 && (
          <div style={{ marginBottom: 12 }}>
            <div className="stat-label">{t.accountSwitchLabel}</div>
            <select
              className="select"
              style={{ width: '100%' }}
              value={active?.id ?? 'default'}
              onChange={(e) => void onSwitchAccount(e.target.value)}
            >
              {accounts.map((a) => (
                <option key={a.id} value={a.id}>
                  {a.account_name
                    ? `${a.account_name} (${accountLabel(a.label, t)})`
                    : accountLabel(a.label, t)}
                </option>
              ))}
            </select>
          </div>
        )}

        <p style={{ fontSize: 13, color: 'var(--text-muted)', marginTop: 0, lineHeight: 1.55 }}>
          {t.vaultUnlockPrompt}
        </p>

        <input
          type="password"
          className="input"
          style={{ width: '100%', marginBottom: 12 }}
          value={password}
          onChange={(e) => setPassword(e.target.value)}
          placeholder="••••••••"
          autoFocus
        />

        {error && (
          <div style={{ color: '#ef4444', fontSize: 13, marginBottom: 10 }}>
            {error}
          </div>
        )}

        <button
          type="submit"
          className="btn btn-primary"
          disabled={busy || !password}
          style={{ width: '100%', justifyContent: 'center' }}
        >
          {t.vaultUnlockBtn}
        </button>
      </form>
    </div>
  );
}
