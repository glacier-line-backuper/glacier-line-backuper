import { LoginCard } from '../components/collector/LoginCard';
import { RemoteChatsCard } from '../components/collector/RemoteChatsCard';
import { ScheduleCard } from '../components/collector/ScheduleCard';
import { SessionCard } from '../components/collector/SessionCard';
import { useApp } from '../AppContext';
import { CollectorController } from '../hooks/useCollector';
import { formatTimestamp } from '../lib/format';

export function AutoBackupPage({ collectorCtl }: { collectorCtl: CollectorController }) {
  const { t } = useApp();
  const { collector } = collectorCtl;
  const connected = collector?.phase === 'logged_in' || collector?.phase === 'syncing';
  return (
    <div className="page-wrap">
      <h1 className="page-title">{t.autoTitle}</h1>

      {collector?.error_message && (
        <div
          className="card"
          style={{
            marginBottom: 16,
            borderColor: '#f59e0b',
            background: 'rgba(245, 158, 11, 0.1)',
            fontSize: 13,
          }}
        >
          {collector.error_message}
        </div>
      )}

      {collector && collector.gaps.length > 0 && (
        <div
          className="card"
          style={{
            marginBottom: 16,
            borderColor: '#f59e0b',
            background: 'rgba(245, 158, 11, 0.08)',
            fontSize: 13,
          }}
        >
          <div style={{ fontWeight: 700, marginBottom: 6 }}>{t.gapWarningTitle}</div>
          {collector.gaps.slice(-3).map((g) => (
            <div key={g.detected_at} style={{ color: 'var(--text-muted)', marginTop: 2 }}>
              • {formatTimestamp(g.detected_at)} →{' '}
              {g.resumed_at ? formatTimestamp(g.resumed_at) : t.gapOngoing}
            </div>
          ))}
        </div>
      )}



      {collector && connected ? (
        <>
          <SessionCard collector={collector} collectorCtl={collectorCtl} />
          <ScheduleCard collector={collector} collectorCtl={collectorCtl} />
          <RemoteChatsCard collector={collector} collectorCtl={collectorCtl} />
        </>
      ) : (
        <LoginCard collectorCtl={collectorCtl} />
      )}
    </div>
  );
}
