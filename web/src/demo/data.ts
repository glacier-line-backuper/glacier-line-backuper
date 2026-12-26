/**
 * Made-up chats for the demo build. Nothing here is a real person, group or conversation, and
 * the pictures are drawn by this file.
 */
import { ChatInfo, MessageRecord, MessageType, RemoteChatEntry, Sender } from '../api';

export const SELF_NAME = '小安';

const DAY_MS = 86_400_000;
const pad = (n: number) => String(n).padStart(2, '0');

/** `daysAgo` days before today at `time` (HH:MM), as local time with its UTC offset. */
function at(daysAgo: number, time: string): string {
  const day = new Date(Date.now() - daysAgo * DAY_MS);
  const [hour, minute] = time.split(':').map(Number);
  day.setHours(hour, minute, 0, 0);
  const offset = -day.getTimezoneOffset();
  const sign = offset >= 0 ? '+' : '-';
  const abs = Math.abs(offset);
  return (
    `${day.getFullYear()}-${pad(day.getMonth() + 1)}-${pad(day.getDate())}` +
    `T${pad(hour)}:${pad(minute)}:00${sign}${pad(Math.floor(abs / 60))}:${pad(abs % 60)}`
  );
}

const svgUrl = (svg: string) => `data:image/svg+xml;utf8,${encodeURIComponent(svg)}`;

const SKIES: [string, string, string][] = [
  ['#fbbf24', '#f97316', '#7c2d12'],
  ['#7dd3fc', '#38bdf8', '#075985'],
  ['#fda4af', '#a78bfa', '#312e81'],
  ['#a7f3d0', '#34d399', '#065f46'],
  ['#fde68a', '#fb7185', '#881337'],
  ['#c4b5fd', '#60a5fa', '#1e3a8a'],
];

/** A small landscape, different for every `seed`. */
function photo(seed: number): string {
  const [top, mid, ground] = SKIES[seed % SKIES.length];
  const sunX = 120 + ((seed * 97) % 400);
  const ridge = 250 + ((seed * 53) % 60);
  return svgUrl(
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 640 420">` +
      `<defs><linearGradient id="s" x1="0" y1="0" x2="0" y2="1">` +
      `<stop offset="0" stop-color="${top}"/><stop offset="1" stop-color="${mid}"/>` +
      `</linearGradient></defs>` +
      `<rect width="640" height="420" fill="url(#s)"/>` +
      `<circle cx="${sunX}" cy="120" r="46" fill="#fff" opacity="0.85"/>` +
      `<path d="M0 ${ridge} L130 ${ridge - 90} L250 ${ridge - 20} L390 ${ridge - 130} L520 ${ridge - 40} L640 ${ridge - 100} L640 420 L0 420Z" fill="${ground}" opacity="0.55"/>` +
      `<path d="M0 ${ridge + 60} L180 ${ridge - 10} L330 ${ridge + 50} L470 ${ridge - 20} L640 ${ridge + 40} L640 420 L0 420Z" fill="${ground}"/>` +
      `</svg>`
  );
}

const STICKER_FACES: [string, string][] = [
  ['#fde047', 'M70 122 Q100 152 130 122'],
  ['#fdba74', 'M70 132 Q100 112 130 132'],
  ['#86efac', 'M72 124 L128 124'],
];

function sticker(seed: number): string {
  const [color, mouth] = STICKER_FACES[seed % STICKER_FACES.length];
  return svgUrl(
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 200">` +
      `<circle cx="100" cy="100" r="82" fill="${color}" stroke="#78350f" stroke-width="6"/>` +
      `<circle cx="72" cy="84" r="9" fill="#78350f"/><circle cx="128" cy="84" r="9" fill="#78350f"/>` +
      `<path d="${mouth}" fill="none" stroke="#78350f" stroke-width="7" stroke-linecap="round"/>` +
      `</svg>`
  );
}

/** Media path -> what to show for it. */
export const demoMedia = new Map<string, string>();

