import { FormEvent, useState } from 'react';
import { api } from '../api';
import { MessageDict } from '../i18n';
import { errorMessage } from '../lib/format';

interface LoginScreenProps {
  t: MessageDict;
  onLogin: (token: string) => void;
}

/** Password prompt of the Server Edition. */
export function LoginScreen({ t, onLogin }: LoginScreenProps) {
  const [password, setPassword] = useState('');
  const [error, setError] = useState<string | null>(null);

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    setError(null);
    try {
      onLogin((await api.loginWithPassword(password)).token);
    } catch (err) {
      setError(errorMessage(err));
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
        style={{ width: '100%', maxWidth: 380 }}
        onSubmit={(e) => void submit(e)}
      >
        <div style={{ display: 'flex', alignItems: 'center', gap: 10, marginBottom: 12 }}>
          <img src={`${import.meta.env.BASE_URL}logo.png`} alt="Glacier Line Backuper" className="brand-logo" />
          <h2 style={{ margin: 0, fontSize: 18 }}>{t.serverLoginTitle}</h2>
        </div>
        <p style={{ fontSize: 13, color: 'var(--text-muted)', marginTop: 0 }}>
          {t.serverLoginPrompt}
        </p>
        <input
          type="password"
          className="input"
          style={{ width: '100%', marginBottom: 12 }}
          value={password}
          onChange={(e) => setPassword(e.target.value)}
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
          style={{ width: '100%', justifyContent: 'center' }}
        >
          {t.serverLoginBtn}
        </button>
      </form>
    </div>
  );
}
