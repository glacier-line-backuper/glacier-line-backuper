/**
 * Set when building the demo: the interface then runs on made-up chats kept in the page, with
 * no backend. The check is a constant at build time, so no other build contains the demo.
 */
export const IS_DEMO = import.meta.env.VITE_DEMO === '1';

let demo: typeof import('./demo/server') | null = null;

/** Load the demo's stand-in backend; the demo build does this before it shows anything. */
export async function loadDemo(): Promise<void> {
  demo = await import('./demo/server');
  demo.seedDemoPreferences();
}

export interface GlbBootstrap {
  apiBaseUrl: string;
  token?: string;
}

declare global {
  interface Window {
    __GLB_BOOTSTRAP__?: GlbBootstrap;
  }
}

export interface Capabilities {
  app_name: string;
  version: string;
  edition: 'desktop' | 'server';
  collectors: string[];
  multi_account: boolean;
  ai_enabled: boolean;
}

export interface StorageBreakdown {
  jsonl_bytes: number;
  media_bytes: number;
  sticker_bytes: number;
  avatar_bytes: number;
  index_db_bytes: number;
  backup_bytes: number;
  total_bytes: number;
}

export interface SystemStatus {
  backup_dir: string;
  is_cloud_synced: boolean;
  free_disk_bytes: number | null;
  process_memory_bytes: number;
  chat_count: number;
  message_count: number;
  image_count: number;
  video_count: number;
  file_count: number;
  sticker_count: number;
  /** Albums and notes of all chats; the photos in them are not in the counts above. */
  kept?: { albums: number; album_items: number; notes: number };
  storage: StorageBreakdown;
  avatar_ids: string[];
  line_pc_installed: boolean;
}

export interface AccountProfile {
  id: string;
  label: string;
  account_name: string | null;
  backup_dir: string;
  active: boolean;
}

export interface EncryptionStatus {
  encrypted: boolean;
  locked: boolean;
}

export interface AppUpdateCheckResult {
  supported: boolean;
  configured: boolean;
  update_available: boolean;
  latest_version: string | null;
  release_notes: string | null;
}

export interface Sender {
  id: string;
  display_name: string;
}

export interface ChatInfo {
  chat_id: string;
  title: string;
  is_group: boolean;
  members: Sender[];
  line_room_mid?: string | null;
  previous_titles?: string[];
}

export interface TrashedChat {
  trash_id: string;
  chat_id: string;
  title: string;
  is_group: boolean;
  message_count: number;
  deleted_at: string;
  purge_at?: string | null;
}

export interface TrashedMessage {
  chat_id: string;
  chat_title: string;
  message: MessageRecord;
  deleted_at: string;
  purge_at: string;
}

export interface TrashListing {
  retention_days: number;
  chats: TrashedChat[];
  messages: TrashedMessage[];
}

export interface ArchiveEntry {
  month: string;
  file: string;
  created_at: string;
  chats: number;
  messages: number;
  media_files: number;
  bytes: number;
  removed_local: boolean;
  encrypted: boolean;
  uploaded_at: string | null;
}

/** Where copies of the archives are uploaded, without the secret. */
export interface RemoteSummary {
  kind: 'webdav' | 's3';
  location: string;
  region: string;
  bucket: string;
  prefix: string;
  account: string;
}

export type RemoteSettings =
  | { kind: 'none' }
  | { kind: 'webdav'; url: string; username: string; password: string }
  | {
      kind: 's3';
      endpoint: string;
      region: string;
      bucket: string;
      prefix: string;
      access_key: string;
      secret_key: string;
    };

export interface ArchiveMonth {
  month: string;
  local_messages: number;
  finished: boolean;
  archive: ArchiveEntry | null;
  file_present: boolean;
}

export interface ArchiveOverview {
  target_dir: string | null;
  auto: boolean;
  encrypted: boolean;
  months: ArchiveMonth[];
  files: string[];
  needs_password: string[];
  remote: RemoteSummary | null;
}

/** The way a source got at a message. */
export type ReadingMethod =
  | 'txt-export'
  | 'ui-tree'
  | 'recognition'
  | 'line-files'
  | 'chrome-ext'
  | 'bot'
  | 'other';

export interface ReadingSource {
  method: ReadingMethod;
  platform?: 'windows' | 'macos' | 'android' | 'ios' | 'other';
}

