import { api, buildMediaUrl, buildZipExportUrl } from '../api';
import { mediaFileName, MediaRef } from './media';
import { phoneBridge } from './phone';

/**
 * The desktop app saves files itself and returns their location. In a browser these functions
 * start a normal download and return `null`.
 */
type SavedPath = Promise<string | null>;

function startBrowserDownload(url: string, filename: string) {
  const link = document.createElement('a');
  link.href = url;
  link.download = filename;
  document.body.appendChild(link);
  link.click();
  link.remove();
}

export async function saveMedia(item: MediaRef): SavedPath {
  const filename = mediaFileName(item.path);
  const res = await api.saveMediaToDownloads(item.chatId, item.path, filename);
  if (!res.supported) startBrowserDownload(buildMediaUrl(item.chatId, item.path), filename);
  return res.saved_path;
}

export async function saveChatZip(chatId: string, selfSender?: string): SavedPath {
  const res = await api.saveChatZipToDownloads(chatId, selfSender);
  // The server names the file.
  if (!res.supported) startBrowserDownload(buildZipExportUrl(chatId, selfSender), '');
  return res.saved_path;
}

export async function saveText(filename: string, content: string, mime: string): SavedPath {
  const phone = phoneBridge();
  // (A method of such an object has to be called on it.)
  if (phone?.saveText) return phone.saveText(filename, mime, content) || null;
  const res = await api.saveTextToDownloads(filename, content);
  if (!res.supported) {
    const url = URL.createObjectURL(new Blob([content], { type: mime }));
    startBrowserDownload(url, filename);
    window.setTimeout(() => URL.revokeObjectURL(url), 10_000);
  }
  return res.saved_path;
}
