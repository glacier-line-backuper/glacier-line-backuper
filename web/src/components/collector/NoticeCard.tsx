import { useState } from "react";
import { api, CollectorStatus } from "../../api";
import { useApp } from "../../AppContext";
import { CollectorController } from "../../hooks/useCollector";

interface NoticeCardProps {
  collector: CollectorStatus;
  collectorCtl: CollectorController;
}

/** Where notices go when automatic backups need the user, and the report of the week. */
export function NoticeCard({
  collector,
  collectorCtl: { updateConfig },
}: NoticeCardProps) {
  const { t } = useApp();
  const cfg = collector.config;
  const [address, setAddress] = useState(cfg.ntfy_url ?? "");
  const [result, setResult] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const saved = (cfg.ntfy_url ?? "") === address.trim();

  const test = async () => {
    setBusy(true);
    setResult(null);
    try {
      await api.testNotice(address.trim());
      setResult(t.noticeSent);
    } catch (e) {
      setResult(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="card" style={{ marginBottom: 16 }}>
      <h3 style={{ marginTop: 0, marginBottom: 8 }}>{t.noticeTitle}</h3>
      <p style={{ fontSize: 13, opacity: 0.8, marginTop: 0 }}>{t.noticeHelp}</p>
      <div
        style={{
          display: "flex",
          flexWrap: "wrap",
          gap: 8,
          alignItems: "center",
        }}
      >
        <input
          className="input"
          style={{ flex: "1 1 260px" }}
          type="url"
          aria-label={t.noticeAddress}
          placeholder="https://ntfy.sh/…"
          value={address}
          onChange={(e) => setAddress(e.target.value)}
        />
        <button
          className="btn"
          disabled={saved}
          onClick={() =>
            void updateConfig({ ntfy_url: address.trim() || null })
          }
        >
          {t.noticeSave}
        </button>
        <button
          className="btn"
          disabled={busy || !address.trim()}
          onClick={() => void test()}
        >
          {t.noticeTest}
        </button>
      </div>
      {result && <p style={{ fontSize: 13, marginBottom: 0 }}>{result}</p>}
      <label
        style={{
          display: "flex",
          alignItems: "center",
          gap: 8,
          fontSize: 14,
          marginTop: 12,
          cursor: "pointer",
        }}
      >
        <input
          type="checkbox"
          checked={cfg.weekly_report ?? false}
          onChange={(e) =>
            void updateConfig({ weekly_report: e.target.checked })
          }
        />
        <span>{t.noticeWeekly}</span>
      </label>
    </div>
  );
}
