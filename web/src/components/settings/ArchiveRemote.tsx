import { useEffect, useState } from 'react';
import { ArchiveOverview, RemoteSettings } from '../../api';
import { useApp } from '../../AppContext';

interface ArchiveRemoteProps {
  overview: ArchiveOverview | null;
  busy: boolean;
  onSave: (remote: RemoteSettings) => void;
}

type Kind = RemoteSettings['kind'];

/** Where a copy of every archive is uploaded: nowhere, a WebDAV folder or an S3 bucket. */
export function ArchiveRemote({ overview, busy, onSave }: ArchiveRemoteProps) {
  const { t } = useApp();
  const saved = overview?.remote ?? null;
  const [kind, setKind] = useState<Kind>('none');
  const [location, setLocation] = useState('');
  const [account, setAccount] = useState('');
  const [secret, setSecret] = useState('');
  const [region, setRegion] = useState('');
  const [bucket, setBucket] = useState('');
  const [prefix, setPrefix] = useState('');

  useEffect(() => {
    setKind(saved?.kind ?? 'none');
    setLocation(saved?.location ?? '');
    setAccount(saved?.account ?? '');
    setRegion(saved?.region ?? '');
    setBucket(saved?.bucket ?? '');
    setPrefix(saved?.prefix ?? '');
    setSecret('');
  }, [saved?.kind, saved?.location, saved?.account, saved?.region, saved?.bucket, saved?.prefix]);

  const save = () => {
    if (kind === 'webdav') {
      onSave({ kind, url: location.trim(), username: account.trim(), password: secret });
    } else if (kind === 's3') {
      onSave({
        kind,
        endpoint: location.trim(),
        region: region.trim(),
        bucket: bucket.trim(),
        prefix: prefix.trim(),
        access_key: account.trim(),
        secret_key: secret,
      });
    } else {
      onSave({ kind: 'none' });
    }
  };
  // The secret is never sent back here; leaving it empty keeps the stored one.
  const secretHint = saved && saved.kind === kind ? t.remoteSecretKeep : '';

  return (
    <div className="archive-remote">
      <div className="archive-remote-title">{t.remoteTitle}</div>
      <p className="archive-desc">{t.remoteDesc}</p>
      <div className="archive-remote-grid">
        <select className="input" value={kind} onChange={(e) => setKind(e.target.value as Kind)}>
          <option value="none">{t.remoteNone}</option>
          <option value="webdav">WebDAV</option>
          <option value="s3">{t.remoteS3}</option>
        </select>
        {kind !== 'none' && (
          <input
            className="input archive-remote-wide"
            placeholder={kind === 'webdav' ? t.remoteWebdavUrl : t.remoteS3Endpoint}
            value={location}
            onChange={(e) => setLocation(e.target.value)}
          />
        )}
        {kind === 's3' && (
          <>
            <input
              className="input"
              placeholder={t.remoteRegion}
              value={region}
              onChange={(e) => setRegion(e.target.value)}
            />
            <input
              className="input"
              placeholder={t.remoteBucket}
              value={bucket}
              onChange={(e) => setBucket(e.target.value)}
            />
            <input
              className="input"
              placeholder={t.remotePrefix}
              value={prefix}
              onChange={(e) => setPrefix(e.target.value)}
            />
          </>
        )}
        {kind !== 'none' && (
          <>
            <input
              className="input"
              autoComplete="off"
              placeholder={kind === 'webdav' ? t.remoteUsername : t.remoteAccessKey}
              value={account}
              onChange={(e) => setAccount(e.target.value)}
            />
            <input
              className="input"
              type="password"
              autoComplete="new-password"
              placeholder={
                secretHint || (kind === 'webdav' ? t.remotePassword : t.remoteSecretKey)
              }
              value={secret}
              onChange={(e) => setSecret(e.target.value)}
            />
          </>
        )}
        <button type="button" className="btn" disabled={busy} onClick={save}>
          {kind === 'none' ? t.archiveSaveDir : t.remoteSaveAndTest}
        </button>
      </div>
    </div>
  );
}
