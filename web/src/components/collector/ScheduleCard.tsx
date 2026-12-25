import { api, CollectorStatus } from '../../api';
import { useApp } from '../../AppContext';
import { CollectorController } from '../../hooks/useCollector';
import { formatTimestamp } from '../../lib/format';

interface ScheduleCardProps {
  collector: CollectorStatus;
  collectorCtl: CollectorController;
}

/** Schedule, media and pause settings of automatic backups. */
export function ScheduleCard({
  collector,
  collectorCtl: { runAction, updateConfig },
}: ScheduleCardProps) {
  const { t } = useApp();
  return (
    <div className="card" style={{ marginBottom: 16 }}>
      <h3 style={{ marginTop: 0, marginBottom: 12 }}>
        {t.scheduleTitle}
      </h3>
      <div
        style={{
          display: 'flex',
          flexWrap: 'wrap',
          alignItems: 'center',
          gap: 16,
        }}
      >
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
            checked={collector.config.schedule_enabled}
            onChange={(e) =>
              void updateConfig({
                schedule_enabled: e.target.checked,
              })
            }
          />
          <span>{t.scheduleEnable}</span>
        </label>

        <select
          className="select"
          value={collector.config.interval_minutes}
          onChange={(e) =>
            void updateConfig({
              interval_minutes: Number(e.target.value),
            })
          }
        >
          <option value={15}>{t.interval15}</option>
          <option value={30}>{t.interval30}</option>
          <option value={60}>{t.interval60}</option>
        </select>
      </div>

      <div style={{ marginTop: 12 }}>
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
            checked={collector.config.auto_download_media}
            onChange={(e) =>
              void updateConfig({
                auto_download_media: e.target.checked,
              })
            }
          />
          <span>{t.autoDownloadMedia}</span>
        </label>
      </div>

      <div style={{ marginTop: 10 }}>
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
            checked={Boolean(collector.config.preserve_unread_badge)}
            onChange={(e) =>
              void updateConfig({
                preserve_unread_badge: e.target.checked,
              })
            }
          />
          <span>{t.preserveUnreadBadge}</span>
        </label>
      </div>

      <div
        style={{
          marginTop: 14,
          paddingTop: 12,
          borderTop: '1px solid var(--border)',
          display: 'flex',
          flexWrap: 'wrap',
          alignItems: 'center',
          gap: 8,
          fontSize: 13,
        }}
      >
        <span style={{ color: 'var(--text-muted)' }}>{t.pauseLabel}</span>
        <button
          type="button"
          className="btn btn-sm"
          onClick={() => void runAction(() => api.pauseCollector('1h'))}
        >
          {t.pause1hBtn}
        </button>
        <button
          type="button"
          className="btn btn-sm"
          onClick={() => void runAction(() => api.pauseCollector('tomorrow'))}
        >
          {t.pauseTomorrowBtn}
        </button>
        {collector.config.paused_until && (
          <button
            type="button"
            className="btn btn-sm btn-primary"
            onClick={() => void runAction(() => api.pauseCollector('resume'))}
          >
            {t.pauseResumeBtn}
          </button>
        )}
        {collector.config.paused_until && (
          <span style={{ color: '#f59e0b', fontWeight: 600 }}>
            {t.pausedBannerPrefix}
            {formatTimestamp(collector.config.paused_until)}
          </span>
        )}
      </div>
    </div>


  );
}