/** What one source says of a message; a field that is missing says the same as the message. */
export interface Reading {
  source: ReadingSource;
  read_at?: string;
  /** How sure the source is of the text, 0 to 100. */
  certainty?: number;
  /** What the source does not tell. */
  untold?: ('time' | 'sender' | 'kind' | 'other')[];
  cut?: boolean;
  timestamp?: string;
  sender?: Sender;
  type?: MessageType;
  text?: string;
  /** Kept pictures of the screen the message is on. */
  screens?: string[];
}

export interface ReadingGap {
  after: string;
  before: string;
}

/** One time a source read a chat. */
export interface ReadingRun {
  source: ReadingSource;
  read_at: string;
  from: string;
  to: string;
  messages: number;
}

/** How much of a chat has been read; missing where nothing is known. */
export interface ChatCoverage {
  whole: boolean;
  /** The beginning was only found on this kind of computer, which may hold a part of the chat. */
  beginning_of?: string;
  read_back_to?: string;
  ended?: string;
  gaps: ReadingGap[];
  /** Gaps whose place is not known. */
  gaps_elsewhere: number;
  /** Something is only here because of the name of the chat: no message proves it. */
  by_name_only?: boolean;
}

/** What is shown where sources disagree: the most trustworthy one, or all of them. */
export type ReadingsMode = 'merge' | 'side_by_side';

export interface ChatSummary {
  chat_id: string;
  title: string;
  is_group: boolean;
  member_count: number;
  message_count: number;
  last_message_at: string | null;
  last_message_preview: string | null;
  /** How many messages the sources disagree on. */
  differing_count?: number;
  coverage?: ChatCoverage | null;
}

export type MessageType =
  | 'text'
  | 'image'
  | 'video'
  | 'gif'
  | 'sticker'
  | 'file'
  | 'audio'
  | 'location'
  | 'system'
  | 'unknown';

export type DataExportFormat = 'csv' | 'json';

export interface MediaAttachment {
  path: string;
  mime: string | null;
  size: number | null;
  sha256: string | null;
}

/** A photo or video of an album or a note. What LINE no longer shows is kept and has `gone_since`. */
export interface KeptItem {
  path: string;
  mime?: string;
  size: number;
  sha256: string;
  since: string;
  gone_since?: string;
}

export interface Album {
  id: string;
  name: string;
  earlier_names?: string[];
  items: KeptItem[];
  /** How many items LINE said it has. */
  told?: number;
  whole: boolean;
  read_at: string;
  gone_since?: string;
}

export interface Note {
  id: string;
  author: string;
  at: string;
  text: string;
  /** What it said before it was changed, the oldest first. */
  earlier_texts?: string[];
  items?: KeptItem[];
  comments?: { author: string; at?: string; text: string }[];
  read_at: string;
  gone_since?: string;
}

/** What LINE keeps beside the messages of a chat. */
export interface Keepsakes {
  albums: Album[];
  notes: Note[];
}

export interface MessageRecord {
  format_version: number;
  id: string;
  chat_id: string;
  seq: number;
  timestamp: string;
  timestamp_precision: 'millisecond' | 'second' | 'minute';
  sender: Sender;
  type: MessageType;
  text: string | null;
  media: MediaAttachment | null;
  reply_to: string | null;
  unsent: boolean;
  edited: boolean;
  reactions: string[];
  source: string;
  raw?: {
    reply_quote?: string | null;
  } | null;
  readings?: Reading[];
}

export interface MediaItem {
  chat_id: string;
  chat_title: string;
  seq: number;
  message_id: string;
  timestamp: string;
  sender: Sender;
  type: MessageType;
  text: string | null;
  media: MediaAttachment;
}

export interface SearchHit {
  message: MessageRecord;
  chat_title: string;
}

/** A note that was found by a search. */
export interface NoteHit {
  chat_id: string;
  chat_title: string;
  note_id: string;
  author: string;
  at: string;
  /** The note, or else what it said before or a comment on it. */
  text: string;
}

export interface ImportResult {
  chat_id: string;
  chat_title: string;
  parsed_count: number;
  appended_count: number;
  duplicate_count: number;
  /** Part of `appended_count` that was inserted before already stored messages. */
  backfilled_count: number;
  /** Messages that were there already and that this source tells differently. */
  differing_count?: number;
  /** Stored messages of the time the file covers that the file does not have. */
  not_in_source_count?: number;
  /** Messages that were not taken in, because the file does not fit the chat. */
  left_out_count?: number;
  /** How many minutes the clock of the file was ahead; the messages have the right time. */
  clock_off_minutes?: number;
  coverage?: ChatCoverage | null;
}

