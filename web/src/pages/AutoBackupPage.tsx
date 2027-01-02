import { ServiceEndNotice } from "../components/ServiceEndNotice";
import { LoginCard } from "../components/collector/LoginCard";
import { RemoteChatsCard } from "../components/collector/RemoteChatsCard";
import { ScheduleCard } from "../components/collector/ScheduleCard";
import { NoticeCard } from '../components/collector/NoticeCard';
import { RestartCard } from '../components/collector/RestartCard';
import { SessionCard } from "../components/collector/SessionCard";
import { SourceCard } from "../components/collector/SourceCard";
import { PhoneCard } from "../components/PhoneCard";
import { useApp } from "../AppContext";
import { CollectorController } from "../hooks/useCollector";
import { LineAppController } from "../hooks/useLineApp";
import { PhoneController } from "../hooks/usePhone";
import { formatTimestamp } from "../lib/format";
import { gapsToShow, sourcesOf } from "../lib/sources";

export function AutoBackupPage({
  collectorCtl,
  lineApp,
  phone,
  onRetryGap,
  onDismissGap,
  onOpenImport,
}: {
  collectorCtl: CollectorController;
  lineApp: LineAppController;
  phone: PhoneController | null;
  onRetryGap: (chatId: string) => void;
  onDismissGap: (chatId: string, afterTimestamp: string) => void;
  onOpenImport: () => void;
}) {
  const { t, openChat } = useApp();
  const { collector } = collectorCtl;
  const connected =
    collector?.phase === "logged_in" || collector?.phase === "syncing";
  const historyGaps = collector?.history_gaps ?? [];
  const gaps = gapsToShow(collector);
  const sources = sourcesOf(collector?.config);
  const fromLineApp = sources.includes("line_app");
  const fromChrome = sources.includes("chrome_extension");
  // The phone reads LINE itself: there is no other device and no other way to choose.
  if (phone) {
    return (
      <div className="page-wrap">
        <h1 className="page-title">{t.phoneTitle}</h1>
        <PhoneCard phone={phone} whole />
      </div>
    );
  }
  return (
    <div className="page-wrap">
      <h1 className="page-title">{t.autoTitle}</h1>

      <ServiceEndNotice config={collector?.config} />

      {collector?.error_message && (
        <div
          className="card"
          style={{
            marginBottom: 16,
            borderColor: "#f59e0b",
            background: "rgba(245, 158, 11, 0.1)",
            fontSize: 13,
          }}
        >
          {collector.error_message}
        </div>
      )}

      {gaps.length > 0 && (
        <div
          className="card"
          style={{
            marginBottom: 16,
            borderColor: "#f59e0b",
            background: "rgba(245, 158, 11, 0.08)",
            fontSize: 13,
          }}
        >
          <div style={{ fontWeight: 700, marginBottom: 6 }}>
            {t.gapWarningTitle}
          </div>
          {gaps.slice(-3).map((g) => (
            <div
              key={g.detected_at}
              style={{ color: "var(--text-muted)", marginTop: 2 }}
            >
              • {formatTimestamp(g.detected_at)} →{" "}
              {g.resumed_at ? formatTimestamp(g.resumed_at) : t.gapOngoing}
            </div>
          ))}
        </div>
      )}

      {historyGaps.length > 0 && (
        <div
          className="card"
          style={{
            marginBottom: 16,
            borderColor: "#f59e0b",
            background: "rgba(245, 158, 11, 0.08)",
            fontSize: 13,
          }}
        >
          <div style={{ fontWeight: 700, marginBottom: 4 }}>
            {t.historyGapTitle}
          </div>
          <div style={{ color: "var(--text-muted)", marginBottom: 10 }}>
            {t.historyGapDesc}
          </div>
          <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
            {historyGaps.map((g) => (
              <div
                key={`${g.chat_id}-${g.after_timestamp}`}
                style={{
                  display: "flex",
                  flexWrap: "wrap",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: 8,
                  padding: "8px 10px",
                  borderRadius: 8,
                  background: "rgba(0, 0, 0, 0.14)",
                }}
              >
                <div>
                  <button
                    type="button"
                    className="btn-link"
                    style={{
                      background: "none",
                      border: "none",
                      padding: 0,
                      color: "var(--text)",
                      fontWeight: 700,
                      cursor: "pointer",
                      textDecoration: "underline",
                    }}
                    onClick={() => openChat(g.chat_id)}
                  >
                    {g.chat_title}
                  </button>
                  <span style={{ color: "var(--text-muted)", marginLeft: 8 }}>
                    {formatTimestamp(g.after_timestamp)} →{" "}
                    {formatTimestamp(g.before_timestamp)}
                    {g.unverified_overlap ? t.historyGapUnverifiedTag : ""}
                  </span>
                </div>
                <div style={{ display: "flex", gap: 6 }}>
                  {g.unverified_overlap && (
                    <button
                      type="button"
                      className="btn"
                      onClick={() => onDismissGap(g.chat_id, g.after_timestamp)}
                    >
                      {t.historyGapDismissBtn}
                    </button>
                  )}
                  {connected && (
                    <button
                      type="button"
                      className="btn"
                      disabled={collector?.phase === "syncing"}
                      onClick={() => onRetryGap(g.chat_id)}
                    >
                      {t.historyGapRetryBtn}
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn btn-primary"
                    onClick={onOpenImport}
                  >
                    {t.historyGapImportBtn}
                  </button>
                </div>
              </div>
            ))}
          </div>
        </div>
      )}

      {collector && (
        <SourceCard
          collector={collector}
          collectorCtl={collectorCtl}
          lineApp={lineApp}
        />
      )}

      {collector && fromLineApp && !(fromChrome && connected) && (
        <ScheduleCard collector={collector} collectorCtl={collectorCtl} />
      )}
      {!fromChrome ? null : collector && connected ? (
        <>
          <SessionCard collector={collector} collectorCtl={collectorCtl} />
          <ScheduleCard collector={collector} collectorCtl={collectorCtl} />
        </>
      ) : (
        <LoginCard collectorCtl={collectorCtl} />
      )}

      {collector && (fromLineApp || (fromChrome && connected)) && (
        <RemoteChatsCard collector={collector} collectorCtl={collectorCtl} />
      )}

      {collector && (fromLineApp || connected) && (
        <NoticeCard collector={collector} collectorCtl={collectorCtl} />
      )}

      {collector && <RestartCard fromLineApp={fromLineApp} />}
    </div>
  );
}
