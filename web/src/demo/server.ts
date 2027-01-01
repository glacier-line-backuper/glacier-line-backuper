/**
 * Stands in for the backend in the demo build: answers the web interface's requests from the
 * made-up chats in `data.ts`, keeping every change in memory until the page is reloaded.
 */
import {
  ChatLinkItem,
  ChatSummary,
  CollectorStatus,
  MediaItem,
  LineAppStatus,
  MessageRecord,
  NoteHit,
  SearchHit,
  TrashedChat,
} from '../api';
import {
  buildDemoChats,
  DemoChat,
  DemoLocale,
  demoMedia,
  demoRemoteChats,
  SELF_NAMES,
} from './data';
import { sourcesDiffer } from '../lib/readings';

const BACKUP_DIR = '~/Documents/GLB';
const RETENTION_DAYS = 30;
const DAY_MS = 86_400_000;

interface TrashedDemoChat {
  meta: TrashedChat;
  chat: DemoChat;
}

/** The language the made-up chats are in: `?lang=`, else the chosen one, else the browser's. */
function demoLocale(): DemoLocale {
  const known = (value: string | null): DemoLocale | null => {
    const lower = (value ?? '').toLowerCase();
    if (lower.startsWith('zh')) return 'zh-TW';
    if (lower.startsWith('en')) return 'en';
    if (lower.startsWith('ja')) return 'ja';
    if (lower.startsWith('th')) return 'th';
    return null;
  };
  const asked = known(new URLSearchParams(location.search).get('lang'));
  if (asked) localStorage.setItem('glb.locale', asked);
  const chosen = asked ?? known(localStorage.getItem('glb.locale')) ?? known(navigator.language) ?? 'en';
  // A first visit opens in the visitor's language, like the chats.
  if (localStorage.getItem('glb.locale') === null) localStorage.setItem('glb.locale', chosen);
  return chosen;
}

const LOCALE = demoLocale();
const SELF_NAME = SELF_NAMES[LOCALE];
const ACCOUNT_LABELS = {
  'zh-TW': '主要 LINE 帳號',
  en: 'Main LINE account',
  ja: 'メイン LINE',
  th: 'บัญชี LINE หลัก',
} as const;
let chats = buildDemoChats(LOCALE);
const trashedChats: TrashedDemoChat[] = [];
/** Message id -> when it was moved to the trash. */
const trashedAt = new Map<string, string>();

const collector: CollectorStatus = {
  phase: 'logged_in',
  qr_data_url: null,
  pin_code: null,
  account_name: SELF_NAME,
  current_sync_chat: null,
  last_sync: {
    finished_at: new Date(Date.now() - 12 * 60_000).toISOString(),
    chats_synced: 2,
    chats_skipped_unchanged: 4,
    messages_appended: 5,
    images_saved: 1,
  },
  error_message: null,
  gaps: [],
  history_gaps: [],
  config: {
    agreed_terms: true,
    schedule_enabled: true,
    interval_minutes: 30,
    select_all_chats: true,
    selected_chat_titles: [],
    excluded_chat_titles: [],
    self_display_name: SELF_NAME,
    save_stickers: true,
    auto_download_media: true,
    auto_download_thumbnails: true,
    auto_download_images: true,
    auto_download_videos: true,
    auto_download_files: true,
    auto_download_stickers: true,
    preserve_unread_badge: true,
    keep_browser_running: false,
    paused_until: null,
  },
};

/** A backup from the LINE app that finds nothing new, and takes a moment for it. */
const DEMO_RUN_MS = 4000;
const lineApp: LineAppStatus = {
  available: true,
  computer: true,
  background: false,
  running: false,
  paused: false,
  run: null,
  last_success: null,
};

function startLineApp(): LineAppStatus {
  const run = { started_at: new Date().toISOString(), chats: 0, messages_added: 0, failed_chats: 0 };
  lineApp.running = true;
  lineApp.run = { ...run, total: chats.length, finished_at: null, error: null };
  setTimeout(() => {
    const finished_at = new Date().toISOString();
    lineApp.running = false;
    lineApp.paused = false;
    lineApp.run = { ...run, chats: chats.length, finished_at, error: null };
    lineApp.last_success = finished_at;
  }, DEMO_RUN_MS);
  return { ...lineApp };
}

export class DemoError extends Error {}

const UNAVAILABLE = {
  'zh-TW': '展示版使用模擬資料，不提供這項功能。',
  en: 'The demo runs on made-up data and does not offer this.',
  ja: 'デモ版は架空のデータで動いているため、この機能は使えません。',
  th: 'เวอร์ชันสาธิตใช้ข้อมูลสมมติ จึงไม่มีฟังก์ชันนี้',
} as const;

