import { useApp } from '../AppContext';
import { handleExternalLinkClick } from "./RichText";

/**
 * LINE ends "LINE for Chrome" on 26 January 2027 (Japan time). Automatic backup signs in through
 * that extension, so it stops working on the same day; everything that is already backed up, and
 * importing exported chats, goes on working.
 */
export const LINE_CHROME_END = new Date("2027-01-26T00:00:00+09:00");
const OFFICIAL_NOTICE =
  "https://help.line.me/line/smartphone?contentId=200001456";

export function lineChromeHasEnded(now: Date = new Date()): boolean {
  return now.getTime() >= LINE_CHROME_END.getTime();
}

export function ServiceEndNotice() {
  const { t } = useApp();
  const ended = lineChromeHasEnded();
  return (
    <div className="cloud-warning service-end-notice" role="note">
      <strong>{ended ? t.chromeEndedTitle : t.chromeEndTitle}</strong>
      <div style={{ marginTop: 6 }}>
        {ended ? t.chromeEndedBody : t.chromeEndBody}
      </div>
      <a
        href={OFFICIAL_NOTICE}
        target="_blank"
        rel="noopener noreferrer"
        className="msg-link"
        style={{ display: "inline-block", marginTop: 6 }}
        onClick={(e) => handleExternalLinkClick(e, OFFICIAL_NOTICE)}
      >
        {t.chromeEndLink}
      </a>
    </div>
  );
}
