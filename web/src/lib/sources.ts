import type { BackupGap, BackupSource, CollectorConfig, CollectorStatus } from '../api';

/** The sources automatic backups come from. Settings of before name only one. */
export function sourcesOf(config: CollectorConfig | undefined): BackupSource[] {
  return config?.sources?.length ? config.sources : [config?.source ?? 'chrome_extension'];
}

/** The settings for these sources, of which there is at least one. */
export function sourcesPatch(sources: BackupSource[]): Partial<CollectorConfig> {
  // The LINE app first: older settings know one source only.
  return { sources, source: sources.includes('line_app') ? 'line_app' : sources[0] };
}

/**
 * When the Chrome extension was signed out. One who does not use it any more has nothing to sign
 * in to again: what is still open is then left out.
 */
export function gapsToShow(collector: CollectorStatus | null): BackupGap[] {
  const gaps = collector?.gaps ?? [];
  return sourcesOf(collector?.config).includes('chrome_extension')
    ? gaps
    : gaps.filter((gap) => gap.resumed_at);
}