const unavailable = () =>
  new DemoError(UNAVAILABLE[LOCALE]);

const visible = (chat: DemoChat) => chat.messages.filter((m) => !trashedAt.has(m.id));

function find(chatId: string): DemoChat {
  const chat = chats.find((c) => c.info.chat_id === chatId);
  if (!chat) throw new DemoError('找不到聊天室');
  return chat;
}

function summary(chat: DemoChat): ChatSummary {
  const shown = visible(chat);
  const last = shown.at(-1);
  return {
    chat_id: chat.info.chat_id,
    title: chat.info.title,
    is_group: chat.info.is_group,
    member_count: chat.info.members.length,
    message_count: shown.length,
    last_message_at: last?.timestamp ?? null,
    last_message_preview: last ? (last.text ?? `[${last.type}]`) : null,
    differing_count: shown.filter(sourcesDiffer).length,
    coverage: chat.coverage ?? null,
  };
}

function window(shown: MessageRecord[], query: URLSearchParams): MessageRecord[] {
  const limit = Number(query.get('limit')) || 200;
  const number = (key: string) => (query.has(key) ? Number(query.get(key)) : undefined);
  const before = number('before_seq');
  const after = number('after_seq');
  let around = number('around_seq');
  const aroundId = query.get('around_id');
  if (aroundId) around = shown.find((m) => m.id === aroundId)?.seq ?? around;
  if (before !== undefined) return shown.filter((m) => m.seq < before).slice(-limit);
  if (after !== undefined) return shown.filter((m) => m.seq > after).slice(0, limit);
  if (around !== undefined) {
    const index = Math.max(0, shown.findIndex((m) => m.seq >= around));
    const start = Math.max(0, index - Math.floor(limit / 2));
    return shown.slice(start, start + limit);
  }
  return shown.slice(-limit);
}

function mediaItems(chatId: string | null): MediaItem[] {
  return chats
    .filter((chat) => !chatId || chat.info.chat_id === chatId)
    .flatMap((chat) =>
      visible(chat)
        .filter((m) => m.media)
        .map((m) => ({
          chat_id: m.chat_id,
          chat_title: chat.info.title,
          seq: m.seq,
          message_id: m.id,
          timestamp: m.timestamp,
          sender: m.sender,
          type: m.type,
          text: m.text,
          media: m.media!,
        }))
    )
    .sort((a, b) => b.timestamp.localeCompare(a.timestamp));
}

function search(query: URLSearchParams): SearchHit[] {
  const q = (query.get('q') ?? '').trim().toLowerCase();
  const chatId = query.get('chat_id');
  const type = query.get('msg_type');
  const from = query.get('date_from');
  const to = query.get('date_to');
  return chats
    .filter((chat) => !chatId || chat.info.chat_id === chatId)
    .flatMap((chat) =>
      visible(chat)
        .filter((m) => !q || (m.text ?? '').toLowerCase().includes(q))
        .filter((m) => !type || m.type === type)
        .filter((m) => !from || m.timestamp.slice(0, 10) >= from)
        .filter((m) => !to || m.timestamp.slice(0, 10) <= to)
        .map((message) => ({ message, chat_title: chat.info.title }))
    )
    .sort((a, b) => b.message.timestamp.localeCompare(a.message.timestamp))
    .slice(0, 200);
}

function searchNotes(query: URLSearchParams): NoteHit[] {
  const q = (query.get('q') ?? '').trim().toLowerCase();
  const chatId = query.get('chat_id');
  const [from, to] = [query.get('date_from'), query.get('date_to')];
  if (!q && !from && !to) return [];
  return chats
    .filter((chat) => !chatId || chat.info.chat_id === chatId)
    .flatMap((chat) =>
      (chat.keepsakes?.notes ?? [])
        .filter((note) => !from || note.at.slice(0, 10) >= from)
        .filter((note) => !to || note.at.slice(0, 10) <= to)
        .flatMap((note) => {
          const comments = (note.comments ?? []).map((c) => `${c.author}: ${c.text}`);
          const has = (text: string) => text.toLowerCase().includes(q);
          const text = has(note.author)
            ? note.text
            : [note.text, ...(note.earlier_texts ?? []), ...comments].find(has);
          if (text === undefined) return [];
          const { chat_id, title } = chat.info;
          return { chat_id, chat_title: title, note_id: note.id, author: note.author, at: note.at, text };
        })
    );
}

