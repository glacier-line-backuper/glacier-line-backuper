import { useApp } from '../AppContext';

interface TermsConsentProps {
  agreed: boolean;
  onChange: (agreed: boolean) => void;
}

/** What automatic backup means for the user, with the checkbox that accepts it. */
export function TermsConsent({ agreed, onChange }: TermsConsentProps) {
  const { t } = useApp();
  return (
    <div className="terms-consent">
      <div className="terms-consent-lead">{t.termsLead}</div>
      <ol className="terms-consent-points">
        <li>{t.termsRisk}</li>
        <li>{t.termsLogin}</li>
        <li>{t.termsPrivacy}</li>
      </ol>
      <label className="terms-consent-agree">
        <input
          type="checkbox"
          checked={agreed}
          onChange={(e) => onChange(e.target.checked)}
        />
        <span>{t.termsAgree}</span>
      </label>
    </div>
  );
}