interface Extra {
  type?: MessageType;
  photo?: number;
  sticker?: number;
  file?: string;
  replyTo?: string;
  unsent?: boolean;
}

export interface DemoChat {
  info: ChatInfo;
  messages: MessageRecord[];
}

type Line = [daysAgo: number, time: string, sender: string, text: string | null, extra?: Extra];

function chat(id: string, title: string, isGroup: boolean, lines: Line[]): DemoChat {
  const names = Array.from(new Set(lines.map((line) => line[2])));
  const members: Sender[] = names.map((name) => ({ id: `u_${id}_${name}`, display_name: name }));
  const messages = lines.map(([daysAgo, time, sender, text, extra = {}], index) => {
    const seq = index + 1;
    let type: MessageType = extra.type ?? 'text';
    let media: MessageRecord['media'] = null;
    if (extra.photo !== undefined) {
      type = 'image';
      const path = `media/photo-${id}-${seq}.svg`;
      demoMedia.set(path, photo(extra.photo));
      media = { path, mime: 'image/svg+xml', size: 184_000 + extra.photo * 9_137, sha256: null };
    } else if (extra.sticker !== undefined) {
      type = 'sticker';
      const path = `stickers/sticker-${extra.sticker}.svg`;
      demoMedia.set(path, sticker(extra.sticker));
      media = { path, mime: 'image/svg+xml', size: 12_400, sha256: null };
    } else if (extra.file) {
      type = 'file';
      const path = `media/${extra.file}`;
      demoMedia.set(path, `data:text/plain;charset=utf-8,${encodeURIComponent(extra.file)}`);
      media = { path, mime: 'application/pdf', size: 1_482_000, sha256: null };
    }
    const record: MessageRecord = {
      format_version: 1,
      id: `demo_${id}_${seq}`,
      chat_id: id,
      seq,
      timestamp: at(daysAgo, time),
      timestamp_precision: 'minute',
      sender: members.find((m) => m.display_name === sender)!,
      type,
      text,
      media,
      reply_to: extra.replyTo ?? null,
      unsent: extra.unsent ?? false,
      edited: false,
      reactions: [],
      source: 'chrome_extension',
      raw: extra.replyTo ? { reply_quote: extra.replyTo } : null,
    };
    return record;
  });
  return { info: { chat_id: id, title, is_group: isGroup, members }, messages };
}

const ME = SELF_NAME;