/** Add a file to an album, as the backend does. */
function addToAlbum(chat: DemoChat, name: string, filename: string, base64: string) {
  const now = new Date().toISOString();
  const kept = (chat.keepsakes ??= { albums: [], notes: [] });
  let album = kept.albums.find((a) => a.name === name);
  if (!album) {
    album = { id: `demo-${Date.now()}`, name, items: [], whole: false, read_at: now };
    kept.albums.push(album);
  }
  const added = !album.items.some((item) => item.sha256 === base64);
  if (added) {
    const path = `media/albums/${album.id}/${album.items.length}-${filename}`;
    const isVideo = /\.(mp4|mov|webm)$/i.test(filename);
    const mime = isVideo ? 'video/mp4' : 'image/jpeg';
    demoMedia.set(path, `data:${mime};base64,${base64}`);
    // (The content stands in for its checksum.)
    album.items.push({ path, mime, size: base64.length * 0.75, sha256: base64, since: now });
  }
  return { album_id: album.id, added, items: album.items.length };
}

function links(chat: DemoChat): ChatLinkItem[] {
  return visible(chat).flatMap((m) =>
    Array.from((m.text ?? '').matchAll(/https?:\/\/\S+/g), ([url]) => ({
      chat_id: m.chat_id,
      seq: m.seq,
      timestamp: m.timestamp,
      sender: m.sender,
      url,
      context_text: m.text ?? '',
    }))
  );
}

function status() {
  const all = chats.flatMap(visible);
  const count = (type: string) => all.filter((m) => m.media && m.type === type).length;
  const mediaBytes = all.reduce((sum, m) => sum + (m.type === 'sticker' ? 0 : (m.media?.size ?? 0)), 0);
  const jsonl = all.length * 412;
  const stickers = new Set(all.filter((m) => m.type === 'sticker').map((m) => m.media?.path)).size;
  const albums = chats.flatMap((chat) => chat.keepsakes?.albums ?? []);
  const kept = {
    albums: albums.length,
    album_items: albums.reduce((sum, album) => sum + album.items.length, 0),
    notes: chats.reduce((sum, chat) => sum + (chat.keepsakes?.notes.length ?? 0), 0),
  };
  const storage = {
    jsonl_bytes: jsonl,
    media_bytes: mediaBytes,
    sticker_bytes: stickers * 12_400,
    avatar_bytes: 0,
    index_db_bytes: 262_144,
    backup_bytes: jsonl + mediaBytes + stickers * 12_400,
    total_bytes: jsonl + mediaBytes + stickers * 12_400 + 262_144,
  };
  return {
    backup_dir: BACKUP_DIR,
    is_cloud_synced: false,
    free_disk_bytes: 182 * 1024 ** 3,
    process_memory_bytes: 96 * 1024 ** 2,
    chat_count: chats.length,
    message_count: all.length,
    image_count: count('image'),
    video_count: 0,
    file_count: count('file'),
    sticker_count: count('sticker'),
    kept,
    storage,
    avatar_ids: [],
    line_pc_installed: false,
  };
}

function archiveMonths() {
  const counts = new Map<string, number>();
  for (const m of chats.flatMap(visible)) {
    const month = m.timestamp.slice(0, 7);
    counts.set(month, (counts.get(month) ?? 0) + 1);
  }
  const thisMonth = new Date().toISOString().slice(0, 7);
  return Array.from(counts, ([month, local_messages]) => ({
    month,
    local_messages,
    finished: month < thisMonth,
    archive: null,
    file_present: false,
  })).sort((a, b) => b.month.localeCompare(a.month));
}

const purgeAt = (deletedAt: string) =>
  new Date(new Date(deletedAt).getTime() + RETENTION_DAYS * DAY_MS).toISOString();

function trash() {
  return {
    retention_days: RETENTION_DAYS,
    chats: trashedChats.map((entry) => entry.meta),
    messages: chats.flatMap((chat) =>
      chat.messages
        .filter((m) => trashedAt.has(m.id))
        .map((message) => ({
          chat_id: chat.info.chat_id,
          chat_title: chat.info.title,
          message,
          deleted_at: trashedAt.get(message.id)!,
          purge_at: purgeAt(trashedAt.get(message.id)!),
        }))
    ),
  };
}

function csv(messages: MessageRecord[]): string {
  const cell = (value: string) => `"${value.replace(/"/g, '""')}"`;
  const rows = messages.map((m) =>
    [m.timestamp, m.sender.display_name, m.type, m.text ?? ''].map(cell).join(',')
  );
  return ['timestamp,sender,type,text', ...rows].join('\n');
}

