import { FileSpreadsheet } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';
import { api, DataExportFormat } from '../api';
import { useApp } from '../AppContext';
import { BACK_RANK, useBack } from '../lib/back';
import { saveText } from '../lib/download';

const MIME: Record<DataExportFormat, string> = {
  csv: 'text/csv;charset=utf-8',
  json: 'application/json;charset=utf-8',
};

const PANEL_WIDTH = 280;

/** Toolbar button with a small panel for exporting a chat as CSV or JSON, optionally by date. */
export function DataExportMenu({ chatId }: { chatId: string }) {
  const { t, download } = useApp();
  const [open, setOpen] = useState(false);
  const [format, setFormat] = useState<DataExportFormat>('csv');
  const [dateFrom, setDateFrom] = useState('');
  const [dateTo, setDateTo] = useState('');
  const [busy, setBusy] = useState(false);
  const [alignLeft, setAlignLeft] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (e: PointerEvent) => {
      if (!rootRef.current?.contains(e.target as Node)) setOpen(false);
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setOpen(false);
    };
    document.addEventListener('pointerdown', onPointerDown);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [open]);

  useBack(BACK_RANK.menu, open, () => setOpen(false));

  // The panel hangs below the button, flush with whichever edge keeps it inside the chat header
  // (the toolbar wraps, so the button can sit at either end of a row).
  const toggle = () => {
    const root = rootRef.current;
    const header = root?.closest('.chat-view-header');
    if (!open && root && header) {
      const roomOnLeft = root.getBoundingClientRect().right - header.getBoundingClientRect().left;
      setAlignLeft(roomOnLeft < PANEL_WIDTH + 12);
    }
    setOpen(!open);
  };

  const invalidRange = Boolean(dateFrom && dateTo && dateFrom > dateTo);

  const exportData = async () => {
    setBusy(true);
    await download(async () => {
      const { filename, content } = await api.exportData(chatId, format, dateFrom, dateTo);
      const saved = await saveText(filename, content, MIME[format]);
      setOpen(false);
      return saved;
    });
    setBusy(false);
  };

  return (
    <div className="export-menu" ref={rootRef}>
      <button
        type="button"
        className={`btn ${open ? 'btn-primary' : ''}`}
        aria-expanded={open}
        onClick={toggle}
      >
        <FileSpreadsheet size={14} />
        {t.exportData}
      </button>
      {open && (
        <div
          className={`export-menu-panel ${alignLeft ? 'align-left' : ''}`}
          style={{ width: PANEL_WIDTH }}
          role="dialog"
          aria-label={t.exportData}
        >
          <label className="export-menu-field">
            <span>{t.exportDataFormat}</span>
            <select
              className="select"
              value={format}
              onChange={(e) => setFormat(e.target.value as DataExportFormat)}
            >
              <option value="csv">{t.exportDataCsv}</option>
              <option value="json">{t.exportDataJson}</option>
            </select>
          </label>
          <label className="export-menu-field">
            <span>{t.dateFromLabel}</span>
            <input
              type="date"
              className="input"
              value={dateFrom}
              max={dateTo || undefined}
              onChange={(e) => setDateFrom(e.target.value)}
            />
          </label>
          <label className="export-menu-field">
            <span>{t.dateToLabel}</span>
            <input
              type="date"
              className="input"
              value={dateTo}
              min={dateFrom || undefined}
              onChange={(e) => setDateTo(e.target.value)}
            />
          </label>
          <div className="export-menu-hint">
            {invalidRange ? t.exportDataInvalidRange : t.exportDataHint}
          </div>
          <button
            type="button"
            className="btn btn-primary"
            disabled={busy || invalidRange}
            onClick={() => void exportData()}
          >
            {t.exportDataConfirm}
          </button>
        </div>
      )}
    </div>
  );
}