export type CollectorPhase =
  | 'stopped'
  | 'provisioning'
  | 'waiting_for_qr'
  | 'waiting_for_pin'
  | 'logged_in'
  | 'syncing'
  | 'session_expired'
  | 'error';

export interface CollectorConfig {
  agreed_terms: boolean;
  schedule_enabled: boolean;
  interval_minutes: number;
  select_all_chats: boolean;
  selected_chat_titles: string[];
  excluded_chat_titles: string[];
  self_display_name: string | null;
  save_stickers?: boolean;
  auto_download_media: boolean;
  auto_download_thumbnails?: boolean;
  auto_download_images?: boolean;
  auto_download_videos?: boolean;
  auto_download_files?: boolean;
  auto_download_stickers?: boolean;
  preserve_unread_badge?: boolean;
  keep_browser_running?: boolean;
  paused_until: string | null;
  source?: BackupSource;
  line_app_device?: LineAppDevice;
  line_app_android_serial?: string | null;
  line_app_method?: LineAppMethod;
  /** Every source in use, where there is more than one; empty means `source` alone. */
  sources?: BackupSource[];
  /** Every LINE app that is read; empty means `line_app_device` alone. */
  line_app_devices?: LineAppDevice[];
  readings_mode?: ReadingsMode;
  /** The ways of reading LINE on this computer; empty means `line_app_method` alone. */
  line_app_methods?: LineAppMethod[];
  /** The same for the Android device; empty means those of this computer. */
  line_app_android_methods?: LineAppMethod[];
  line_app_recognizer?: string | null;
  line_app_keep_screens?: boolean;
  line_app_keepsakes?: boolean;
  /** LINE for Mac stays behind the other windows while it is read. */
  line_app_background?: boolean;
  line_app_chat_minutes?: number | null;
  /** The ntfy topic notices are sent to, such as https://ntfy.sh/a-name-of-one's-own. */
  ntfy_url?: string | null;
  /** Whether a report of the week's backups is sent there once a week. */
  weekly_report?: boolean;
}

/** Where automatic backups take the chats from. */
export type BackupSource = 'chrome_extension' | 'line_app';
export type LineAppDevice = 'computer' | 'android';
export type LineAppMethod = 'auto' | 'export' | 'screen' | 'files' | 'ocr' | 'picture';

export interface LineAppRun {
  started_at: string | null;
  finished_at: string | null;
  chats: number;
  /** How many chats the run is to read, where the reader can tell; 0 where it cannot. */
  total?: number;
  messages_added: number;
  /** Photos, videos, voice messages and files that came with the messages. */
  files_added?: number;
  failed_chats: number;
  /** Chats the reader itself could not read. */
  chats_not_read?: number;
  /** Chats left alone because of their unread messages. */
  chats_unread?: number;
  /** The run ended early because LINE's memory was nearly used up. */
  line_was_full?: boolean;
  /** Messages that were read and not stored, because they fit nowhere into the chat. */
  messages_left_out?: number;
  /** Chats that were not come to, or could not be told from another. */
  chats_not_reached?: number;
  /** Chats that show no last message in the list, and were not opened for that. */
  chats_silent?: number;
  /** What came of trying out a version of LINE that is new here. */
  version_check?: {
    version: string;
    before: string;
    outcome: 'passed' | 'failed' | 'not_compared';
  };
  error: string | null;
  /** The way of reading that was used in the end. */
  method?: string | null;
  /** What the reader said on the way, such as why its first way of reading did not work. */
  note?: string | null;
}

export interface LineAppStatus {
  /** Whether the reader program is installed next to this one. */
  available: boolean;
  /** Whether LINE on this computer can stay behind the other windows (a Mac). */
  background?: boolean;
  /** Whether there is a LINE app for this computer to read at all: not on Linux. */
  computer?: boolean;
  running: boolean;
  /** Whether the run stands still because a pause was asked for. */
  paused?: boolean;
  run: LineAppRun | null;
  last_success: string | null;
}

export interface ChatLinkItem {
  chat_id: string;
  seq: number;
  timestamp: string;
  sender: Sender;
  url: string;
  context_text: string;
}

