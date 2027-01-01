import { CollectorConfig } from "../api";
import { useApp } from "../AppContext";
import { sourcesOf } from "../lib/sources";
import { handleExternalLinkClick } from "./RichText";

/**
 * LINE ends "LINE for Chrome" on 26 January 2027 (Japan time), and with it the source that signs
 * in through that extension. The other one, the LINE app itself, goes on working.
 */
export const LINE_CHROME_END = new Date("2027-01-26T00:00:00+09:00");
const OFFICIAL_NOTICE =
  "https://help.line.me/line/smartphone?contentId=200001456";

export function lineChromeHasEnded(now: Date = new Date()): boolean {
  return now.getTime() >= LINE_CHROME_END.getTime();
}

/** Nothing ends for those who back up from the LINE app alone. */
export function ServiceEndNotice({ config }: { config: CollectorConfig | undefined }) {
  const { t, openSourceSetting } = useApp();
  const sources = sourcesOf(config);
  if (!config || !sources.includes("chrome_extension")) return null;
  const ready = sources.includes("line_app");
  const ended = lineChromeHasEnded();
  return (
    <div className="cloud-warning service-end-notice" role="note">
      <strong>{ended ? t.chromeEndedTitle : t.chromeEndTitle}</strong>
      <div style={{ marginTop: 6 }}>
        {ended ? t.chromeEndedBody : t.chromeEndBody}
      </div>
      <div style={{ marginTop: 6 }}>
        {ready ? t.chromeEndReady : t.chromeEndSwitch}
      </div>
      <div
        style={{
          display: "flex",
          flexWrap: "wrap",
          alignItems: "center",
          gap: 12,
          marginTop: 10,
        }}
      >
        <button
          type="button"
          className="btn btn-sm"
          onClick={openSourceSetting}
        >
          {t.chromeEndGo}
        </button>
        <a
          href={OFFICIAL_NOTICE}
          target="_blank"
          rel="noopener noreferrer"
          className="msg-link"
          onClick={(e) => handleExternalLinkClick(e, OFFICIAL_NOTICE)}
        >
          {t.chromeEndLink}
        </a>
      </div>
    </div>
  );
}
