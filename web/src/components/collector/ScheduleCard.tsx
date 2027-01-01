import { api, CollectorStatus } from '../../api';
import { useApp } from '../../AppContext';
import { CollectorController } from '../../hooks/useCollector';
import { formatTimestamp } from '../../lib/format';
import { sourcesOf } from '../../lib/sources';

interface ScheduleCardProps {
  collector: CollectorStatus;
  collectorCtl: CollectorController;
}

/** Schedule, sticker preference, 4-category original media auto-download, and pause controls. */
export function ScheduleCard({
  collector,
  collectorCtl: { runAction, updateConfig },
}: ScheduleCardProps) {
  const { t } = useApp();
  const cfg = collector.config;
  // Stickers, media and the browser are matters of the Chrome extension alone.
  const fromChrome = sourcesOf(cfg).includes('chrome_extension');
  const saveStickers = cfg.save_stickers ?? true;
  const dlThumbs = cfg.auto_download_thumbnails ?? true;
  const dlImages = cfg.auto_download_images ?? true;
  const dlVideos = cfg.auto_download_videos ?? true;
  const dlFiles = cfg.auto_download_files ?? true;
  const dlStickers = cfg.auto_download_stickers ?? false;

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
            checked={cfg.schedule_enabled}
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
          value={cfg.interval_minutes}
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

      {fromChrome && (
        <>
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
                checked={saveStickers}
                onChange={(e) =>
                  void updateConfig({
                    save_stickers: e.target.checked,
                  })
                }
              />
              <span>{t.saveStickersLabel}</span>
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
                checked={cfg.auto_download_media}
                onChange={(e) =>
                  void updateConfig({
                    auto_download_media: e.target.checked,
                  })
                }
              />
              <span>{t.autoDownloadMedia}</span>
            </label>

            {cfg.auto_download_media && (
              <div
                style={{
                  marginTop: 8,
                  marginLeft: 24,
                  display: 'flex',
                  flexWrap: 'wrap',
                  alignItems: 'center',
                  gap: 16,
                  fontSize: 13,
                }}
              >
                <span style={{ color: 'var(--text-muted)' }}>
                  {t.autoDownloadCategoriesLabel}
                </span>
                <label style={{ display: 'inline-flex', alignItems: 'center', gap: 6, cursor: 'pointer' }}>
                  <input
                    type="checkbox"
                    checked={dlThumbs}
                    onChange={(e) => void updateConfig({ auto_download_thumbnails: e.target.checked })}
                  />
                  <span>{t.catThumbnail}</span>
                </label>
                <label style={{ display: 'inline-flex', alignItems: 'center', gap: 6, cursor: 'pointer' }}>
                  <input
                    type="checkbox"
                    checked={dlImages}
                    onChange={(e) => void updateConfig({ auto_download_images: e.target.checked })}
                  />
                  <span>{t.catImageOrig}</span>
                </label>
                <label style={{ display: 'inline-flex', alignItems: 'center', gap: 6, cursor: 'pointer' }}>
                  <input
                    type="checkbox"
                    checked={dlVideos}
                    onChange={(e) => void updateConfig({ auto_download_videos: e.target.checked })}
                  />
                  <span>{t.catVideoOrig}</span>
                </label>
                <label style={{ display: 'inline-flex', alignItems: 'center', gap: 6, cursor: 'pointer' }}>
                  <input
                    type="checkbox"
                    checked={dlFiles}
                    onChange={(e) => void updateConfig({ auto_download_files: e.target.checked })}
                  />
                  <span>{t.catFile}</span>
                </label>
                <label
                  style={{
                    display: 'inline-flex',
                    alignItems: 'center',
                    gap: 6,
                    cursor: saveStickers ? 'pointer' : 'not-allowed',
                    opacity: saveStickers ? 1 : 0.45,
                  }}
                >
                  <input
                    type="checkbox"
                    disabled={!saveStickers}
                    checked={saveStickers && dlStickers}
                    onChange={(e) => void updateConfig({ auto_download_stickers: e.target.checked })}
                  />
                  <span>{t.catSticker}</span>
                </label>
              </div>
            )}
          </div>
        </>
      )}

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
            checked={Boolean(cfg.preserve_unread_badge)}
            onChange={(e) =>
              void updateConfig({
                preserve_unread_badge: e.target.checked,
              })
            }
          />
          <span>{t.preserveUnreadBadge}</span>
        </label>
        {fromChrome && (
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
              checked={Boolean(cfg.keep_browser_running)}
              onChange={(e) =>
                void updateConfig({
                  keep_browser_running: e.target.checked,
                })
              }
            />
            <span>{t.keepBrowserRunning}</span>
          </label>
        )}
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
        {cfg.paused_until && (
          <button
            type="button"
            className="btn btn-sm btn-primary"
            onClick={() => void runAction(() => api.pauseCollector('resume'))}
          >
            {t.pauseResumeBtn}
          </button>
        )}
        {cfg.paused_until && (
          <span style={{ color: '#f59e0b', fontWeight: 600 }}>
            {t.pausedBannerPrefix}
            {formatTimestamp(cfg.paused_until)}
          </span>
        )}
      </div>
    </div>
  );
}