export interface IntegrityReport {
  chats_checked: number;
  messages_checked: number;
  media_files_verified: number;
  media_without_checksum?: number;
  media_missing: string[];
  media_hash_mismatch: string[];
  malformed_lines: string[];
  healthy: boolean;
}

export interface BackupGap {
  detected_at: string;
  resumed_at: string | null;
}

export interface HistoryGap {
  chat_id: string;
  chat_title: string;
  detected_at: string;
  after_timestamp: string;
  before_timestamp: string;
  unverified_overlap?: boolean;
}

export interface RetryHistoryGapResponse {
  bridged: boolean;
  backfilled_count: number;
  status: CollectorStatus;
}

export interface RemoteChatEntry {
  title: string;
  preview: string;
  date_label: string;
  unread_count: number;
  selected: boolean;
}

export interface SyncSummary {
  finished_at: string;
  chats_synced: number;
  chats_skipped_unchanged?: number;
  chats_deferred_unread?: number;
  chats_failed?: number;
  messages_appended: number;
  images_saved: number;
  unsent_detected?: number;
  history_gaps_detected?: number;
}

export interface CollectorStatus {
  phase: CollectorPhase;
  qr_data_url: string | null;
  pin_code: string | null;
  account_name: string | null;
  current_sync_chat: string | null;
  last_sync: SyncSummary | null;
  error_message: string | null;
  gaps: BackupGap[];
  history_gaps?: HistoryGap[];
  config: CollectorConfig;
}

export interface AutostartStatus {
  supported: boolean;
  enabled: boolean;
}

export interface McpStatus {
  enabled: boolean;
  executable_path: string;
  backup_dir: string;
  vault_encrypted: boolean;
}

export interface RulePackMeta {
  rule_version: number;
  min_app_version: string;
  target_extension_version: string;
}

/** `supported` is false in a browser, where the page has to start the download itself. */
export interface SaveResult {
  supported: boolean;
  saved_path: string | null;
}

const SS_SERVER_TOKEN = 'glb.serverToken';

function getConfig(): GlbBootstrap {
  if (window.__GLB_BOOTSTRAP__) {
    return window.__GLB_BOOTSTRAP__;
  }
  const savedToken = sessionStorage.getItem(SS_SERVER_TOKEN) ?? undefined;
  return { apiBaseUrl: '', token: savedToken };
}

export function setServerSessionToken(token: string | null) {
  if (token) {
    sessionStorage.setItem(SS_SERVER_TOKEN, token);
  } else {
    sessionStorage.removeItem(SS_SERVER_TOKEN);
  }
}

export function hasServerSessionToken(): boolean {
  return sessionStorage.getItem(SS_SERVER_TOKEN) !== null;
}

const unauthorizedListeners = new Set<() => void>();

/** Get notified when the server no longer accepts the session token. */
export function onUnauthorized(listener: () => void): () => void {
  unauthorizedListeners.add(listener);
  return () => {
    unauthorizedListeners.delete(listener);
  };
}

export function hasInjectedDesktopToken(): boolean {
  return Boolean(window.__GLB_BOOTSTRAP__?.token);
}

export function buildMediaUrl(chatId: string, relMediaPath: string): string {
  if (IS_DEMO) return demo?.demoMediaUrl(relMediaPath) ?? '';
  const { apiBaseUrl, token } = getConfig();
  const stripped = relMediaPath.startsWith('media/')
    ? relMediaPath.slice('media/'.length)
    : relMediaPath;
  const encodedPath = stripped
    .split('/')
    .map((seg) => encodeURIComponent(seg))
    .join('/');
  const qs = token ? `?token=${encodeURIComponent(token)}` : '';
  return `${apiBaseUrl}/api/chats/${encodeURIComponent(chatId)}/media/${encodedPath}${qs}`;
}

export function buildAvatarUrl(senderId: string): string {
  if (IS_DEMO) return '';
  const { apiBaseUrl, token } = getConfig();
  const qs = token ? `?token=${encodeURIComponent(token)}` : '';
  return `${apiBaseUrl}/api/avatars/${encodeURIComponent(senderId)}${qs}`;
}

