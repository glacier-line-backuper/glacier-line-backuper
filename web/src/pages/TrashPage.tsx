import { RotateCcw, Trash2 } from 'lucide-react';
import { useCallback, useEffect, useState } from 'react';
import { api, TrashedChat, TrashedMessage, TrashListing } from '../api';
import { useApp } from '../AppContext';
import { ConfirmDialog } from '../components/ConfirmDialog';
import { formatTimestamp } from '../lib/format';

interface TrashPageProps {
  /** Changes when a backup has finished. */
  refreshKey: string | null;
  /** Called after chats or messages came back or went away for good. */
  onChanged: () => Promise<void>;
}

type Pending =
  | { kind: 'empty' }
  | { kind: 'chat'; chat: TrashedChat }
  | { kind: 'message'; item: TrashedMessage };

function daysLeft(purgeAt: string | null | undefined): number {
  if (!purgeAt) return 0;
  return Math.max(0, Math.ceil((new Date(purgeAt).getTime() - Date.now()) / 86_400_000));
}

export function TrashPage({ refreshKey, onChanged }: TrashPageProps) {
  const { t, run, load } = useApp();
  const [listing, setListing] = useState<TrashListing | null>(null);
  const [pending, setPending] = useState<Pending | null>(null);
  /** The title of a chat that did not fit the one there and was put beside it. */
  const [beside, setBeside] = useState<string | null>(null);

  const reload = useCallback(async () => setListing(await api.listTrash()), []);
  useEffect(() => {
    void load(reload);
  }, [load, reload, refreshKey]);

  const act = (action: () => Promise<unknown>) =>
    run(async () => {
      await action();
      await Promise.all([reload(), onChanged()]);
    });

  const confirmPending = () => {
    const what = pending;
    setPending(null);
    if (!what) return;
    if (what.kind === 'empty') void act(() => api.emptyTrash());
    else if (what.kind === 'chat') void act(() => api.purgeTrashedChat(what.chat.trash_id));
    else void act(() => api.purgeTrashedMessages(what.item.chat_id, [what.item.message.id]));
  };

  const chats = listing?.chats ?? [];
  const messages = listing?.messages ?? [];
  const isEmpty = chats.length === 0 && messages.length === 0;
  const days = listing?.retention_days ?? 30;

  return (
    <div className="page-wrap">
      <div className="trash-header">
        <h1 className="page-title" style={{ marginBottom: 0 }}>
          {t.navTrash}
        </h1>
        <button
          type="button"
          className="btn btn-danger"
          disabled={isEmpty}
          onClick={() => setPending({ kind: 'empty' })}
        >
          <Trash2 size={14} />
          {t.trashEmptyBtn}
        </button>
      </div>
      <p className="trash-hint">{t.trashHint.replace('{days}', String(days))}</p>

      {beside && (
        <p role="status" className="trash-hint">
          {t.trashBeside.replace('{title}', beside)}
        </p>
      )}

      {listing && isEmpty && <div className="card trash-empty">{t.trashNothing}</div>}

      {chats.length > 0 && (
        <div className="card" style={{ marginBottom: 16 }}>
          <h3 style={{ marginTop: 0 }}>
            {t.trashChats} ({chats.length})
          </h3>
          {chats.map((chat) => (
            <div key={chat.trash_id} className="trash-row">
              <div className="trash-row-main">
                <div className="trash-row-title">{chat.title}</div>
                <div className="trash-row-meta">
                  {t.trashMessageCount.replace('{count}', String(chat.message_count))} ·{' '}
                  {t.trashDeletedAt} {formatTimestamp(chat.deleted_at)} ·{' '}
                  {t.trashDaysLeft.replace('{days}', String(daysLeft(chat.purge_at)))}
                </div>
              </div>
              <div className="trash-row-actions">
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() =>
                    void act(async () => {
                      const restored = await api.restoreTrashedChat(chat.trash_id);
                      setBeside(restored.chat_id === chat.chat_id ? null : chat.title);
                    })
                  }
                >
                  <RotateCcw size={13} />
                  {t.trashRestore}
                </button>
                <button
                  type="button"
                  className="btn btn-sm btn-danger"
                  onClick={() => setPending({ kind: 'chat', chat })}
                >
                  {t.trashPurge}
                </button>
              </div>
            </div>
          ))}
        </div>
      )}

      {messages.length > 0 && (
        <div className="card">
          <h3 style={{ marginTop: 0 }}>
            {t.trashMessages} ({messages.length})
          </h3>
          {messages.map((item) => (
            <div key={`${item.chat_id}/${item.message.id}`} className="trash-row">
              <div className="trash-row-main">
                <div className="trash-row-title">
                  {item.message.text || `[${item.message.type}]`}
                </div>
                <div className="trash-row-meta">
                  {item.chat_title} · {item.message.sender.display_name} ·{' '}
                  {formatTimestamp(item.message.timestamp)} ·{' '}
                  {t.trashDaysLeft.replace('{days}', String(daysLeft(item.purge_at)))}
                </div>
              </div>
              <div className="trash-row-actions">
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() =>
                    void act(() => api.restoreTrashedMessages(item.chat_id, [item.message.id]))
                  }
                >
                  <RotateCcw size={13} />
                  {t.trashRestore}
                </button>
                <button
                  type="button"
                  className="btn btn-sm btn-danger"
                  onClick={() => setPending({ kind: 'message', item })}
                >
                  {t.trashPurge}
                </button>
              </div>
            </div>
          ))}
        </div>
      )}

      {pending && (
        <ConfirmDialog
          title={pending.kind === 'empty' ? t.trashEmptyBtn : t.trashPurge}
          confirmLabel={t.trashPurge}
          onConfirm={confirmPending}
          onCancel={() => setPending(null)}
        >
          {pending.kind === 'empty' ? t.trashEmptyConfirm : t.trashPurgeConfirm}
        </ConfirmDialog>
      )}
    </div>
  );
}
