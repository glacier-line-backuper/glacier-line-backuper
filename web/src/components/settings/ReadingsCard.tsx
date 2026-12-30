import { ReadingsMode } from '../../api';
import { useApp } from '../../AppContext';
import { CollectorController } from '../../hooks/useCollector';

/** What is shown where the sources of a message disagree. */
export function ReadingsCard({ collectorCtl }: { collectorCtl: CollectorController }) {
  const { t } = useApp();
  const { collector, updateConfig } = collectorCtl;
  if (!collector) return null;
  const mode: ReadingsMode = collector.config.readings_mode ?? 'merge';
  const options: [ReadingsMode, string, string][] = [
    ['merge', t.modeMerge, t.modeMergeDesc],
    ['side_by_side', t.modeSideBySide, t.modeSideBySideDesc],
  ];
  return (
    <div className="card" style={{ marginBottom: 16 }}>
      <h3 style={{ marginTop: 0, marginBottom: 4 }}>{t.modeTitle}</h3>
      <p style={{ fontSize: 13, color: 'var(--text-muted)', margin: '0 0 6px' }}>{t.modeDesc}</p>
      {options.map(([value, name, desc]) => (
        <label key={value} className="mode-option">
          <input
            type="radio"
            name="readings-mode"
            checked={mode === value}
            onChange={() => void updateConfig({ readings_mode: value })}
          />
          <span>
            <strong>{name}</strong>
            <span>{desc}</span>
          </span>
        </label>
      ))}
    </div>
  );
}
