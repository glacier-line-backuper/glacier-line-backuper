import {
  ChevronUp,
  FileUp,
  Image as ImageIcon,
  LayoutDashboard,
  LucideIcon,
  Menu,
  MessageSquare,
  Plus,
  RefreshCw,
  Search,
  Settings,
  Trash2,
  UserCircle2,
} from 'lucide-react';
import { FormEvent, useState } from 'react';
import { AccountProfile, Capabilities, CollectorStatus, IS_DEMO, LineAppStatus } from '../api';
import { useApp } from '../AppContext';
import { accountLabel } from '../i18n';
import { isCollectorBusy } from '../hooks/useCollector';
import { MessageDict } from '../i18n';
import { PhoneController } from '../hooks/usePhone';
import { BACK_RANK, useBack } from '../lib/back';
import { isBusy } from '../lib/phone';
import { sourcesOf } from '../lib/sources';

export type Tab =
  | 'overview'
  | 'auto'
  | 'chats'
  | 'media'
  | 'search'
  | 'import'
  | 'trash'
  | 'settings';

const TABS: { id: Tab; icon: LucideIcon; label: keyof MessageDict }[] = [
  { id: 'overview', icon: LayoutDashboard, label: 'navOverview' },
  { id: 'auto', icon: RefreshCw, label: 'navAutoBackup' },
  { id: 'chats', icon: MessageSquare, label: 'navChats' },
  { id: 'media', icon: ImageIcon, label: 'navMedia' },
  { id: 'search', icon: Search, label: 'navSearch' },
  { id: 'import', icon: FileUp, label: 'navImport' },
  { id: 'trash', icon: Trash2, label: 'navTrash' },
  { id: 'settings', icon: Settings, label: 'navSettings' },
];

export const tabLabel = (tab: Tab, t: MessageDict): string =>
  t[TABS.find(({ id }) => id === tab)?.label ?? 'navOverview'];

/** On a phone these stand behind the last button of the bar, which has no room for all. */
const BEHIND_MORE: Tab[] = ['import', 'trash', 'settings'];

interface SidebarProps {
  tab: Tab;
  onSelect: (tab: Tab) => void;
  caps: Capabilities | null;
  collector: CollectorStatus | null;
  lineApp: LineAppStatus | null;
  /** The reader of the phone these pages are shown on. */
  phone: PhoneController | null;
  accounts: AccountProfile[];
  onSwitchAccount: (accountId: string) => Promise<void>;
  onCreateAccount: (label: string) => Promise<void>;
  onRemoveAccount: (accountId: string) => Promise<void>;
}

