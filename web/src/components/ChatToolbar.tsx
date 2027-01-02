import {
  Archive,
  Download,
  Layers,
  ListChecks,
  PanelRight,
  Paperclip,
  Trash2,
  UserCheck,
} from 'lucide-react';
import { useMemo, useState } from 'react';
import { api, ChatInfo, MessageRecord, ReadingMethod } from '../api';
import { useApp } from '../AppContext';
import { SelfNames } from '../hooks/useSelfNames';
import { ConfirmDialog } from './ConfirmDialog';
import { DataExportMenu } from './DataExportMenu';
import { saveChatZip, saveText } from '../lib/download';
import { methodName, ReadingView } from '../lib/readings';

interface ChatToolbarProps {
  info: ChatInfo;
  messages: MessageRecord[];
  selfNames: SelfNames;
  cabinetOpen: boolean;
  onToggleCabinet: () => void;
  onAttach: () => void;
  onJumpToSeq: (seq: number) => void;
  onMobileBack?: () => void;
  backLabel?: string;
  /** Move the chat to the trash; `stopBackup` also takes it out of the automatic backup. */
  onDelete: (stopBackup: boolean) => void;
  /** Messages are being picked for deletion. */
  selecting: boolean;
  onToggleSelecting: () => void;
  view: ReadingView;
  onView: (view: ReadingView) => void;
  /** The ways this chat was read; with one there is nothing to choose. */
  methods: ReadingMethod[];
  differing: number;
}

export function ChatToolbar({
  info,
  messages,
  selfNames,
  cabinetOpen,
  onToggleCabinet,
  onAttach,
  onJumpToSeq,
  onMobileBack,
  backLabel,
  onDelete,
  selecting,
  onToggleSelecting,
  view,
  onView,
  methods,
  differing,
}: ChatToolbarProps) {
  const { t, download } = useApp();
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const [stopBackup, setStopBackup] = useState(true);
  const selfName = selfNames.selfFor(info.chat_id);
  const selfSender = selfName || undefined;

  const firstSeqByDate = useMemo(() => {
    const dates = new Map<string, number>();
    for (const m of messages) {
      const date = m.timestamp.slice(0, 10);
      if (!dates.has(date)) dates.set(date, m.seq);
    }
    return Array.from(dates);
  }, [messages]);

  const exportHtml = async () => {
    const { filename, html } = await api.exportHtml(info.chat_id, selfSender);
    return saveText(filename, html, 'text/html;charset=utf-8');
  };

  return (
    <div className="chat-view-header">
      <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
        {onMobileBack && (
          <button
            type="button"
            className="btn btn-sm mobile-only-back"
            onClick={onMobileBack}
          >
            {backLabel ?? t.mobileBackToList}
          </button>
        )}
        <div>
          <div style={{ fontWeight: 700, fontSize: 16 }}>{info.title}</div>
          <div style={{ fontSize: 12, color: 'var(--text-muted)' }}>
            {info.members.length} {t.membersUnit}
            {info.previous_titles && info.previous_titles.length > 0 && (
              <span>
                {' · '}
                {t.previousTitlesPrefix}
                {info.previous_titles.join('、')}
              </span>
            )}
          </div>
        </div>
      </div>

      <div className="chat-toolbar">
        <label className="self-select">
          <UserCheck size={14} />
          <span>{t.selfPerspective}</span>
          <select
            className="select"
            value={selfName}
            onChange={(e) => selfNames.setSelfFor(info.chat_id, e.target.value)}
          >
            <option value="">{t.selfUnset}</option>
            {info.members.map((m) => (
              <option key={m.id} value={m.display_name}>
                {m.display_name}
              </option>
            ))}
          </select>
        </label>

        {methods.length > 1 && (
          <label className="self-select">
            <Layers size={14} />
            <span>{t.viewLabel}</span>
            <select
              className="select"
              value={view}
              onChange={(e) => onView(e.target.value as ReadingView)}
            >
              <option value="merge">{t.viewMerged}</option>
              <option value="side_by_side">
                {t.viewSideBySide}
                {differing > 0 ? ` (${differing})` : ''}
              </option>
              {methods.map((method) => (
                <option key={method} value={method}>
                  {t.viewOnly.replace('{source}', methodName(method, t))}
                </option>
              ))}
            </select>
          </label>
        )}

        {firstSeqByDate.length > 1 && (
          <select
            className="select"
            value=""
            onChange={(e) => onJumpToSeq(Number(e.target.value))}
          >
            <option value="" disabled>
              {t.jumpToDate}
            </option>
            {firstSeqByDate.map(([date, seq]) => (
              <option key={date} value={seq}>
                {date}
              </option>
            ))}
          </select>
        )}

        <button type="button" className="btn" onClick={onAttach}>
          <Paperclip size={14} />
          {t.batchAttachMedia}
        </button>
        <button type="button" className="btn" onClick={() => void download(exportHtml)}>
          <Download size={14} />
          {t.exportHtml}
        </button>
        <button
          type="button"
          className="btn"
          onClick={() => void download(() => saveChatZip(info.chat_id, selfSender))}
        >
          <Archive size={14} />
          {t.exportZip}
        </button>
        <DataExportMenu key={info.chat_id} chatId={info.chat_id} />
        <button
          type="button"
          className={`btn ${cabinetOpen ? 'btn-primary' : ''}`}
          onClick={onToggleCabinet}
        >
          <PanelRight size={14} />
          {t.cabinetBtn}
        </button>
        <button
          type="button"
          className={`btn ${selecting ? 'btn-primary' : ''}`}
          onClick={onToggleSelecting}
        >
          <ListChecks size={14} />
          {t.selectMessagesBtn}
        </button>
        <button
          type="button"
          className="btn btn-danger"
          title={t.deleteChat}
          aria-label={t.deleteChat}
          onClick={() => setConfirmingDelete(true)}
        >
          <Trash2 size={14} />
        </button>
      </div>
      {confirmingDelete && (
        <ConfirmDialog
          title={t.deleteChatTitle.replace('{title}', info.title)}
          confirmLabel={t.deleteChatConfirm}
          onCancel={() => setConfirmingDelete(false)}
          onConfirm={() => {
            setConfirmingDelete(false);
            onDelete(stopBackup);
          }}
        >
          {t.deleteChatBody.replace('{days}', '30')}
          <label>
            <input
              type="checkbox"
              checked={stopBackup}
              onChange={(e) => setStopBackup(e.target.checked)}
            />
            <span>{t.deleteChatStopBackup}</span>
          </label>
        </ConfirmDialog>
      )}
    </div>
  );
}
