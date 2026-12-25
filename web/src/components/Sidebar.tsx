import {
  FileUp,
  Image as ImageIcon,
  LayoutDashboard,
  LucideIcon,
  MessageSquare,
  QrCode,
  Search,
  Settings,
  Snowflake,
} from 'lucide-react';
import { Capabilities, CollectorStatus } from '../api';
import { useApp } from '../AppContext';
import { isCollectorBusy } from '../hooks/useCollector';
import { MessageDict } from '../i18n';

export type Tab = 'overview' | 'auto' | 'chats' | 'media' | 'search' | 'import' | 'settings';

const TABS: { id: Tab; icon: LucideIcon; label: keyof MessageDict }[] = [
  { id: 'overview', icon: LayoutDashboard, label: 'navOverview' },
  { id: 'auto', icon: QrCode, label: 'navAutoBackup' },
  { id: 'chats', icon: MessageSquare, label: 'navChats' },
  { id: 'media', icon: ImageIcon, label: 'navMedia' },
  { id: 'search', icon: Search, label: 'navSearch' },
  { id: 'import', icon: FileUp, label: 'navImport' },
  { id: 'settings', icon: Settings, label: 'navSettings' },
];

interface SidebarProps {
  tab: Tab;
  onSelect: (tab: Tab) => void;
  caps: Capabilities | null;
  collector: CollectorStatus | null;
}

export function Sidebar({ tab, onSelect, caps, collector }: SidebarProps) {
  const { t } = useApp();
  return (
    <aside className="sidebar">
      <div className="brand">
        <Snowflake size={20} color="#38bdf8" />
        <span>Glacier</span>
        <span className="brand-badge">GLB</span>
      </div>

      {TABS.map(({ id, icon: Icon, label }) => (
        <button
          key={id}
          type="button"
          className={`nav-btn ${tab === id ? 'active' : ''}`}
          onClick={() => onSelect(id)}
        >
          <Icon size={17} />
          {t[label]}
          {id === 'auto' && <CollectorDot collector={collector} />}
        </button>
      ))}

      <div className="sidebar-footer">
        <div>{caps?.edition === 'server' ? t.editionServer : t.editionDesktop}</div>
        {caps && <div>v{caps.version}</div>}
      </div>
    </aside>
  );
}

function CollectorDot({ collector }: { collector: CollectorStatus | null }) {
  if (collector?.phase === 'logged_in') {
    return <span className="status-dot online" title="Connected" />;
  }
  if (isCollectorBusy(collector)) {
    return <span className="status-dot busy" title={collector?.phase} />;
  }
  if (collector?.phase === 'session_expired' || collector?.phase === 'error') {
    return <span className="status-dot warn" title={collector.phase} />;
  }
  return null;
}
