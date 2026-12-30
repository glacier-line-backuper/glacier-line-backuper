import { FileUp } from 'lucide-react';
import { useRef, useState } from 'react';
import { api, ImportResult } from '../api';
import { useApp } from '../AppContext';
import { errorMessage } from '../lib/format';

/** Drop zone for `.txt` files exported by LINE, and the `.json` of a program that reads its window. */
export function ImportWidget({ onImported }: { onImported: () => Promise<void> }) {
  const { t, run, openChat } = useApp();
  const [customTitle, setCustomTitle] = useState('');
  const [isDragging, setIsDragging] = useState(false);
  const [importing, setImporting] = useState(false);
  const [results, setResults] = useState<ImportResult[]>([]);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const importFiles = async (fileList: FileList | null) => {
    const files = Array.from(fileList ?? []);
    if (files.length === 0 || importing) return;
    setImporting(true);
    await run(async () => {
      const imported: ImportResult[] = [];
      const failures: string[] = [];
      const title = files.length === 1 ? customTitle.trim() : '';
      for (const file of files) {
        try {
          imported.push(await api.importTxt(await file.text(), file.name, title));
        } catch (err) {
          failures.push(`${file.name}: ${errorMessage(err)}`);
        }
      }
      setResults(imported);
      if (imported.length > 0) {
        setCustomTitle('');
        await onImported();
      }
      if (failures.length > 0) throw new Error(failures.join('\n'));
    });
    setImporting(false);
  };

  const outcome = (r: ImportResult) =>
    [
      r.appended_count > 0
        ? t.importAdded.replace('{n}', String(r.appended_count))
        : t.importNothingNew,
      r.differing_count ? t.importDiffer.replace('{n}', String(r.differing_count)) : '',
      r.not_in_source_count
        ? t.importNotInFile.replace('{n}', String(r.not_in_source_count))
        : '',
      r.clock_off_minutes
        ? t.importClockOff.replace('{n}', String(Math.abs(r.clock_off_minutes) / 60))
        : '',
      r.left_out_count ? t.importLeftOut.replace('{n}', String(r.left_out_count)) : '',
    ]
      .filter(Boolean)
      .join(t.listComma);

  return (
    <div className="card">
      <h3 style={{ marginTop: 0, marginBottom: 6 }}>{t.quickImportTitle}</h3>
      <p style={{ color: 'var(--text-muted)', fontSize: 13, marginTop: 0 }}>
        {t.quickImportDesc}
      </p>
      <div style={{ marginBottom: 12 }}>
        <input
          className="input"
          style={{ width: '100%' }}
          value={customTitle}
          onChange={(e) => setCustomTitle(e.target.value)}
          placeholder={t.optionalTitlePlaceholder}
        />
      </div>
      <p style={{ color: 'var(--text-muted)', fontSize: 13, marginTop: 0 }}>{t.importAdvice}</p>
      <div
        className={`dropzone ${isDragging ? 'dragging' : ''}`}
        onDragOver={(e) => {
          e.preventDefault();
          setIsDragging(true);
        }}
        onDragLeave={() => setIsDragging(false)}
        onDrop={(e) => {
          e.preventDefault();
          setIsDragging(false);
          void importFiles(e.dataTransfer.files);
        }}
        onClick={() => fileInputRef.current?.click()}
      >
        <FileUp size={28} style={{ color: 'var(--accent)', marginBottom: 8 }} />
        <div style={{ fontWeight: 600, fontSize: 14 }}>
          {importing ? t.importing : t.dropzonePrompt}
        </div>
        <input
          ref={fileInputRef}
          type="file"
          accept=".txt,.json,text/plain,application/json"
          multiple
          style={{ display: 'none' }}
          onChange={(e) => {
            void importFiles(e.target.files);
            // Allows choosing the same file again.
            e.target.value = '';
          }}
          onClick={(e) => e.stopPropagation()}
        />
      </div>

      {results.length > 0 && (
        <div style={{ marginTop: 16 }}>
          {results.map((r, idx) => (
            <div
              key={idx}
              style={{
                padding: '10px 14px',
                borderRadius: 10,
                background: 'rgba(6, 199, 85, 0.1)',
                marginBottom: 8,
                display: 'flex',
                justifyContent: 'space-between',
                alignItems: 'center',
                fontSize: 13,
              }}
            >
              <div>
                <strong>{r.chat_title}</strong> — {outcome(r)}
                <div style={{ color: 'var(--text-muted)', marginTop: 2 }}>
                  {t.parsedLabel} {r.parsed_count} · {t.dupLabel} {r.duplicate_count}
                  {r.backfilled_count > 0 && ` · ${t.backfilledLabel} ${r.backfilled_count}`}
                </div>
              </div>
              <button
                className="btn btn-sm"
                type="button"
                style={{ flexShrink: 0, whiteSpace: 'nowrap', marginLeft: 12 }}
                onClick={() => openChat(r.chat_id)}
              >
                {t.navChats} →
              </button>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
