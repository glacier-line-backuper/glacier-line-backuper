import { ChatSummary } from '../api';
import { useApp } from '../AppContext';

interface ChatFilterSelectProps {
  chats: ChatSummary[];
  value: string;
  onChange: (chatId: string) => void;
}

export function ChatFilterSelect({ chats, value, onChange }: ChatFilterSelectProps) {
  const { t } = useApp();
  return (
    <select className="select" value={value} onChange={(e) => onChange(e.target.value)}>
      <option value="">{t.allChats}</option>
      {chats.map((c) => (
        <option key={c.chat_id} value={c.chat_id}>
          {c.title}
        </option>
      ))}
    </select>
  );
}