function html(chat: DemoChat): string {
  const escape = (text: string) =>
    text.replace(/[&<>]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;' })[c]!);
  const rows = visible(chat)
    .map(
      (m) =>
        `<p><b>${escape(m.sender.display_name)}</b> ` +
        `<small>${m.timestamp}</small><br>${escape(m.text ?? `[${m.type}]`)}</p>`
    )
    .join('\n');
  return `<!doctype html><meta charset="utf-8"><title>${escape(chat.info.title)}</title>\n${rows}`;
}

/** Answer one request of the web interface, or throw the error the backend would report. */
export function demoRequest(pathWithQuery: string, method: string, body: unknown): unknown {
  const url = new URL(pathWithQuery, 'http://demo.invalid');
  const path = decodeURIComponent(url.pathname.replace(/^\/api/, ''));
  const query = url.searchParams;
  const data = (body ?? {}) as Record<string, unknown>;
  const ids = (data.ids as string[] | undefined) ?? [];
  const now = new Date().toISOString();
  let m: RegExpMatchArray | null;

  switch (`${method} ${path}`) {
    case 'GET /auth/required':
      return { required: false };
    case 'GET /capabilities':
      return {
        app_name: 'Glacier Line Backuper',
        version: __APP_VERSION__,
        edition: 'desktop',
        collectors: ['txt', 'chrome_extension'],
        multi_account: true,
        ai_enabled: false,
      };
    case 'GET /status':
      return status();
    case 'GET /accounts':
      return [
        { id: 'default', label: ACCOUNT_LABELS[LOCALE], account_name: SELF_NAME, backup_dir: BACKUP_DIR, active: true },
      ];
    case 'GET /encryption/status':
      return { encrypted: false, locked: false };
    case 'GET /chats':
      return chats
        .map(summary)
        .sort((a, b) => (b.last_message_at ?? '').localeCompare(a.last_message_at ?? ''));
    case 'GET /media':
      return mediaItems(query.get('chat_id'));
    case 'GET /search':
      return search(query);
    case 'GET /search/notes':
      return searchNotes(query);
    case 'GET /archive':
      return { target_dir: null, auto: false, encrypted: false, months: archiveMonths(), files: [], needs_password: [], remote: null };
    case 'GET /trash':
      return trash();
    case 'DELETE /trash':
      trashedChats.length = 0;
      for (const chat of chats) chat.messages = visible(chat);
      trashedAt.clear();
      return {};
    case 'GET /collector/status':
      return collector;
    case 'POST /line-app/sync':
      return lineApp.running ? { ...lineApp } : startLineApp();
    case 'GET /line-app/status':
    case 'POST /line-app/stop':
      return { ...lineApp };
    case 'POST /line-app/pause':
    case 'POST /line-app/resume':
      lineApp.paused = lineApp.running && path.endsWith('pause');
      return { ...lineApp };
    case 'GET /collector/chats':
      return demoRemoteChats(chats, collector.config);
    case 'POST /collector/config':
      collector.config = data as unknown as CollectorStatus['config'];
      return collector.config;
    case 'POST /collector/sync':
      collector.last_sync = {
        finished_at: now,
        chats_synced: 0,
        chats_skipped_unchanged: chats.length,
        messages_appended: 0,
        images_saved: 0,
      };
      return collector;
    case 'POST /collector/pause':
      collector.config.paused_until =
        data.mode === 'resume' ? null : new Date(Date.now() + 3_600_000).toISOString();
      return collector;
    case 'GET /collector/rules':
      return { rule_version: 1, min_app_version: '0.1.0', target_extension_version: '3.7.2' };
    case 'GET /mcp/status':
      return { enabled: false, executable_path: 'glb-mcp', backup_dir: BACKUP_DIR, vault_encrypted: false };
    case 'GET /system/autostart':
      return { supported: false, enabled: false };
    case 'POST /system/update-check':
      return {
        supported: false,
        configured: false,
        update_available: false,
        latest_version: null,
        release_notes: null,
      };
    case 'POST /system/save-text':
    case 'POST /system/pick-folder':
      return { supported: false, saved_path: null, path: null };
    case 'POST /integrity/verify': {
      const all = chats.flatMap(visible);
      return {
        chats_checked: chats.length,
        messages_checked: all.length,
        media_files_verified: all.filter((msg) => msg.media).length,
        media_without_checksum: 0,
        media_missing: [],
        media_hash_mismatch: [],
        malformed_lines: [],
        healthy: true,
      };
    }
    case 'POST /index/rebuild':
      return { chat_count: chats.length, message_count: chats.flatMap(visible).length };
    case 'GET /diagnostics':
      return { demo: true, version: __APP_VERSION__ };
  }

  if ((m = path.match(/^\/chats\/([^/]+)$/))) {
    const chat = find(m[1]);
    if (method === 'GET') return chat.info;
    if (method === 'DELETE') {
      const meta: TrashedChat = {
        trash_id: `${chat.info.chat_id}__${Date.now()}`,
        chat_id: chat.info.chat_id,
        title: chat.info.title,
        is_group: chat.info.is_group,
        message_count: visible(chat).length,
        deleted_at: now,
        purge_at: purgeAt(now),
      };
      chats = chats.filter((c) => c !== chat);
      trashedChats.unshift({ meta, chat });
      if (data.stop_backup) collector.config.excluded_chat_titles.push(chat.info.title);
      return meta;
    }
  }
  if ((m = path.match(/^\/chats\/([^/]+)\/readings$/))) {
    return { runs: [], differing: visible(find(m[1])).filter(sourcesDiffer) };
  }
  if ((m = path.match(/^\/chats\/([^/]+)\/keepsakes$/))) {
    return structuredClone(find(m[1]).keepsakes ?? { albums: [], notes: [] });
  }
  if ((m = path.match(/^\/chats\/([^/]+)\/keepsakes\/albums$/))) {
    const [name, filename, base64] = [data.name, data.filename, data.data_base64].map(String);
    return addToAlbum(find(m[1]), name, filename, base64);
  }
  if ((m = path.match(/^\/chats\/([^/]+)\/messages$/)) && method === 'GET') {
    return window(visible(find(m[1])), query);
  }
  if ((m = path.match(/^\/chats\/([^/]+)\/messages\/delete$/))) {
    find(m[1]);
    ids.forEach((id) => trashedAt.set(id, now));
    return { chats: 0, messages: ids.length };
  }
  if ((m = path.match(/^\/chats\/([^/]+)\/links$/))) return links(find(m[1]));
  if ((m = path.match(/^\/chats\/([^/]+)\/export\/html$/))) {
    const chat = find(m[1]);
    return { filename: `${chat.info.title}.html`, html: html(chat) };
  }
  if ((m = path.match(/^\/chats\/([^/]+)\/export\/data$/))) {
    const chat = find(m[1]);
    const format = query.get('format') === 'json' ? 'json' : 'csv';
    const shown = visible(chat);
    return {
      filename: `${chat.info.title}.${format}`,
      content: format === 'json' ? JSON.stringify(shown, null, 2) : csv(shown),
    };
  }
  if (path.match(/^\/chats\/[^/]+\/(media\/save|export\/zip\/save)$/)) {
    throw unavailable();
  }
  if ((m = path.match(/^\/trash\/chats\/([^/]+)\/restore$/))) {
    const index = trashedChats.findIndex((entry) => entry.meta.trash_id === m![1]);
    if (index < 0) throw new DemoError('垃圾桶中找不到這個聊天室');
    const [entry] = trashedChats.splice(index, 1);
    chats.push(entry.chat);
    return { chat_id: entry.meta.chat_id };
  }
  if ((m = path.match(/^\/trash\/chats\/([^/]+)$/)) && method === 'DELETE') {
    const index = trashedChats.findIndex((entry) => entry.meta.trash_id === m![1]);
    if (index >= 0) trashedChats.splice(index, 1);
    return { chats: 1, messages: 0 };
  }
  if ((m = path.match(/^\/trash\/messages\/([^/]+)\/restore$/))) {
    ids.forEach((id) => trashedAt.delete(id));
    return { chats: 0, messages: ids.length };
  }
  if ((m = path.match(/^\/trash\/messages\/([^/]+)\/purge$/))) {
    const chat = find(m[1]);
    chat.messages = chat.messages.filter((msg) => !ids.includes(msg.id));
    ids.forEach((id) => trashedAt.delete(id));
    return { chats: 0, messages: ids.length };
  }
  throw unavailable();
}

/** Show the made-up owner's messages on the right from the first visit. */
export function seedDemoPreferences(): void {
  const stored = localStorage.getItem('glb.defaultSelfName');
  // Follows the language, unless the visitor typed a name of their own.
  if (stored === null || (Object.values(SELF_NAMES) as string[]).includes(stored)) {
    localStorage.setItem('glb.defaultSelfName', SELF_NAME);
  }
}

/** What an `<img>` or a download link of the demo should load for a stored media path. */
export function demoMediaUrl(relMediaPath: string): string {
  return demoMedia.get(relMediaPath) ?? demoMedia.get(`media/${relMediaPath}`) ?? '';
}