export function buildZipExportUrl(chatId: string, selfSender?: string): string {
  const { apiBaseUrl, token } = getConfig();
  const params = new URLSearchParams();
  if (selfSender) params.set('self_sender', selfSender);
  if (token) params.set('token', token);
  const qs = params.toString();
  return `${apiBaseUrl}/api/chats/${encodeURIComponent(chatId)}/export/zip${qs ? `?${qs}` : ''}`;
}

function arrayBufferToBase64(buffer: ArrayBuffer): string {
  const bytes = new Uint8Array(buffer);
  const chunkSize = 0x8000;
  let binary = '';
  for (let i = 0; i < bytes.length; i += chunkSize) {
    const sub = bytes.subarray(i, i + chunkSize);
    binary += String.fromCharCode(...sub);
  }
  return btoa(binary);
}

async function apiFetch<T>(path: string, init?: RequestInit): Promise<T> {
  if (IS_DEMO) {
    if (!demo) throw new Error('The demo has not been loaded');
    const body = typeof init?.body === 'string' ? JSON.parse(init.body) : undefined;
    return demo.demoRequest(path, init?.method ?? 'GET', body) as T;
  }
  const { apiBaseUrl, token } = getConfig();
  const headers = new Headers(init?.headers);
  if (token) {
    headers.set('X-GLB-Token', token);
  }
  if (init?.body && !headers.has('Content-Type')) {
    headers.set('Content-Type', 'application/json');
  }

  const res = await fetch(`${apiBaseUrl}${path}`, {
    ...init,
    headers,
  });

  if (res.status === 401 && !path.startsWith('/api/auth/') && !hasInjectedDesktopToken()) {
    setServerSessionToken(null);
    unauthorizedListeners.forEach((listener) => listener());
  }
  if (!res.ok) {
    let errMsg = `HTTP ${res.status}`;
    try {
      const data = await res.json();
      if (data?.error) errMsg = data.error;
    } catch {
      // ignore
    }
    throw new Error(errMsg);
  }

  return res.json() as Promise<T>;
}