export function Sidebar({
  tab,
  onSelect,
  caps,
  collector,
  lineApp,
  phone,
  accounts,
  onSwitchAccount,
  onCreateAccount,
  onRemoveAccount,
}: SidebarProps) {
  const { t } = useApp();
  const [menuOpen, setMenuOpen] = useState(false);
  const [newLabel, setNewLabel] = useState('');
  const [moreOpen, setMoreOpen] = useState(false);
  useBack(BACK_RANK.menu, menuOpen, () => setMenuOpen(false));
  useBack(BACK_RANK.menu, moreOpen, () => setMoreOpen(false));
  const select = (next: Tab) => {
    setMoreOpen(false);
    onSelect(next);
  };
  const activeAccount = accounts.find((a) => a.active);
  const activeDisplay =
    collector?.account_name ||
    activeAccount?.account_name ||
    (activeAccount ? accountLabel(activeAccount.label, t) : t.accountDefaultLabel);

  const handleAdd = async (e: FormEvent) => {
    e.preventDefault();
    const trimmed = newLabel.trim();
    setNewLabel('');
    setMenuOpen(false);
    await onCreateAccount(trimmed);
  };

  return (
    <aside className="sidebar">
      <div className="brand">
        <img src={`${import.meta.env.BASE_URL}logo.png`} alt="Glacier Line Backuper" className="brand-logo" />
        <span>Glacier Line Backuper</span>
      </div>

      <nav className="sidebar-nav">
        {TABS.map(({ id, icon: Icon, label }) => (
          <button
            key={id}
            type="button"
            className={`nav-btn ${tab === id ? 'active' : ''} ${
              BEHIND_MORE.includes(id) ? 'nav-wide-only' : ''
            }`}
            onClick={() => select(id)}
          >
            <Icon size={17} />
            <span className="nav-label">{t[label]}</span>
            {id === 'auto' &&
              (phone ? (
                isBusy(phone.state.phase) && <span className="status-dot busy" />
              ) : (
                <BackupDot collector={collector} lineApp={lineApp} />
              ))}
          </button>
        ))}
        <button
          type="button"
          className={`nav-btn nav-more ${BEHIND_MORE.includes(tab) ? 'active' : ''}`}
          aria-expanded={moreOpen}
          onClick={() => setMoreOpen((open) => !open)}
        >
          <Menu size={17} />
          <span className="nav-label">{t.navMore}</span>
        </button>
      </nav>
      {moreOpen && (
        <div className="nav-sheet-backdrop" onClick={() => setMoreOpen(false)}>
          <div className="nav-sheet">
            {TABS.filter(({ id }) => BEHIND_MORE.includes(id)).map(({ id, icon: Icon, label }) => (
              <button
                key={id}
                type="button"
                className={`nav-sheet-btn ${tab === id ? 'active' : ''}`}
                onClick={() => select(id)}
              >
                <Icon size={19} />
                {t[label]}
              </button>
            ))}
          </div>
        </div>
      )}

      <div className="sidebar-footer" style={{ position: 'relative' }}>
        {menuOpen && (
          <div className="account-popover">
            <div
              style={{
                fontSize: 11,
                fontWeight: 700,
                color: '#94a3b8',
                marginBottom: 8,
                padding: '0 4px',
              }}
            >
              {t.accountSwitchLabel}
            </div>
            <div style={{ display: 'flex', flexDirection: 'column', gap: 4, marginBottom: 10 }}>
              {accounts.map((acct) => {
                const display = acct.account_name
                  ? `${acct.account_name} (${accountLabel(acct.label, t)})`
                  : accountLabel(acct.label, t);
                return (
                  <div
                    key={acct.id}
                    style={{ display: 'flex', alignItems: 'center', gap: 4 }}
                  >
                    <button
                      type="button"
                      onClick={() => {
                        setMenuOpen(false);
                        void onSwitchAccount(acct.id);
                      }}
                      style={{
                        flex: 1,
                        minWidth: 0,
                        textAlign: 'left',
                        padding: '7px 9px',
                        borderRadius: 8,
                        border: 'none',
                        cursor: 'pointer',
                        fontSize: 12,
                        fontWeight: acct.active ? 700 : 500,
                        background: acct.active
                          ? 'rgba(56, 189, 248, 0.22)'
                          : 'rgba(255, 255, 255, 0.04)',
                        color: acct.active ? '#38bdf8' : '#e2e8f0',
                      }}
                      className="ellipsis"
                      title={acct.backup_dir}
                    >
                      {acct.active ? '● ' : ''}
                      {display}
                    </button>
                    {acct.id !== 'default' && (
                      <button
                        type="button"
                        title="Remove account from list"
                        aria-label="Remove account from list"
                        onClick={() => {
                          setMenuOpen(false);
                          void onRemoveAccount(acct.id);
                        }}
                        style={{
                          border: 'none',
                          background: 'transparent',
                          color: '#94a3b8',
                          cursor: 'pointer',
                          padding: 5,
                        }}
                      >
                        <Trash2 size={13} />
                      </button>
                    )}
                  </div>
                );
              })}
            </div>

            <form onSubmit={(e) => void handleAdd(e)} style={{ display: 'flex', gap: 5 }}>
              <input
                value={newLabel}
                onChange={(e) => setNewLabel(e.target.value)}
                placeholder={t.accountAddPlaceholder}
                style={{
                  flex: 1,
                  minWidth: 0,
                  padding: '6px 8px',
                  borderRadius: 7,
                  border: '1px solid rgba(148, 163, 184, 0.28)',
                  background: '#0b1120',
                  color: '#f1f5f9',
                  fontSize: 12,
                }}
              />
              <button
                type="submit"
                title={t.accountAddBtn}
                style={{
                  padding: '6px 9px',
                  borderRadius: 7,
                  border: 'none',
                  background: '#0ea5e9',
                  color: '#ffffff',
                  cursor: 'pointer',
                  display: 'inline-flex',
                  alignItems: 'center',
                }}
              >
                <Plus size={14} />
              </button>
            </form>
          </div>
        )}

        <button
          type="button"
          onClick={() => setMenuOpen((o) => !o)}
          style={{
            width: '100%',
            display: 'flex',
            alignItems: 'center',
            gap: 8,
            padding: '8px 10px',
            marginBottom: 8,
            borderRadius: 9,
            border: '1px solid rgba(255, 255, 255, 0.1)',
            background: 'rgba(255, 255, 255, 0.05)',
            color: '#e2e8f0',
            fontSize: 12,
            fontWeight: 600,
            cursor: 'pointer',
            textAlign: 'left',
          }}
          title={t.accountSwitchLabel}
        >
          <UserCircle2 size={16} color="#38bdf8" style={{ flexShrink: 0 }} />
          <span className="ellipsis" style={{ flex: 1 }}>
            {activeDisplay}
          </span>
          <ChevronUp
            size={14}
            style={{
              flexShrink: 0,
              opacity: 0.75,
              transform: menuOpen ? 'rotate(180deg)' : 'none',
            }}
          />
        </button>

        <div className="sidebar-edition-meta">
          <div>{caps?.edition === 'server' ? t.editionServer : t.editionDesktop}</div>
          {caps && <div>v{caps.version}</div>}
          {IS_DEMO && <div className="demo-badge">{t.demoBadge}</div>}
        </div>
      </div>
    </aside>
  );
}

/** How automatic backups are, from every source in use: what needs the user comes first. */
function BackupDot({
  collector,
  lineApp,
}: {
  collector: CollectorStatus | null;
  lineApp: LineAppStatus | null;
}) {
  if (!collector) return null;
  const { phase } = collector;
  const sources = sourcesOf(collector.config);
  const chrome = sources.includes('chrome_extension');
  const app = sources.includes('line_app') ? lineApp : null;
  if (app?.running || isCollectorBusy(collector)) {
    return <span className="status-dot busy" title={app?.running ? 'Running' : phase} />;
  }
  if (chrome && (phase === 'session_expired' || phase === 'error')) {
    return <span className="status-dot warn" title={phase} />;
  }
  if (app?.run?.error) {
    return <span className="status-dot warn" title={app.run.error} />;
  }
  if ((chrome && phase === 'logged_in') || app?.last_success) {
    return <span className="status-dot online" title="Connected" />;
  }
  return null;
}