export function buildDemoChats(): DemoChat[] {
  return [
    chat('family', '家族群組', true, [
      [6, '08:12', '媽媽', '早安，今天天氣很好'],
      [6, '08:15', '爸爸', null, { sticker: 0 }],
      [6, '12:40', '妹妹', '我中午吃這個', { photo: 4 }],
      [6, '12:43', ME, '看起來很好吃，在哪裡？'],
      [6, '12:45', '妹妹', '公司旁邊新開的，下次帶你們去'],
      [3, '19:02', '媽媽', '這週日回來吃飯嗎？我要先買菜'],
      [3, '19:10', ME, '會，我大概中午到'],
      [3, '19:11', '妹妹', '我也會，但要晚一點'],
      [3, '19:20', '爸爸', '那我去訂蛋糕，奶奶生日'],
      [3, '19:21', '媽媽', null, { sticker: 1 }],
      [1, '10:05', '爸爸', '上次去阿里山的照片整理好了', { photo: 0 }],
      [1, '10:05', '爸爸', null, { photo: 3 }],
      [1, '10:06', '爸爸', null, { photo: 2 }],
      [1, '10:20', ME, '日出那張拍得真好'],
      [1, '10:22', '媽媽', '下次全家再一起去'],
      [0, '09:30', '妹妹', '週日我帶水果過去'],
      [0, '09:31', ME, '好，那我帶飲料'],
    ]),
    chat('reunion', '大學同學會', true, [
      [9, '21:00', '阿哲', '各位，十週年同學會來約一下吧'],
      [9, '21:04', '小雯', '好啊！幾月？'],
      [9, '21:10', '建宏', '我三月以後都可以'],
      [9, '21:15', ME, '我也是三月後比較有空'],
      [8, '13:22', '阿哲', '我做了表單，大家填一下可以的日期 https://example.com/reunion-form'],
      [8, '13:40', '小雯', '填好了'],
      [8, '18:05', '建宏', '餐廳我有口袋名單 https://example.com/restaurant-list'],
      [5, '20:11', '阿哲', '結果出來了，三月十四日週六晚上最多人可以'],
      [5, '20:12', '阿哲', '同學會行程.pdf', { file: '同學會行程.pdf' }],
      [5, '20:30', ME, '收到，我會到'],
      [5, '20:31', '小雯', null, { sticker: 0 }],
      [2, '11:48', '建宏', '找到畢業旅行的照片', { photo: 1 }],
      [2, '11:50', '小雯', '天啊好懷念'],
      [2, '11:52', ME, '那時候大家都好年輕'],
    ]),
    chat('wen', '小雯', false, [
      [4, '18:30', '小雯', '你下班了嗎？'],
      [4, '18:42', ME, '剛出公司，怎麼了'],
      [4, '18:43', '小雯', '想問你上次推薦的那本書叫什麼'],
      [4, '18:45', ME, '《被討厭的勇氣》，我可以借你'],
      [4, '18:46', '小雯', '太好了，週六拿給我？', { replyTo: '《被討厭的勇氣》，我可以借你' }],
      [4, '18:47', ME, '沒問題'],
      [2, '22:10', '小雯', '週六下午兩點在車站集合', { unsent: true }],
      [2, '22:12', '小雯', '傳錯群組了哈哈'],
      [0, '12:15', '小雯', '書看完了，真的很好看'],
      [0, '12:18', ME, '我還有續集，要嗎'],
      [0, '12:19', '小雯', '要！'],
    ]),
    chat('project', '專案討論', true, [
      [7, '09:05', 'Kevin', '早，今天下午三點開週會'],
      [7, '09:06', 'Amy', '收到'],
      [7, '14:55', 'Kevin', '會議連結 https://example.com/meeting/weekly'],
      [7, '16:20', 'Amy', '會議記錄整理好了', { file: '週會記錄.pdf' }],
      [4, '10:12', ME, '設計稿第二版放上來了', { photo: 5 }],
      [4, '10:30', 'Kevin', '配色比上一版好，按鈕可以再大一點'],
      [4, '10:34', ME, '好，我下午改'],
      [1, '17:48', 'Amy', '測試環境更新了 https://example.com/staging'],
      [1, '17:55', 'Kevin', '辛苦了，明天驗收'],
      [0, '08:58', 'Kevin', '今天驗收順利的話週五上線'],
    ]),
    chat('landlord', '房東 陳先生', false, [
      [12, '20:00', '陳先生', '您好，下個月租金一樣月初匯款即可'],
      [12, '20:05', ME, '好的，謝謝'],
      [3, '15:30', ME, '陳先生您好，浴室水龍頭有點漏水'],
      [3, '15:42', '陳先生', '好，我請師傅週四下午過去看'],
      [3, '15:43', ME, '週四下午我在家，謝謝'],
      [2, '16:10', '陳先生', '師傅說已經修好了，有問題再跟我說'],
    ]),
    chat('gym', '阿凱', false, [
      [5, '06:40', '阿凱', '今天練腿，七點健身房見'],
      [5, '06:42', ME, '我會晚十分鐘'],
      [5, '06:43', '阿凱', null, { sticker: 2 }],
      [1, '21:15', '阿凱', '這週跑了二十公里', { photo: 3 }],
      [1, '21:20', ME, '太猛了，我才八公里'],
    ]),
  ];
}

/** What the LINE chat list would offer to the automatic backup. */
export function demoRemoteChats(chats: DemoChat[]): RemoteChatEntry[] {
  return chats.map(({ info, messages }) => ({
    title: info.title,
    preview: messages.at(-1)?.text ?? '',
    date_label: '',
    unread_count: 0,
    selected: true,
  }));
}