export const api = {
  getCapabilities: () => apiFetch<Capabilities>('/api/capabilities'),
  getStatus: () => apiFetch<SystemStatus>('/api/status'),
  listAccounts: () => apiFetch<AccountProfile[]>('/api/accounts'),
  createAccount: (label: string) =>
    apiFetch<AccountProfile[]>('/api/accounts', {
      method: 'POST',
      body: JSON.stringify({ label }),
    }),
  switchAccount: (account_id: string) =>
    apiFetch<AccountProfile[]>('/api/accounts/switch', {
      method: 'POST',
      body: JSON.stringify({ account_id }),
    }),
  removeAccount: (accountId: string) =>
    apiFetch<AccountProfile[]>(`/api/accounts/${encodeURIComponent(accountId)}`, {
      method: 'DELETE',
    }),
  getEncryptionStatus: () => apiFetch<EncryptionStatus>('/api/encryption/status'),
  unlockEncryption: (password: string) =>
    apiFetch<EncryptionStatus>('/api/encryption/unlock', {
      method: 'POST',
      body: JSON.stringify({ password }),
    }),
  enableEncryption: (password: string) =>
    apiFetch<EncryptionStatus>('/api/encryption/enable', {
      method: 'POST',
      body: JSON.stringify({ password }),
    }),
  disableEncryption: (password: string) =>
    apiFetch<EncryptionStatus>('/api/encryption/disable', {
      method: 'POST',
      body: JSON.stringify({ password }),
    }),
  openExternalUrl: (url: string) =>
    apiFetch<{ supported: boolean }>('/api/system/open-url', {
      method: 'POST',
      body: JSON.stringify({ url }),
    }),
  listChats: () => apiFetch<ChatSummary[]>('/api/chats'),
  getChat: (chatId: string) =>
    apiFetch<ChatInfo>(`/api/chats/${encodeURIComponent(chatId)}`),
  getReadingRuns: (chatId: string) =>
    apiFetch<{ runs: ReadingRun[]; differing: MessageRecord[] }>(
      `/api/chats/${encodeURIComponent(chatId)}/readings`
    ),
  getMessages: (
    chatId: string,
    opts?: {
      beforeSeq?: number;
      afterSeq?: number;
      aroundSeq?: number;
      aroundId?: string;
      limit?: number;
    }
  ) => {
    const params = new URLSearchParams();
    if (opts?.beforeSeq) params.set('before_seq', String(opts.beforeSeq));
    if (opts?.afterSeq) params.set('after_seq', String(opts.afterSeq));
    if (opts?.aroundSeq) params.set('around_seq', String(opts.aroundSeq));
    if (opts?.aroundId) params.set('around_id', opts.aroundId);
    if (opts?.limit) params.set('limit', String(opts.limit));
    const qs = params.toString();
    return apiFetch<MessageRecord[]>(
      `/api/chats/${encodeURIComponent(chatId)}/messages${qs ? `?${qs}` : ''}`
    );
  },
  deleteChat: (chatId: string, stopBackup: boolean) =>
    apiFetch<TrashedChat>(`/api/chats/${encodeURIComponent(chatId)}`, {
      method: 'DELETE',
      body: JSON.stringify({ stop_backup: stopBackup }),
    }),
  deleteMessages: (chatId: string, ids: string[]) =>
    apiFetch<{ messages: number }>(`/api/chats/${encodeURIComponent(chatId)}/messages/delete`, {
      method: 'POST',
      body: JSON.stringify({ ids }),
    }),
  getArchiveOverview: () => apiFetch<ArchiveOverview>('/api/archive'),
  saveArchiveSettings: (targetDir: string, auto: boolean) =>
    apiFetch<ArchiveOverview>('/api/archive/settings', {
      method: 'POST',
      body: JSON.stringify({ target_dir: targetDir, auto }),
    }),
  saveArchiveRemote: (remote: RemoteSettings) =>
    apiFetch<ArchiveOverview>('/api/archive/remote', {
      method: 'POST',
      body: JSON.stringify(remote),
    }),
  uploadArchive: (month: string) =>
    apiFetch<ArchiveOverview>(`/api/archive/months/${encodeURIComponent(month)}/upload`, {
      method: 'POST',
      body: '{}',
    }),
  deleteArchiveFile: (month: string) =>
    apiFetch<ArchiveOverview>(`/api/archive/months/${encodeURIComponent(month)}/file`, {
      method: 'DELETE',
    }),
  archiveMonth: (month: string) =>
    apiFetch<ArchiveEntry>(`/api/archive/months/${encodeURIComponent(month)}`, {
      method: 'POST',
      body: '{}',
    }),
  removeArchivedMonth: (month: string) =>
    apiFetch<{ messages: number }>(`/api/archive/months/${encodeURIComponent(month)}/local`, {
      method: 'DELETE',
    }),
  importArchive: (file: string, password?: string) =>
    apiFetch<{ chats: number; messages_added: number; beside?: number }>('/api/archive/import', {
      method: 'POST',
      body: JSON.stringify({ file, password }),
    }),
  listTrash: () => apiFetch<TrashListing>('/api/trash'),
  emptyTrash: () => apiFetch<unknown>('/api/trash', { method: 'DELETE' }),
  restoreTrashedChat: (trashId: string) =>
    apiFetch<{ chat_id: string }>(`/api/trash/chats/${encodeURIComponent(trashId)}/restore`, {
      method: 'POST',
      body: '{}',
    }),
  purgeTrashedChat: (trashId: string) =>
    apiFetch<unknown>(`/api/trash/chats/${encodeURIComponent(trashId)}`, { method: 'DELETE' }),
  restoreTrashedMessages: (chatId: string, ids: string[]) =>
    apiFetch<unknown>(`/api/trash/messages/${encodeURIComponent(chatId)}/restore`, {
      method: 'POST',
      body: JSON.stringify({ ids }),
    }),
  purgeTrashedMessages: (chatId: string, ids: string[]) =>
    apiFetch<unknown>(`/api/trash/messages/${encodeURIComponent(chatId)}/purge`, {
      method: 'POST',
      body: JSON.stringify({ ids }),
    }),
  importTxt: (content: string, filename?: string, chatTitle?: string) =>
    apiFetch<ImportResult>('/api/import/txt', {
      method: 'POST',
      body: JSON.stringify({
        content,
        filename,
        chat_title: chatTitle || undefined,
      }),
    }),
  attachMedia: async (chatId: string, file: File, targetId?: string) => {
    const buf = await file.arrayBuffer();
    const data_base64 = arrayBufferToBase64(buf);
    return apiFetch<MessageRecord>(
      `/api/chats/${encodeURIComponent(chatId)}/media`,
      {
        method: 'POST',
        body: JSON.stringify({
          target_id: targetId,
          filename: file.name,
          mime: file.type || undefined,
          data_base64,
        }),
      }
    );
  },
  getKeepsakes: (chatId: string) =>
    apiFetch<Keepsakes>(`/api/chats/${encodeURIComponent(chatId)}/keepsakes`),
  /** Add one file to the album of this name, which is made if there is none. */
  addToAlbum: async (chatId: string, name: string, file: File) => {
    const data_base64 = arrayBufferToBase64(await file.arrayBuffer());
    return apiFetch<{ album_id: string; added: boolean; items: number }>(
      `/api/chats/${encodeURIComponent(chatId)}/keepsakes/albums`,
      {
        method: 'POST',
        body: JSON.stringify({ name, filename: file.name, data_base64 }),
      }
    );
  },
  listMedia: (chatId?: string) => {
    const params = new URLSearchParams({ limit: '2000' });
    if (chatId) params.set('chat_id', chatId);
    return apiFetch<MediaItem[]>(`/api/media?${params}`);
  },
  saveMediaToDownloads: (chatId: string, mediaPath: string, filename?: string) =>
    apiFetch<SaveResult>(
      `/api/chats/${encodeURIComponent(chatId)}/media/save`,
      {
        method: 'POST',
        body: JSON.stringify({ media_path: mediaPath, filename }),
      }
    ),
  saveTextToDownloads: (filename: string, content: string) =>
    apiFetch<SaveResult>(
      '/api/system/save-text',
      {
        method: 'POST',
        body: JSON.stringify({ filename, content }),
      }
    ),
  search: (
    q: string,
    chatId?: string,
    msgType?: string,
    dateFrom?: string,
    dateTo?: string
  ) => {
    const params = new URLSearchParams({ q });
    if (chatId) params.set('chat_id', chatId);
    if (msgType) params.set('msg_type', msgType);
    if (dateFrom) params.set('date_from', dateFrom);
    if (dateTo) params.set('date_to', dateTo);
    return apiFetch<SearchHit[]>(`/api/search?${params.toString()}`);
  },
  searchNotes: (q: string, chatId?: string, dateFrom?: string, dateTo?: string) => {
    const params = new URLSearchParams({ q });
    if (chatId) params.set('chat_id', chatId);
    if (dateFrom) params.set('date_from', dateFrom);
    if (dateTo) params.set('date_to', dateTo);
    return apiFetch<NoteHit[]>(`/api/search/notes?${params.toString()}`);
  },
  exportHtml: (chatId: string, selfSender?: string) => {
    const params = new URLSearchParams();
    if (selfSender) params.set('self_sender', selfSender);
    const qs = params.toString();
    return apiFetch<{ filename: string; html: string }>(
      `/api/chats/${encodeURIComponent(chatId)}/export/html${qs ? `?${qs}` : ''}`
    );
  },
  exportData: (chatId: string, format: DataExportFormat, dateFrom?: string, dateTo?: string) => {
    const params = new URLSearchParams({ format });
    if (dateFrom) params.set('date_from', dateFrom);
    if (dateTo) params.set('date_to', dateTo);
    return apiFetch<{ filename: string; content: string }>(
      `/api/chats/${encodeURIComponent(chatId)}/export/data?${params.toString()}`
    );
  },
  saveChatZipToDownloads: (chatId: string, selfSender?: string) =>
    apiFetch<SaveResult>(
      `/api/chats/${encodeURIComponent(chatId)}/export/zip/save`,
      {
        method: 'POST',
        body: JSON.stringify({ self_sender: selfSender || undefined }),
      }
    ),
  getChatLinks: (chatId: string) =>
    apiFetch<ChatLinkItem[]>(
      `/api/chats/${encodeURIComponent(chatId)}/links?limit=300`
    ),
  verifyIntegrity: () =>
    apiFetch<IntegrityReport>('/api/integrity/verify', { method: 'POST' }),
  rebuildIndex: () =>
    apiFetch<{ chat_count: number; message_count: number }>(
      '/api/index/rebuild',
      { method: 'POST' }
    ),
  getDiagnostics: () => apiFetch<Record<string, unknown>>('/api/diagnostics'),
  getAutostart: () =>
    apiFetch<AutostartStatus>('/api/system/autostart'),
  setAutostart: (enabled: boolean) =>
    apiFetch<AutostartStatus>('/api/system/autostart', {
      method: 'POST',
      body: JSON.stringify({ enabled }),
    }),
  getMcpStatus: () => apiFetch<McpStatus>('/api/mcp/status'),
  setMcpConfig: (enabled: boolean) =>
    apiFetch<McpStatus>('/api/mcp/config', {
      method: 'POST',
      body: JSON.stringify({ enabled }),
    }),
  setBackupDir: (backup_dir: string) =>
    apiFetch<SystemStatus>('/api/system/backup-dir', {
      method: 'POST',
      body: JSON.stringify({ backup_dir }),
    }),
  pickFolder: () =>
    apiFetch<{ supported: boolean; path: string | null }>(
      '/api/system/pick-folder',
      { method: 'POST' }
    ),
  checkAppUpdate: () =>
    apiFetch<AppUpdateCheckResult>('/api/system/update-check', {
      method: 'POST',
    }),
  restartBackup: () =>
    apiFetch<unknown>('/api/line-app/restart', { method: 'POST' }),
  restartApp: () =>
    apiFetch<{ restarting: boolean }>('/api/system/restart', { method: 'POST' }),
  installAppUpdate: () =>
    apiFetch<{ installed: boolean }>('/api/system/update-install', {
      method: 'POST',
    }),
  pauseCollector: (mode: '1h' | 'tomorrow' | 'indefinite' | 'resume') =>
    apiFetch<CollectorStatus>('/api/collector/pause', {
      method: 'POST',
      body: JSON.stringify({ mode }),
    }),
  getCollectorStatus: () => apiFetch<CollectorStatus>('/api/collector/status'),
  getLineAppStatus: () => apiFetch<LineAppStatus>('/api/line-app/status'),
  /** `unchecked`: also with a version of LINE that was not read well when it was tried out. */
  syncLineApp: (unchecked = false) =>
    apiFetch<LineAppStatus>('/api/line-app/sync', {
      method: 'POST',
      body: JSON.stringify({ unchecked }),
    }),
  /** Hold the run back (`pause`), let it go on (`resume`) or end it (`stop`). */
  steerLineApp: (what: 'pause' | 'resume' | 'stop') =>
    apiFetch<LineAppStatus>(`/api/line-app/${what}`, { method: 'POST' }),
  startCollectorLogin: () =>
    apiFetch<CollectorStatus>('/api/collector/login', { method: 'POST' }),
  stopCollectorLogout: () =>
    apiFetch<CollectorStatus>('/api/collector/logout', { method: 'POST' }),
  listCollectorChats: (refresh = false) =>
    apiFetch<RemoteChatEntry[]>(
      `/api/collector/chats${refresh ? '?refresh=true' : ''}`
    ),
  testNotice: (ntfyUrl: string) =>
    apiFetch<{ sent: boolean }>('/api/notify/test', {
      method: 'POST',
      body: JSON.stringify({ ntfy_url: ntfyUrl }),
    }),
  saveCollectorConfig: (cfg: CollectorConfig) =>
    apiFetch<CollectorConfig>('/api/collector/config', {
      method: 'POST',
      body: JSON.stringify(cfg),
    }),
  triggerCollectorSync: () =>
    apiFetch<CollectorStatus>('/api/collector/sync', { method: 'POST' }),
  retryHistoryGap: (chat_id: string) =>
    apiFetch<RetryHistoryGapResponse>('/api/collector/history-gaps/retry', {
      method: 'POST',
      body: JSON.stringify({ chat_id }),
    }),
  dismissHistoryGap: (chat_id: string, after_timestamp?: string) =>
    apiFetch<CollectorStatus>('/api/collector/history-gaps/dismiss', {
      method: 'POST',
      body: JSON.stringify({ chat_id, after_timestamp }),
    }),
  checkAuthRequired: () =>
    apiFetch<{ required: boolean }>('/api/auth/required'),
  loginWithPassword: (password: string) =>
    apiFetch<{ token: string }>('/api/auth/login', {
      method: 'POST',
      body: JSON.stringify({ password }),
    }),
  getRulePackMeta: () =>
    apiFetch<RulePackMeta>('/api/collector/rules'),
  updateRulePack: (url?: string) =>
    apiFetch<RulePackMeta>('/api/collector/rules/update', {
      method: 'POST',
      body: JSON.stringify({ url: url || undefined }),
    }),
};
